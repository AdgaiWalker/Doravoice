import crypto from 'node:crypto';
import type {
  AsrPartialEvent,
  AsrProvider,
  AsrStreamSession,
  LexiconEntry,
} from '../types/index.ts';
import { LexiconHotwordBias } from './lexiconBias.ts';
import { computeRmsDbfs, DEFAULT_ENERGY_GATE_DBFS } from './vadGate.ts';

const SAMPLE_RATE = 16000;
const SILENCE_ENDPOINT_MS = 250;

/**
 * Splits a mock script into clauses on explicit [pause:Xms] markers or Chinese/ASCII punctuation
 * while keeping the delimiters attached to each clause.
 */
const DEFAULT_MOCK_SCRIPT =
  '嗯，今天先把流式语音测试跑通。[pause:500ms]接下来检查一下数据库索引性能。[pause:500ms]然后验证离线补传队列。[pause:500ms]最后确认热词偏置和护栏正常。';

function splitScriptIntoClauses(script: string): string[] {
  if (!script) return [];
  const normalized = script.replace(/\[pause:\d+ms\]/g, '\n');
  const rawParts = normalized.split('\n');
  const clauses: string[] = [];
  for (const part of rawParts) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    // Further split long multi-sentence mock scripts at sentence-ending punctuation
    const subParts = trimmed.split(/(?<=[。！？!?])/);
    for (const sub of subParts) {
      const s = sub.trim();
      if (s) clauses.push(s);
    }
  }
  return clauses.length > 0 ? clauses : [script.trim()];
}

function hashPcm16(pcm16: Int16Array): string {
  const bytes = new Uint8Array(pcm16.buffer, pcm16.byteOffset, pcm16.byteLength);
  return crypto.createHash('sha256').update(bytes).digest('hex');
}

class MockAsrStreamSession implements AsrStreamSession {
  private readonly clauses: string[];
  private readonly bias: LexiconHotwordBias;
  private clauseIndex: number;
  private charCursor: number;
  private silenceMs: number;
  private heardSpeechInClause: boolean;
  private totalSamples: number;
  private clauseStartMs: number;
  private closed: boolean;

  constructor(script: string, hotwords: LexiconEntry[]) {
    this.clauses = splitScriptIntoClauses(script);
    this.bias = new LexiconHotwordBias(hotwords);
    this.clauseIndex = 0;
    this.charCursor = 0;
    this.silenceMs = 0;
    this.heardSpeechInClause = false;
    this.totalSamples = 0;
    this.clauseStartMs = 0;
    this.closed = false;
  }

  acceptPcm16(pcm16: Int16Array, timestampMs?: number): AsrPartialEvent | null {
    if (this.closed || pcm16.length === 0) {
      return null;
    }
    const durationMs = (pcm16.length / SAMPLE_RATE) * 1000;
    this.totalSamples += pcm16.length;
    const endMs =
      timestampMs !== undefined
        ? Math.round(timestampMs)
        : Math.round((this.totalSamples / SAMPLE_RATE) * 1000);

    const rms = computeRmsDbfs(pcm16);
    const isSpeech = rms >= DEFAULT_ENERGY_GATE_DBFS;

    if (this.clauseIndex >= this.clauses.length) {
      return null;
    }

    const currentClause = this.clauses[this.clauseIndex]!;

    if (isSpeech) {
      this.silenceMs = 0;
      this.heardSpeechInClause = true;
      // Advance progressively across chunks (~2 chars per 100ms chunk)
      const step = Math.max(1, Math.ceil(durationMs / 50));
      this.charCursor = Math.min(currentClause.length, this.charCursor + step);
      const partialText = this.bias.apply(currentClause.slice(0, this.charCursor));
      return {
        text: partialText,
        is_endpoint: false,
        start_ms: this.clauseStartMs,
        end_ms: endMs,
      };
    }

    // Silence chunk
    this.silenceMs += durationMs;
    if (this.heardSpeechInClause && this.silenceMs >= SILENCE_ENDPOINT_MS) {
      const committed = this.bias.apply(currentClause);
      const startMs = this.clauseStartMs;
      this.clauseIndex += 1;
      this.charCursor = 0;
      this.silenceMs = 0;
      this.heardSpeechInClause = false;
      this.clauseStartMs = endMs;
      return {
        text: committed,
        is_endpoint: true,
        start_ms: startMs,
        end_ms: endMs,
      };
    }

    return null;
  }

  flush(): AsrPartialEvent | null {
    if (this.closed || this.clauseIndex >= this.clauses.length) {
      return null;
    }
    // Only emit remaining clauses if speech was heard or nothing was emitted yet
    if (!this.heardSpeechInClause && this.clauseIndex > 0) {
      return null;
    }
    const remaining = this.clauses.slice(this.clauseIndex).join(' ').trim();
    this.clauseIndex = this.clauses.length;
    this.charCursor = 0;
    this.heardSpeechInClause = false;
    const endMs = Math.round((this.totalSamples / SAMPLE_RATE) * 1000);
    if (!remaining) {
      return null;
    }
    return {
      text: this.bias.apply(remaining),
      is_endpoint: true,
      start_ms: this.clauseStartMs,
      end_ms: endMs,
    };
  }

  updateHotwords(lexicon: LexiconEntry[]): void {
    this.bias.update(lexicon);
  }

  close(): void {
    this.closed = true;
  }
}

export class MockAsrProvider implements AsrProvider {
  readonly name = 'mock-asr';
  private readonly scripts: Record<string, string>;
  private readonly queue: string[];
  private sessionCount: number;
  private ready: boolean;

  constructor(scripts: Record<string, string> = {}) {
    this.scripts = { ...scripts };
    this.queue = [];
    this.sessionCount = 0;
    this.ready = false;
  }

  async init(): Promise<void> {
    this.ready = true;
  }

  isReady(): boolean {
    return this.ready;
  }

  getModelId(): string {
    return 'mock-asr';
  }

  setScript(key: string, text: string): void {
    this.scripts[key] = text;
  }

  enqueueScript(text: string): void {
    this.queue.push(text);
  }

  private resolveNextScript(): string {
    if (this.queue.length > 0) {
      return this.queue.shift()!;
    }
    const idx = this.sessionCount;
    this.sessionCount += 1;
    const indexedKey = `session_${idx}`;
    if (this.scripts[indexedKey] !== undefined) {
      return this.scripts[indexedKey]!;
    }
    if (this.scripts.default !== undefined) {
      return this.scripts.default;
    }
    const values = Object.values(this.scripts);
    if (values.length > 0) {
      return values[idx % values.length]!;
    }
    return DEFAULT_MOCK_SCRIPT;
  }

  createSession(hotwords: LexiconEntry[] = []): AsrStreamSession {
    const script = this.resolveNextScript();
    return new MockAsrStreamSession(script, hotwords);
  }

  async transcribeOffline(pcm16: Int16Array, hotwords: LexiconEntry[] = []): Promise<string> {
    if (!this.ready) {
      await this.init();
    }
    const bias = new LexiconHotwordBias(hotwords);
    const hash = hashPcm16(pcm16);
    const byHash = this.scripts[hash];
    const byLen = this.scripts[`len_${pcm16.length}`];
    const raw = byHash ?? byLen ?? this.resolveNextScript();
    const cleaned = raw.replace(/\[pause:\d+ms\]/g, ' ').replace(/\s+/g, ' ').trim();
    return bias.apply(cleaned);
  }

  async dispose(): Promise<void> {
    this.ready = false;
  }
}
