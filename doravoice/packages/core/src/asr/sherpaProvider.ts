import fs from 'node:fs';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import type {
  AsrPartialEvent,
  AsrProvider,
  AsrStreamSession,
  LexiconEntry,
} from '../types/index.ts';
import { LexiconHotwordBias } from './lexiconBias.ts';

const SAMPLE_RATE = 16000;
const MAX_UNCOMMITTED_SECONDS = 5.0;
const MAX_UNCOMMITTED_SAMPLES = SAMPLE_RATE * MAX_UNCOMMITTED_SECONDS;
const PROVISIONAL_STEP_SAMPLES = 6400; // 400ms
const MIN_DECODE_SAMPLES = 1600; // 100ms
const OFFLINE_CHUNK_SAMPLES = SAMPLE_RATE * 15; // 15s cap per offline chunk

function effectiveHomeDir(): string {
  const envHome = process.env.HOME?.trim();
  return envHome && envHome.length > 0 ? envHome : os.homedir();
}

function pcm16ToFloat32(pcm16: Int16Array): Float32Array {
  const f32 = new Float32Array(pcm16.length);
  for (let i = 0; i < pcm16.length; i += 1) {
    f32[i] = pcm16[i]! / 32768;
  }
  return f32;
}

function concatFloat32(chunks: Float32Array[], totalLength?: number): Float32Array {
  let len = totalLength ?? 0;
  if (totalLength === undefined) {
    for (const c of chunks) len += c.length;
  }
  const out = new Float32Array(len);
  let offset = 0;
  for (const c of chunks) {
    const remaining = len - offset;
    if (remaining <= 0) break;
    if (c.length <= remaining) {
      out.set(c, offset);
      offset += c.length;
    } else {
      out.set(c.subarray(0, remaining), offset);
      offset += remaining;
    }
  }
  return out;
}

function cleanSherpaText(raw: string | undefined | null): string {
  if (!raw) return '';
  return raw.replace(/<\|[^|>]+\|>/g, '').trim();
}

interface SherpaVadInstance {
  acceptWaveform(samples: Float32Array): void;
  isEmpty(): boolean;
  isDetected(): boolean;
  pop(): void;
  front(enableExternalBuffer?: boolean): { start: number; samples: Float32Array };
  reset(): void;
  flush(): void;
}

interface SherpaOfflineStream {
  acceptWaveform(obj: { samples: Float32Array; sampleRate: number }): void;
}

interface SherpaOfflineRecognizer {
  createStream(hotwords?: string): SherpaOfflineStream;
  decode(stream: SherpaOfflineStream): void;
  getResult(stream: SherpaOfflineStream): { text?: string };
}

interface SherpaOnlineStream {
  acceptWaveform(obj: { samples: Float32Array; sampleRate: number }): void;
  inputFinished(): void;
}

interface SherpaOnlineRecognizer {
  createStream(): SherpaOnlineStream;
  isReady(stream: SherpaOnlineStream): boolean;
  decode(stream: SherpaOnlineStream): void;
  isEndpoint(stream: SherpaOnlineStream): boolean;
  reset(stream: SherpaOnlineStream): void;
  getResult(stream: SherpaOnlineStream): { text?: string };
}

interface SherpaAddon {
  version: string;
  Vad: new (config: Record<string, unknown>, bufferSizeInSeconds: number) => SherpaVadInstance;
  OfflineRecognizer: {
    new (config: Record<string, unknown>): SherpaOfflineRecognizer;
    createAsync(config: Record<string, unknown>): Promise<SherpaOfflineRecognizer>;
  };
  OnlineRecognizer: new (config: Record<string, unknown>) => SherpaOnlineRecognizer;
}

export interface SherpaAsrConfig {
  modelDir?: string;
  mode?: 'auto' | 'online' | 'sensevoice';
  numThreads?: number;
}

interface DiscoveredModels {
  kind: 'sensevoice' | 'online';
  senseVoiceModel?: string;
  tokensPath: string;
  sileroVadModel?: string;
  onlineTransducer?: { encoder: string; decoder: string; joiner: string };
  onlineParaformer?: { encoder: string; decoder: string };
}

function findFirstExisting(candidates: string[]): string | undefined {
  for (const p of candidates) {
    if (fs.existsSync(p)) {
      return p;
    }
  }
  return undefined;
}

function discoverModels(config: SherpaAsrConfig): DiscoveredModels {
  const baseDir =
    config.modelDir?.trim() ||
    path.join(effectiveHomeDir(), '.dsh', 'speech-to-text', 'sensevoice', 'models');
  const requestedMode = config.mode ?? 'auto';

  const findOnline = (): DiscoveredModels | null => {
    const searchDirs = [baseDir, path.join(baseDir, 'online')];
    if (!config.modelDir) {
      searchDirs.push(
        path.join(effectiveHomeDir(), '.doravoice', 'models', 'online'),
        path.join(os.homedir(), '.doravoice', 'models', 'online'),
      );
    }
    for (const dir of searchDirs) {
      if (!fs.existsSync(dir)) continue;
      let entries: string[];
      try {
        entries = fs.readdirSync(dir);
      } catch {
        continue;
      }
      const tokens = entries.find((f) => f === 'tokens.txt');
      if (!tokens) continue;
      const pickOnnx = (prefix: string) =>
        entries.find((f) => new RegExp(`^${prefix}.*\\.int8\\.onnx$`, 'i').test(f)) ??
        entries.find((f) => new RegExp(`^${prefix}.*\\.onnx$`, 'i').test(f));
      const encoder = pickOnnx('encoder');
      const decoder = pickOnnx('decoder');
      const joiner = pickOnnx('joiner');
      if (encoder && decoder && joiner) {
        return {
          kind: 'online',
          tokensPath: path.join(dir, tokens),
          onlineTransducer: {
            encoder: path.join(dir, encoder),
            decoder: path.join(dir, decoder),
            joiner: path.join(dir, joiner),
          },
        };
      }
      if (encoder && decoder) {
        return {
          kind: 'online',
          tokensPath: path.join(dir, tokens),
          onlineParaformer: {
            encoder: path.join(dir, encoder),
            decoder: path.join(dir, decoder),
          },
        };
      }
    }
    return null;
  };

  const findSenseVoice = (): DiscoveredModels | null => {
    const svModel = findFirstExisting([
      path.join(baseDir, 'sensevoice-onnx', 'model.int8.onnx'),
      path.join(baseDir, 'sensevoice-onnx', 'model.onnx'),
      path.join(baseDir, 'model.int8.onnx'),
      path.join(baseDir, 'model.onnx'),
    ]);
    const tokens = findFirstExisting([
      path.join(baseDir, 'sensevoice-onnx', 'tokens.txt'),
      path.join(baseDir, 'tokens.txt'),
    ]);
    const silero = findFirstExisting([
      path.join(baseDir, 'silero', 'silero_vad.onnx'),
      path.join(baseDir, 'silero_vad.onnx'),
      path.join(effectiveHomeDir(), '.dsh', 'speech-to-text', 'sensevoice', 'models', 'silero', 'silero_vad.onnx'),
    ]);
    if (svModel && tokens && silero) {
      return {
        kind: 'sensevoice',
        senseVoiceModel: svModel,
        tokensPath: tokens,
        sileroVadModel: silero,
      };
    }
    return null;
  };

  if (requestedMode === 'online') {
    const online = findOnline();
    if (!online) {
      throw new Error(`Sherpa online ASR models not found under: ${baseDir}`);
    }
    return online;
  }

  if (requestedMode === 'sensevoice') {
    const sv = findSenseVoice();
    if (!sv) {
      throw new Error(`Sherpa SenseVoice + Silero VAD models not found under: ${baseDir}`);
    }
    return sv;
  }

  // auto mode: always prefer lightweight true-streaming online models over heavy offline SenseVoice
  const online = findOnline();
  if (online) return online;
  const sv = findSenseVoice();
  if (sv) return sv;

  throw new Error(`No Sherpa ASR models found under: ${baseDir}`);
}

class SenseVoiceStreamSession implements AsrStreamSession {
  private readonly vad: SherpaVadInstance;
  private readonly recognizer: SherpaOfflineRecognizer;
  private readonly bias: LexiconHotwordBias;
  private activeChunks: Float32Array[];
  private activeSampleCount: number;
  private preSpeechChunks: Float32Array[];
  private preSpeechCount: number;
  private totalSamples: number;
  private windowStartSample: number;
  private lastProvisionalSamples: number;
  private closed: boolean;

  constructor(
    vad: SherpaVadInstance,
    recognizer: SherpaOfflineRecognizer,
    hotwords: LexiconEntry[],
  ) {
    this.vad = vad;
    this.recognizer = recognizer;
    this.bias = new LexiconHotwordBias(hotwords);
    this.activeChunks = [];
    this.activeSampleCount = 0;
    this.preSpeechChunks = [];
    this.preSpeechCount = 0;
    this.totalSamples = 0;
    this.windowStartSample = 0;
    this.lastProvisionalSamples = 0;
    this.closed = false;
  }

  private decodeFloat32(samples: Float32Array): string {
    if (samples.length < MIN_DECODE_SAMPLES) {
      return '';
    }
    const stream = this.recognizer.createStream();
    stream.acceptWaveform({ samples, sampleRate: SAMPLE_RATE });
    this.recognizer.decode(stream);
    const res = this.recognizer.getResult(stream);
    const raw = cleanSherpaText(res?.text);
    return raw ? this.bias.apply(raw) : '';
  }

  private resetActiveWindow(): void {
    this.activeChunks = [];
    this.activeSampleCount = 0;
    this.preSpeechChunks = [];
    this.preSpeechCount = 0;
    this.lastProvisionalSamples = 0;
    this.windowStartSample = this.totalSamples;
  }

  private pushPreSpeech(f32: Float32Array): void {
    this.preSpeechChunks.push(f32);
    this.preSpeechCount += f32.length;
    // Keep at most 320ms pre-speech ring
    const maxPre = 5120;
    while (this.preSpeechCount > maxPre && this.preSpeechChunks.length > 1) {
      const removed = this.preSpeechChunks.shift()!;
      this.preSpeechCount -= removed.length;
    }
  }

  acceptPcm16(pcm16: Int16Array, timestampMs?: number): AsrPartialEvent | null {
    if (this.closed || pcm16.length === 0) {
      return null;
    }
    const f32 = pcm16ToFloat32(pcm16);
    const prevSamples = this.totalSamples;
    this.totalSamples += f32.length;
    const endMs =
      timestampMs !== undefined
        ? Math.round(timestampMs)
        : Math.round((this.totalSamples / SAMPLE_RATE) * 1000);

    this.vad.acceptWaveform(f32);

    // 1. Check if Silero VAD emitted one or more completed speech segments (pause >= 250ms)
    if (!this.vad.isEmpty()) {
      const texts: string[] = [];
      let segStartSample = prevSamples;
      let firstSeg = true;
      while (!this.vad.isEmpty()) {
        const seg = this.vad.front(false);
        if (firstSeg) {
          segStartSample = typeof seg.start === 'number' ? seg.start : this.windowStartSample;
          firstSeg = false;
        }
        const decoded = this.decodeFloat32(seg.samples);
        if (decoded) {
          texts.push(decoded);
        }
        this.vad.pop();
      }
      this.resetActiveWindow();
      const combined = texts.join(' ').trim();
      if (!combined) {
        return null;
      }
      return {
        text: combined,
        is_endpoint: true,
        start_ms: Math.round((segStartSample / SAMPLE_RATE) * 1000),
        end_ms: endMs,
      };
    }

    // Track active speech window bounded <= 5.0s
    if (this.vad.isDetected() || this.activeSampleCount > 0) {
      if (this.activeSampleCount === 0 && this.preSpeechChunks.length > 0) {
        this.activeChunks.push(...this.preSpeechChunks);
        this.activeSampleCount += this.preSpeechCount;
        this.preSpeechChunks = [];
        this.preSpeechCount = 0;
        this.windowStartSample = Math.max(0, prevSamples - this.activeSampleCount);
      }
      this.activeChunks.push(f32);
      this.activeSampleCount += f32.length;
    } else {
      this.pushPreSpeech(f32);
    }

    // 2. Enforce <= 5.0s bounded uncommitted window cap to prevent O(T^2) decoding
    if (this.activeSampleCount >= MAX_UNCOMMITTED_SAMPLES) {
      const capped = concatFloat32(this.activeChunks, MAX_UNCOMMITTED_SAMPLES);
      const startMs = Math.round((this.windowStartSample / SAMPLE_RATE) * 1000);
      const text = this.decodeFloat32(capped);
      this.vad.reset();
      this.resetActiveWindow();
      if (!text) {
        return null;
      }
      return {
        text,
        is_endpoint: true,
        start_ms: startMs,
        end_ms: endMs,
      };
    }

    // 3. Emit bounded provisional text periodically during active speech
    if (
      this.vad.isDetected() &&
      this.activeSampleCount >= MIN_DECODE_SAMPLES &&
      this.activeSampleCount - this.lastProvisionalSamples >= PROVISIONAL_STEP_SAMPLES
    ) {
      const samples = concatFloat32(this.activeChunks, this.activeSampleCount);
      this.lastProvisionalSamples = this.activeSampleCount;
      const text = this.decodeFloat32(samples);
      if (text) {
        return {
          text,
          is_endpoint: false,
          start_ms: Math.round((this.windowStartSample / SAMPLE_RATE) * 1000),
          end_ms: endMs,
        };
      }
    }

    return null;
  }

  flush(): AsrPartialEvent | null {
    if (this.closed) {
      return null;
    }
    this.vad.flush();
    const texts: string[] = [];
    let segStartSample = this.windowStartSample;
    let firstSeg = true;

    while (!this.vad.isEmpty()) {
      const seg = this.vad.front(false);
      if (firstSeg) {
        segStartSample = typeof seg.start === 'number' ? seg.start : this.windowStartSample;
        firstSeg = false;
      }
      const decoded = this.decodeFloat32(seg.samples);
      if (decoded) {
        texts.push(decoded);
      }
      this.vad.pop();
    }

    // Fallback for short utterances that didn't trigger VAD segment emission
    if (texts.length === 0 && this.activeSampleCount >= MIN_DECODE_SAMPLES) {
      const samples = concatFloat32(
        this.activeChunks,
        Math.min(this.activeSampleCount, MAX_UNCOMMITTED_SAMPLES),
      );
      const decoded = this.decodeFloat32(samples);
      if (decoded) {
        texts.push(decoded);
      }
    }

    const endMs = Math.round((this.totalSamples / SAMPLE_RATE) * 1000);
    const startMs = Math.round((segStartSample / SAMPLE_RATE) * 1000);
    this.vad.reset();
    this.resetActiveWindow();

    const combined = texts.join(' ').trim();
    if (!combined) {
      return null;
    }
    return {
      text: combined,
      is_endpoint: true,
      start_ms: startMs,
      end_ms: endMs,
    };
  }

  updateHotwords(lexicon: LexiconEntry[]): void {
    this.bias.update(lexicon);
  }

  close(): void {
    if (!this.closed) {
      this.closed = true;
      try {
        this.vad.reset();
      } catch {
        // ignore native teardown errors
      }
      this.activeChunks = [];
      this.preSpeechChunks = [];
    }
  }
}

class OnlineSherpaStreamSession implements AsrStreamSession {
  private readonly recognizer: SherpaOnlineRecognizer;
  private stream: SherpaOnlineStream;
  private readonly bias: LexiconHotwordBias;
  private totalSamples: number;
  private segmentStartSample: number;
  private closed: boolean;

  constructor(recognizer: SherpaOnlineRecognizer, hotwords: LexiconEntry[]) {
    this.recognizer = recognizer;
    this.stream = recognizer.createStream();
    this.bias = new LexiconHotwordBias(hotwords);
    this.totalSamples = 0;
    this.segmentStartSample = 0;
    this.closed = false;
  }

  acceptPcm16(pcm16: Int16Array, timestampMs?: number): AsrPartialEvent | null {
    if (this.closed || pcm16.length === 0) {
      return null;
    }
    const f32 = pcm16ToFloat32(pcm16);
    this.totalSamples += f32.length;
    const endMs =
      timestampMs !== undefined
        ? Math.round(timestampMs)
        : Math.round((this.totalSamples / SAMPLE_RATE) * 1000);

    this.stream.acceptWaveform({ samples: f32, sampleRate: SAMPLE_RATE });
    while (this.recognizer.isReady(this.stream)) {
      this.recognizer.decode(this.stream);
    }

    const res = this.recognizer.getResult(this.stream);
    const raw = cleanSherpaText(res?.text);
    const text = raw ? this.bias.apply(raw) : '';
    const isEndpoint = this.recognizer.isEndpoint(this.stream);

    if (isEndpoint) {
      const startMs = Math.round((this.segmentStartSample / SAMPLE_RATE) * 1000);
      this.recognizer.reset(this.stream);
      this.segmentStartSample = this.totalSamples;
      if (!text) return null;
      return { text, is_endpoint: true, start_ms: startMs, end_ms: endMs };
    }

    if (!text) return null;
    return {
      text,
      is_endpoint: false,
      start_ms: Math.round((this.segmentStartSample / SAMPLE_RATE) * 1000),
      end_ms: endMs,
    };
  }

  flush(): AsrPartialEvent | null {
    if (this.closed) return null;
    this.stream.acceptWaveform({ samples: new Float32Array(4800), sampleRate: SAMPLE_RATE });
    this.stream.inputFinished();
    while (this.recognizer.isReady(this.stream)) {
      this.recognizer.decode(this.stream);
    }
    const res = this.recognizer.getResult(this.stream);
    const raw = cleanSherpaText(res?.text);
    const text = raw ? this.bias.apply(raw) : '';
    const startMs = Math.round((this.segmentStartSample / SAMPLE_RATE) * 1000);
    const endMs = Math.round((this.totalSamples / SAMPLE_RATE) * 1000);
    this.recognizer.reset(this.stream);
    this.segmentStartSample = this.totalSamples;
    if (!text) return null;
    return { text, is_endpoint: true, start_ms: startMs, end_ms: endMs };
  }

  updateHotwords(lexicon: LexiconEntry[]): void {
    this.bias.update(lexicon);
  }

  close(): void {
    this.closed = true;
  }
}

const VAD_BUFFER_SECONDS = 6;

export class SherpaAsrProvider implements AsrProvider {
  readonly name = 'sherpa-onnx';
  private readonly config: SherpaAsrConfig;
  private sherpa: SherpaAddon | null;
  private models: DiscoveredModels | null;
  private offlineRecognizer: SherpaOfflineRecognizer | null;
  private onlineRecognizer: SherpaOnlineRecognizer | null;
  private vadConfig: Record<string, unknown> | null;
  private ready: boolean;

  constructor(config: SherpaAsrConfig = {}) {
    this.config = config;
    this.sherpa = null;
    this.models = null;
    this.offlineRecognizer = null;
    this.onlineRecognizer = null;
    this.vadConfig = null;
    this.ready = false;
  }

  async init(): Promise<void> {
    if (this.ready) return;

    const req = createRequire(import.meta.url);
    const sherpa = req('sherpa-onnx-node') as SherpaAddon;
    const models = discoverModels(this.config);
    const numThreads = this.config.numThreads ?? 1;

    if (models.kind === 'sensevoice') {
      const vadConfig: Record<string, unknown> = {
        sileroVad: {
          model: models.sileroVadModel!,
          threshold: 0.5,
          minSilenceDuration: 0.25,
          minSpeechDuration: 0.15,
          windowSize: 512,
        },
        sampleRate: SAMPLE_RATE,
        numThreads: 1,
      };
      const offlineConfig: Record<string, unknown> = {
        featConfig: {
          sampleRate: SAMPLE_RATE,
          featureDim: 80,
        },
        modelConfig: {
          senseVoice: {
            model: models.senseVoiceModel!,
            language: 'auto',
            useInverseTextNormalization: 1,
          },
          tokens: models.tokensPath,
          numThreads,
          debug: 0,
        },
      };
      this.offlineRecognizer = await sherpa.OfflineRecognizer.createAsync(offlineConfig);
      this.vadConfig = vadConfig;
    } else {
      const modelConfig: Record<string, unknown> = {
        tokens: models.tokensPath,
        numThreads,
        debug: 0,
      };
      if (models.onlineTransducer) {
        modelConfig.transducer = models.onlineTransducer;
      } else if (models.onlineParaformer) {
        modelConfig.paraformer = models.onlineParaformer;
      }

      const onlineConfig: Record<string, unknown> = {
        featConfig: {
          sampleRate: SAMPLE_RATE,
          featureDim: 80,
        },
        modelConfig,
        decodingMethod: 'greedy_search',
        maxActivePaths: 4,
        enableEndpoint: 1,
        rule1MinTrailingSilence: 2.4,
        rule2MinTrailingSilence: 0.9,
        rule3MinUtteranceLength: 20,
      };
      this.onlineRecognizer = new sherpa.OnlineRecognizer(onlineConfig);
    }

    this.sherpa = sherpa;
    this.models = models;
    this.ready = true;
  }

  isReady(): boolean {
    return this.ready;
  }

  getModelId(): string {
    if (!this.models) {
      return this.config.mode === 'sensevoice'
        ? 'sherpa-offline-sensevoice'
        : 'sherpa-online-zipformer-zh-14m';
    }
    if (this.models.kind === 'sensevoice') {
      return 'sherpa-offline-sensevoice';
    }
    const encoderPath =
      this.models.onlineTransducer?.encoder ?? this.models.onlineParaformer?.encoder ?? '';
    const parentName = path.basename(path.dirname(encoderPath));
    if (parentName && parentName !== 'online' && parentName !== 'models') {
      return `sherpa-online-${parentName}`;
    }
    return 'sherpa-online-zipformer-zh-14m';
  }

  createSession(hotwords: LexiconEntry[] = []): AsrStreamSession {
    if (!this.ready || !this.sherpa || !this.models) {
      throw new Error('SherpaAsrProvider is not initialized; call init() first');
    }

    if (this.models.kind === 'sensevoice') {
      const vad = new this.sherpa.Vad(this.vadConfig!, VAD_BUFFER_SECONDS);
      return new SenseVoiceStreamSession(vad, this.offlineRecognizer!, hotwords);
    }

    return new OnlineSherpaStreamSession(this.onlineRecognizer!, hotwords);
  }

  async transcribeOffline(pcm16: Int16Array, hotwords: LexiconEntry[] = []): Promise<string> {
    if (!this.ready) {
      await this.init();
    }
    const bias = new LexiconHotwordBias(hotwords);
    if (pcm16.length === 0) {
      return '';
    }

    if (this.offlineRecognizer) {
      const f32 = pcm16ToFloat32(pcm16);
      const parts: string[] = [];
      for (let offset = 0; offset < f32.length; offset += OFFLINE_CHUNK_SAMPLES) {
        const slice = f32.subarray(offset, Math.min(f32.length, offset + OFFLINE_CHUNK_SAMPLES));
        if (slice.length < MIN_DECODE_SAMPLES && parts.length > 0) {
          break;
        }
        const stream = this.offlineRecognizer.createStream();
        stream.acceptWaveform({ samples: slice, sampleRate: SAMPLE_RATE });
        this.offlineRecognizer.decode(stream);
        const res = this.offlineRecognizer.getResult(stream);
        const text = cleanSherpaText(res?.text);
        if (text) {
          parts.push(text);
        }
      }
      return bias.apply(parts.join(' ').trim());
    }

    const session = this.createSession(hotwords);
    try {
      const chunkSize = 1600; // 100ms
      const parts: string[] = [];
      for (let offset = 0; offset < pcm16.length; offset += chunkSize) {
        const chunk = pcm16.subarray(offset, Math.min(pcm16.length, offset + chunkSize));
        const ev = session.acceptPcm16(chunk);
        if (ev?.is_endpoint && ev.text) {
          parts.push(ev.text);
        }
      }
      const tail = session.flush();
      if (tail?.text) {
        parts.push(tail.text);
      }
      return bias.apply(parts.join(' ').trim());
    } finally {
      session.close();
    }
  }

  async dispose(): Promise<void> {
    this.ready = false;
    this.offlineRecognizer = null;
    this.onlineRecognizer = null;
    this.vadConfig = null;
    this.models = null;
    this.sherpa = null;
  }
}
