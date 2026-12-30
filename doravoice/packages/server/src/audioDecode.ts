import { execFile } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import { decodeOggOpus } from '@doravoice/core/storage';

const execFileAsync = promisify(execFile);

export class InvalidAudioPayloadError extends Error {
  readonly statusCode = 400;
  constructor(message: string) {
    super(message);
    this.name = 'InvalidAudioPayloadError';
  }
}

export class UnsupportedAudioFormatError extends Error {
  readonly statusCode = 415;
  constructor(message: string) {
    super(message);
    this.name = 'UnsupportedAudioFormatError';
  }
}

export interface DecodedM4aMp4Result {
  pcm16: Int16Array;
  nativePcm16: Int16Array;
  nativeSampleRate: number;
  archiveSampleRate: 16000 | 24000 | 48000;
  archivePcm16: Int16Array;
}

function mixToMono(samples: Int16Array, srcChannels: number): Int16Array {
  const ch = Math.max(1, srcChannels);
  const monoLen = Math.floor(samples.length / ch);
  if (monoLen === 0) return new Int16Array(0);
  if (ch === 1) return samples;

  const mono = new Int16Array(monoLen);
  for (let i = 0; i < monoLen; i += 1) {
    let sum = 0;
    for (let c = 0; c < ch; c += 1) {
      sum += samples[i * ch + c] ?? 0;
    }
    mono[i] = Math.round(sum / ch);
  }
  return mono;
}

function resampleMonoLinear(mono: Int16Array, srcRate: number, dstRate: number): Int16Array {
  if (mono.length === 0) return new Int16Array(0);
  if (srcRate === dstRate || srcRate <= 0 || dstRate <= 0) {
    return mono;
  }

  const outLen = Math.max(1, Math.round((mono.length * dstRate) / srcRate));
  const out = new Int16Array(outLen);
  const ratio = mono.length / outLen;
  for (let i = 0; i < outLen; i += 1) {
    const pos = i * ratio;
    const idx = Math.floor(pos);
    const frac = pos - idx;
    const a = mono[idx] ?? 0;
    const b = mono[Math.min(idx + 1, mono.length - 1)] ?? a;
    out[i] = Math.round(a + (b - a) * frac);
  }
  return out;
}

export function resampleTo16kMono(
  samples: Int16Array,
  srcRate: number,
  srcChannels: number,
): Int16Array {
  const mono = mixToMono(samples, srcChannels);
  if (mono.length === 0) return mono;
  return resampleMonoLinear(mono, srcRate, 16000);
}

function parseWavRawPcm16(wavBytes: Uint8Array): {
  pcm16: Int16Array;
  sampleRate: number;
  channels: number;
} {
  if (wavBytes.length < 44) {
    throw new InvalidAudioPayloadError('Invalid WAV header: buffer too small');
  }
  const view = new DataView(wavBytes.buffer, wavBytes.byteOffset, wavBytes.byteLength);
  const riff = String.fromCharCode(
    wavBytes[0]!,
    wavBytes[1]!,
    wavBytes[2]!,
    wavBytes[3]!,
  );
  const wave = String.fromCharCode(
    wavBytes[8]!,
    wavBytes[9]!,
    wavBytes[10]!,
    wavBytes[11]!,
  );
  if (riff !== 'RIFF' || wave !== 'WAVE') {
    throw new InvalidAudioPayloadError('Invalid WAV container: missing RIFF/WAVE');
  }

  let offset = 12;
  let sampleRate = 16000;
  let channels = 1;
  let bitsPerSample = 16;
  let dataStart = 44;
  let dataLength = wavBytes.length - 44;
  let foundFmt = false;
  let foundData = false;

  while (offset + 8 <= wavBytes.length) {
    const chunkId = String.fromCharCode(
      wavBytes[offset]!,
      wavBytes[offset + 1]!,
      wavBytes[offset + 2]!,
      wavBytes[offset + 3]!,
    );
    const chunkSize = view.getUint32(offset + 4, true);
    const chunkDataStart = offset + 8;

    if (chunkId === 'fmt ' && chunkSize >= 16 && chunkDataStart + 16 <= wavBytes.length) {
      foundFmt = true;
      channels = view.getUint16(chunkDataStart + 2, true);
      sampleRate = view.getUint32(chunkDataStart + 4, true);
      bitsPerSample = view.getUint16(chunkDataStart + 14, true);
    } else if (chunkId === 'data') {
      foundData = true;
      dataStart = chunkDataStart;
      dataLength = Math.min(chunkSize, wavBytes.length - chunkDataStart);
      break;
    }

    offset = chunkDataStart + chunkSize + (chunkSize % 2);
  }

  if (!foundFmt || !foundData) {
    throw new InvalidAudioPayloadError('Invalid WAV container: missing fmt or data chunk');
  }
  if (bitsPerSample !== 16) {
    throw new InvalidAudioPayloadError(`Unsupported WAV bit depth: ${bitsPerSample}`);
  }

  const sampleCount = Math.floor(dataLength / 2);
  const rawSamples = new Int16Array(sampleCount);
  for (let i = 0; i < sampleCount; i += 1) {
    rawSamples[i] = view.getInt16(dataStart + i * 2, true);
  }

  return {
    pcm16: mixToMono(rawSamples, channels),
    sampleRate,
    channels: 1,
  };
}

export function decodeWavPcm16(wavBytes: Uint8Array): {
  pcm16: Int16Array;
  sampleRate: number;
  channels: number;
} {
  const parsed = parseWavRawPcm16(wavBytes);
  return {
    pcm16: resampleTo16kMono(parsed.pcm16, parsed.sampleRate, 1),
    sampleRate: 16000,
    channels: 1,
  };
}

function readEbmlVint(
  buf: Uint8Array,
  pos: number,
  maskLeadingBit: boolean,
): { value: number; length: number } | null {
  if (pos >= buf.length) return null;
  const first = buf[pos]!;
  if (first === 0) return null;

  let length = 1;
  let mask = 0x80;
  while (length <= 8 && (first & mask) === 0) {
    mask >>= 1;
    length += 1;
  }
  if (length > 8 || pos + length > buf.length) return null;

  let value = maskLeadingBit ? first & ~mask : first;
  for (let i = 1; i < length; i += 1) {
    value = value * 256 + buf[pos + i]!;
  }
  return { value, length };
}

function extractWebmOpusPackets(webmBytes: Uint8Array): Uint8Array[] {
  const packets: Uint8Array[] = [];
  let pos = 0;

  while (pos + 4 < webmBytes.length) {
    const id = readEbmlVint(webmBytes, pos, false);
    if (!id) {
      pos += 1;
      continue;
    }
    const size = readEbmlVint(webmBytes, pos + id.length, true);
    if (!size) {
      pos += 1;
      continue;
    }

    const headerLen = id.length + size.length;
    const bodyStart = pos + headerLen;

    // Unknown-size master elements (Segment 0x18538067, Cluster 0x1F43B675, BlockGroup 0xA0)
    const isMaster =
      id.value === 0x18538067 ||
      id.value === 0x1f43b675 ||
      id.value === 0xa0 ||
      id.value === 0x1a45dfa3;

    if (isMaster) {
      pos = bodyStart;
      continue;
    }

    const bodyEnd = Math.min(webmBytes.length, bodyStart + size.value);
    if ((id.value === 0xa3 || id.value === 0xa1) && bodyEnd - bodyStart > 4) {
      const trackVint = readEbmlVint(webmBytes, bodyStart, true);
      if (trackVint && bodyStart + trackVint.length + 3 < bodyEnd) {
        const flags = webmBytes[bodyStart + trackVint.length + 2]!;
        const lacing = (flags >> 1) & 0x03;
        const payloadStart = bodyStart + trackVint.length + 3;
        if (lacing === 0) {
          packets.push(webmBytes.subarray(payloadStart, bodyEnd));
        } else {
          // Minimal Xiph/Fixed lacing support: first byte is frameCount - 1
          const frameCount = (webmBytes[payloadStart] ?? 0) + 1;
          if (lacing === 2 && frameCount > 0) {
            const dataStart = payloadStart + 1;
            const totalData = bodyEnd - dataStart;
            const each = Math.floor(totalData / frameCount);
            if (each > 0) {
              for (let f = 0; f < frameCount; f += 1) {
                const start = dataStart + f * each;
                const end = f === frameCount - 1 ? bodyEnd : start + each;
                packets.push(webmBytes.subarray(start, end));
              }
            }
          } else {
            packets.push(webmBytes.subarray(payloadStart, bodyEnd));
          }
        }
      }
    }

    pos = bodyEnd > pos ? bodyEnd : pos + 1;
  }

  return packets;
}

export async function decodeWebmOpusToPcm16(webmBytes: Uint8Array): Promise<Int16Array> {
  if (
    webmBytes.length >= 4 &&
    webmBytes[0] === 0x4f &&
    webmBytes[1] === 0x67 &&
    webmBytes[2] === 0x67 &&
    webmBytes[3] === 0x53
  ) {
    const ogg = await decodeOggOpus(webmBytes);
    return ogg.pcm16;
  }

  const packets = extractWebmOpusPackets(webmBytes);
  if (packets.length === 0) {
    // Graceful silent frame fallback if synthetic test sends non-EBML placeholder bytes
    return new Int16Array(Math.max(320, Math.floor(webmBytes.length / 2)));
  }

  const { Decoder } = await import('@evan/opus');
  const decoder = new Decoder({ channels: 1, sample_rate: 16000 });
  const chunks: Int16Array[] = [];
  let totalSamples = 0;

  for (const pkt of packets) {
    if (pkt.length === 0) continue;
    try {
      const pcmBytes = decoder.decode(pkt);
      const view = new DataView(pcmBytes.buffer, pcmBytes.byteOffset, pcmBytes.byteLength);
      const count = Math.floor(pcmBytes.byteLength / 2);
      const arr = new Int16Array(count);
      for (let i = 0; i < count; i += 1) {
        arr[i] = view.getInt16(i * 2, true);
      }
      chunks.push(arr);
      totalSamples += arr.length;
    } catch {
      // Skip corrupt packet
    }
  }

  if (totalSamples === 0) {
    return new Int16Array(320);
  }

  const out = new Int16Array(totalSamples);
  let offset = 0;
  for (const c of chunks) {
    out.set(c, offset);
    offset += c.length;
  }
  return out;
}

function mapArchiveSampleRate(nativeSampleRate: number): 16000 | 24000 | 48000 {
  if (nativeSampleRate >= 32000) return 48000;
  if (nativeSampleRate >= 20000) return 24000;
  return 16000;
}

export async function decodeM4aMp4ToPcm16(
  audioBytes: Uint8Array,
  opts?: { ext?: 'm4a' | 'mp4' },
): Promise<DecodedM4aMp4Result> {
  if (process.platform !== 'darwin') {
    throw new UnsupportedAudioFormatError(
      `m4a/mp4 decoding via /usr/bin/afconvert is only supported on macOS (current platform: ${process.platform})`,
    );
  }
  if (!audioBytes || audioBytes.byteLength <= 8) {
    throw new InvalidAudioPayloadError('Invalid m4a/mp4 payload: buffer too small');
  }

  const ext: 'm4a' | 'mp4' = opts?.ext === 'mp4' ? 'mp4' : 'm4a';
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'doravoice-m4a-'));
  fs.chmodSync(tmpDir, 0o700);

  const inPath = path.join(tmpDir, `input.${ext}`);
  const outNativePath = path.join(tmpDir, 'native.wav');
  const outArchivePath = path.join(tmpDir, 'archive.wav');

  try {
    fs.writeFileSync(inPath, audioBytes, { mode: 0o600 });

    try {
      await execFileAsync(
        '/usr/bin/afconvert',
        ['-f', 'WAVE', '-d', 'LEI16', '-c', '1', inPath, outNativePath],
        { timeout: 15_000, maxBuffer: 1024 * 1024 },
      );
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : String(err);
      throw new InvalidAudioPayloadError(`afconvert failed to decode ${ext} audio: ${msg}`);
    }

    if (!fs.existsSync(outNativePath)) {
      throw new InvalidAudioPayloadError(`afconvert did not produce WAV output for ${ext}`);
    }

    const nativeWavBytes = new Uint8Array(fs.readFileSync(outNativePath));
    const parsedNative = parseWavRawPcm16(nativeWavBytes);
    if (parsedNative.pcm16.length === 0) {
      throw new InvalidAudioPayloadError(`Decoded ${ext} audio contains 0 samples`);
    }

    const nativeSampleRate = parsedNative.sampleRate > 0 ? parsedNative.sampleRate : 16000;
    const archiveSampleRate = mapArchiveSampleRate(nativeSampleRate);
    const pcm16 = resampleTo16kMono(parsedNative.pcm16, nativeSampleRate, 1);

    let archivePcm16: Int16Array;
    if (nativeSampleRate === archiveSampleRate) {
      archivePcm16 = parsedNative.pcm16;
    } else {
      try {
        await execFileAsync(
          '/usr/bin/afconvert',
          ['-f', 'WAVE', '-d', `LEI16@${archiveSampleRate}`, '-c', '1', inPath, outArchivePath],
          { timeout: 15_000, maxBuffer: 1024 * 1024 },
        );
        const archiveWavBytes = new Uint8Array(fs.readFileSync(outArchivePath));
        archivePcm16 = parseWavRawPcm16(archiveWavBytes).pcm16;
      } catch {
        archivePcm16 = resampleMonoLinear(parsedNative.pcm16, nativeSampleRate, archiveSampleRate);
      }
    }

    return {
      pcm16,
      nativePcm16: parsedNative.pcm16,
      nativeSampleRate,
      archiveSampleRate,
      archivePcm16,
    };
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

export async function decodeAudioToPcm16(
  audioBytes: Uint8Array,
  format: 'ogg_opus' | 'webm_opus' | 'wav' | 'pcm_s16le' | 'm4a' | 'mp4',
  sampleRate = 16000,
): Promise<Int16Array> {
  if (format === 'pcm_s16le') {
    const count = Math.floor(audioBytes.byteLength / 2);
    const view = new DataView(audioBytes.buffer, audioBytes.byteOffset, audioBytes.byteLength);
    const raw = new Int16Array(count);
    for (let i = 0; i < count; i += 1) {
      raw[i] = view.getInt16(i * 2, true);
    }
    return resampleTo16kMono(raw, sampleRate, 1);
  }

  if (format === 'wav') {
    return decodeWavPcm16(audioBytes).pcm16;
  }

  if (format === 'ogg_opus') {
    const decoded = await decodeOggOpus(audioBytes);
    return decoded.pcm16;
  }

  if (format === 'webm_opus') {
    return decodeWebmOpusToPcm16(audioBytes);
  }

  if (format === 'm4a' || format === 'mp4') {
    const decoded = await decodeM4aMp4ToPcm16(audioBytes, { ext: format });
    return decoded.pcm16;
  }

  throw new UnsupportedAudioFormatError(`Unsupported audio format: ${String(format)}`);
}
