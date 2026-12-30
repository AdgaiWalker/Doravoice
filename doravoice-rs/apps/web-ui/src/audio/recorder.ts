import type { UtteranceCaptureProfile } from '../types/doravoice.ts';
import type { OfflineAudioFormat } from '../offline/offlineQueue.ts';
import { WakeLockManager } from './wakeLock.ts';

export interface RawArchiveCapture {
  pcm16Bytes: Uint8Array;
  sampleRate: number;
  captureProfile: UtteranceCaptureProfile;
}

export interface AudioChunkPayload {
  seq: number;
  pcm16Bytes: Uint8Array;
  rmsDbfs: number;
  capturedAtMs: number;
}

export interface CapturedRecording {
  t_start: string;
  t_end: string;
  blob: Blob;
  audioFormat: OfflineAudioFormat;
  sampleRate?: number;
  rawArchive?: RawArchiveCapture;
}

export interface WebAudioCaptureOptions {
  wakeLock?: WakeLockManager;
  /** Disable browser NS & AGC to preserve raw acoustics */
  rawAudioCapture?: boolean;
  /** Enable only when speaking over loud speaker playback */
  echoCancellation?: boolean;
  onPcmChunk?: (chunk: AudioChunkPayload) => void;
  onLevel?: (rmsDbfs: number) => void;
  onWakeLockChange?: (active: boolean) => void;
}

// Cap in-memory native raw PCM archive at ~90 MB (~15 min @ 48kHz mono PCM16)
const MAX_RAW_ARCHIVE_BYTES = 90 * 1024 * 1024;

function concatUint8Arrays(chunks: Uint8Array[]): Uint8Array {
  let total = 0;
  for (const c of chunks) total += c.byteLength;
  const out = new Uint8Array(total);
  let offset = 0;
  for (const c of chunks) {
    out.set(c, offset);
    offset += c.byteLength;
  }
  return out;
}

export function encodePcm16ToWavBlob(pcm16Bytes: Uint8Array, sampleRate: number): Blob {
  const sr = Math.max(8000, Math.round(sampleRate || 16000));
  const dataLen = pcm16Bytes.byteLength - (pcm16Bytes.byteLength % 2);
  const wav = new ArrayBuffer(44 + dataLen);
  const view = new DataView(wav);
  const writeStr = (off: number, s: string) => {
    for (let i = 0; i < s.length; i += 1) view.setUint8(off + i, s.charCodeAt(i));
  };
  writeStr(0, 'RIFF');
  view.setUint32(4, 36 + dataLen, true);
  writeStr(8, 'WAVE');
  writeStr(12, 'fmt ');
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true); // PCM
  view.setUint16(22, 1, true); // mono
  view.setUint32(24, sr, true);
  view.setUint32(28, sr * 2, true); // byte rate
  view.setUint16(32, 2, true); // block align
  view.setUint16(34, 16, true); // bits per sample
  writeStr(36, 'data');
  view.setUint32(40, dataLen, true);
  new Uint8Array(wav, 44).set(pcm16Bytes.subarray(0, dataLen));
  return new Blob([wav], { type: 'audio/wav' });
}

export class WebAudioCapture {
  private readonly wakeLock: WakeLockManager;
  private readonly rawAudioCapture: boolean;
  private readonly echoCancellation: boolean;
  private readonly onPcmChunk: ((chunk: AudioChunkPayload) => void) | undefined;
  private readonly onLevel: ((rmsDbfs: number) => void) | undefined;

  private stream: MediaStream | null = null;
  private audioContext: AudioContext | null = null;
  private workletNode: AudioWorkletNode | null = null;
  private sourceNode: MediaStreamAudioSourceNode | null = null;
  private mediaRecorder: MediaRecorder | null = null;
  private recordedBlobs: Blob[] = [];
  private pcmChunks: Uint8Array[] = [];
  private rawPcmChunks: Uint8Array[] = [];
  private rawPcmBytes = 0;
  private rawSampleRate = 48000;
  private rawArchiveOverflow = false;
  private recordedMimeType = 'audio/webm;codecs=opus';
  private tStartIso = '';
  private active = false;

  constructor(options: WebAudioCaptureOptions = {}) {
    this.wakeLock =
      options.wakeLock ??
      new WakeLockManager({
        onStateChange: options.onWakeLockChange,
      });
    this.rawAudioCapture = options.rawAudioCapture ?? true;
    this.echoCancellation = options.echoCancellation ?? false;
    this.onPcmChunk = options.onPcmChunk;
    this.onLevel = options.onLevel;
  }

  isRecording(): boolean {
    return this.active;
  }

  getWakeLockManager(): WakeLockManager {
    return this.wakeLock;
  }

  private createAudioContext(): AudioContext | null {
    if (typeof window === 'undefined') return null;
    const AudioCtx =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) return null;
    try {
      return new AudioCtx();
    } catch {
      return null;
    }
  }

  primeAudioContext(): void {
    if (this.audioContext && this.audioContext.state !== 'closed') {
      void this.audioContext.resume().catch(() => undefined);
      return;
    }
    const ctx = this.createAudioContext();
    if (ctx) {
      this.audioContext = ctx;
      void ctx.resume().catch(() => undefined);
    }
  }

  async start(): Promise<{ t_start: string; wakeLockActive: boolean }> {
    if (this.active) {
      return { t_start: this.tStartIso, wakeLockActive: this.wakeLock.isActive() };
    }

    const tStart = new Date().toISOString();
    this.tStartIso = tStart;
    this.recordedBlobs = [];
    this.pcmChunks = [];
    this.rawPcmChunks = [];
    this.rawPcmBytes = 0;
    this.rawArchiveOverflow = false;

    const wakePromise = this.wakeLock.acquire();

    const useDsp = !this.rawAudioCapture;
    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({
        audio: {
          channelCount: 1,
          echoCancellation: this.echoCancellation,
          noiseSuppression: useDsp,
          autoGainControl: useDsp,
        },
      });
    } catch (err) {
      await this.wakeLock.release();
      await this.cleanupAudioGraph();
      throw err;
    }
    this.stream = stream;
    this.active = true;

    if (typeof MediaRecorder !== 'undefined') {
      const preferredTypes = [
        'audio/webm;codecs=opus',
        'audio/webm',
        'audio/ogg;codecs=opus',
      ];
      const chosen = preferredTypes.find((t) => MediaRecorder.isTypeSupported(t)) ?? '';
      if (chosen !== '') {
        this.recordedMimeType = chosen;
        try {
          const mr = new MediaRecorder(stream, {
            mimeType: chosen,
            audioBitsPerSecond: 24000,
          });
          mr.ondataavailable = (ev) => {
            if (ev.data && ev.data.size > 0) {
              this.recordedBlobs.push(ev.data);
            }
          };
          mr.start(250);
          this.mediaRecorder = mr;
        } catch {
          this.mediaRecorder = null;
        }
      } else {
        this.mediaRecorder = null;
      }
    }

    try {
      const ctx =
        this.audioContext && this.audioContext.state !== 'closed'
          ? this.audioContext
          : this.createAudioContext();
      if (!ctx) {
        throw new Error('AudioContext unavailable');
      }
      this.audioContext = ctx;
      if (ctx.state === 'suspended') {
        await ctx.resume().catch(() => undefined);
      }
      await ctx.audioWorklet.addModule('/pcm-worklet.js');
      const source = ctx.createMediaStreamSource(stream);
      const worklet = new AudioWorkletNode(ctx, 'pcm-16k-processor');
      const silentGain = ctx.createGain();
      silentGain.gain.value = 0;

      this.rawSampleRate = Math.max(8000, Math.round(ctx.sampleRate || 48000));
      worklet.port.onmessage = (event) => {
        const data = event.data as
          | {
              type: 'pcm16';
              seq: number;
              buffer: ArrayBuffer;
              rmsDbfs: number;
              capturedAtMs: number;
            }
          | {
              type: 'raw_pcm16';
              seq: number;
              sampleRate: number;
              buffer: ArrayBuffer;
            }
          | undefined;
        if (!data) return;
        if (data.type === 'raw_pcm16') {
          if (!this.rawArchiveOverflow) {
            const rawBytes = new Uint8Array(data.buffer);
            if (this.rawPcmBytes + rawBytes.byteLength <= MAX_RAW_ARCHIVE_BYTES) {
              this.rawPcmChunks.push(rawBytes);
              this.rawPcmBytes += rawBytes.byteLength;
              if (data.sampleRate > 0) this.rawSampleRate = data.sampleRate;
            } else {
              this.rawArchiveOverflow = true;
            }
          }
          return;
        }
        if (data.type !== 'pcm16') return;
        const bytes = new Uint8Array(data.buffer);
        this.pcmChunks.push(bytes);
        this.onLevel?.(data.rmsDbfs);
        this.onPcmChunk?.({
          seq: data.seq,
          pcm16Bytes: bytes,
          rmsDbfs: data.rmsDbfs,
          capturedAtMs: data.capturedAtMs,
        });
      };

      source.connect(worklet);
      worklet.connect(silentGain);
      silentGain.connect(ctx.destination);
      this.sourceNode = source;
      this.workletNode = worklet;
    } catch {
      // Fallback: MediaRecorder (or PCM chunks if available) still handles recording
    }

    const wakeLockActive = await wakePromise;
    return { t_start: tStart, wakeLockActive };
  }

  async stop(): Promise<CapturedRecording> {
    const tEnd = new Date().toISOString();
    const tStart = this.tStartIso || tEnd;
    this.active = false;

    try {
      this.workletNode?.port.postMessage({ type: 'flush' });
    } catch {
      // ignore
    }

    const mediaRecorderStopped = new Promise<void>((resolve) => {
      const mr = this.mediaRecorder;
      if (!mr || mr.state === 'inactive') {
        resolve();
        return;
      }
      mr.onstop = () => resolve();
      try {
        mr.stop();
      } catch {
        resolve();
      }
    });

    await Promise.all([mediaRecorderStopped, this.wakeLock.release()]);
    await this.cleanupAudioGraph();

    let rawArchive: RawArchiveCapture | undefined;
    if (!this.rawArchiveOverflow && this.rawPcmChunks.length > 0 && this.rawPcmBytes >= 320) {
      const mergedRaw = concatUint8Arrays(this.rawPcmChunks);
      const useDsp = !this.rawAudioCapture;
      rawArchive = {
        pcm16Bytes: mergedRaw,
        sampleRate: this.rawSampleRate,
        captureProfile: {
          sample_rate: this.rawSampleRate,
          bitrate: this.rawSampleRate >= 32000 ? 48000 : this.rawSampleRate >= 20000 ? 32000 : 24000,
          application: this.rawSampleRate >= 20000 ? 'audio' : 'voip',
          noise_suppression: useDsp,
          auto_gain_control: useDsp,
          echo_cancellation: this.echoCancellation,
        },
      };
    }

    // Prefer lossless WAV PCM (48 kHz rawArchive first, else 16 kHz worklet PCM) so offline
    // ingest always succeeds and archives canonical 48 kHz / 48 kbps OggOpus server-side.
    if (rawArchive && rawArchive.pcm16Bytes.byteLength >= 320) {
      return {
        t_start: tStart,
        t_end: tEnd,
        blob: encodePcm16ToWavBlob(rawArchive.pcm16Bytes, rawArchive.sampleRate),
        audioFormat: 'wav',
        sampleRate: rawArchive.sampleRate,
        rawArchive,
      };
    }

    const rawPcm = concatUint8Arrays(this.pcmChunks);
    if (rawPcm.byteLength >= 320) {
      return {
        t_start: tStart,
        t_end: tEnd,
        blob: encodePcm16ToWavBlob(rawPcm, 16000),
        audioFormat: 'wav',
        sampleRate: 16000,
        rawArchive,
      };
    }

    if (this.recordedBlobs.length > 0) {
      const format: OfflineAudioFormat = this.recordedMimeType.includes('ogg')
        ? 'ogg_opus'
        : 'webm_opus';
      return {
        t_start: tStart,
        t_end: tEnd,
        blob: new Blob(this.recordedBlobs, { type: this.recordedMimeType }),
        audioFormat: format,
        sampleRate: this.rawSampleRate,
        rawArchive,
      };
    }

    const pcmCopy = new Uint8Array(rawPcm.byteLength);
    pcmCopy.set(rawPcm);
    return {
      t_start: tStart,
      t_end: tEnd,
      blob: new Blob([pcmCopy.buffer], { type: 'application/octet-stream' }),
      audioFormat: 'pcm_s16le',
      sampleRate: 16000,
      rawArchive,
    };
  }

  async cancel(): Promise<void> {
    this.active = false;
    try {
      if (this.mediaRecorder && this.mediaRecorder.state !== 'inactive') {
        this.mediaRecorder.stop();
      }
    } catch {
      // ignore
    }
    await this.wakeLock.release();
    await this.cleanupAudioGraph();
    this.recordedBlobs = [];
    this.pcmChunks = [];
    this.rawPcmChunks = [];
    this.rawPcmBytes = 0;
  }

  private async cleanupAudioGraph(): Promise<void> {
    try {
      this.workletNode?.disconnect();
    } catch {
      // ignore
    }
    try {
      this.sourceNode?.disconnect();
    } catch {
      // ignore
    }
    this.workletNode = null;
    this.sourceNode = null;
    this.mediaRecorder = null;

    if (this.audioContext) {
      try {
        await this.audioContext.close();
      } catch {
        // ignore
      }
      this.audioContext = null;
    }

    if (this.stream) {
      for (const track of this.stream.getTracks()) {
        try {
          track.stop();
        } catch {
          // ignore
        }
      }
      this.stream = null;
    }
  }
}
