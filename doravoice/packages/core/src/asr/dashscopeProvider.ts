import { randomUUID } from 'node:crypto';
import { createRequire } from 'node:module';
import * as path from 'node:path';
import type {
  AsrPartialEvent,
  AsrProvider,
  AsrStreamSession,
  CredentialStore,
  LexiconEntry,
} from '../types/index.ts';

interface WsClientLike {
  readonly readyState: number;
  send(data: string | Buffer): void;
  close(): void;
  on(event: 'open', cb: () => void): void;
  on(
    event: 'message',
    cb: (data: Buffer | ArrayBuffer | Buffer[], isBinary: boolean) => void,
  ): void;
  on(event: 'error', cb: (err: Error) => void): void;
  on(event: 'close', cb: () => void): void;
}

type WsCtorLike = {
  new (
    url: string,
    options?: { headers?: Record<string, string>; handshakeTimeout?: number },
  ): WsClientLike;
  readonly OPEN: number;
};

let cachedWsCtor: WsCtorLike | null = null;

function resolveWsCtor(): WsCtorLike {
  if (cachedWsCtor) return cachedWsCtor;
  const req = createRequire(import.meta.url);
  const candidates = [
    'ws',
    path.resolve(import.meta.dir ?? process.cwd(), '../../../server/node_modules/ws'),
    path.resolve(process.cwd(), 'packages/server/node_modules/ws'),
  ];
  for (const id of candidates) {
    try {
      const mod = req(id) as WsCtorLike & { default?: WsCtorLike };
      const ctor = mod.default ?? mod;
      if (typeof ctor === 'function') {
        cachedWsCtor = ctor;
        return ctor;
      }
    } catch {
      // try next candidate
    }
  }
  throw new Error('WebSocket implementation (ws) not found');
}

export const DEFAULT_DASHSCOPE_WS_URL = 'wss://dashscope.aliyuncs.com/api-ws/v1/inference';
export const DEFAULT_DASHSCOPE_MODEL = 'qwen-audio-3.1-asr-flash-message';
const STREAM_CHUNK_BYTES = 3200; // 100ms @ 16kHz PCM16 mono
const TASK_FINISH_TIMEOUT_MS = 8000;
const TASK_START_TIMEOUT_MS = 6000;

export interface DashScopeAsrConfig {
  credentialStore: CredentialStore;
  model?: string;
  wsUrl?: string;
  fallbackProvider?: AsrProvider | null;
}

function concatPcm16(chunks: Int16Array[]): Int16Array {
  let total = 0;
  for (const c of chunks) total += c.length;
  const out = new Int16Array(total);
  let offset = 0;
  for (const c of chunks) {
    out.set(c, offset);
    offset += c.length;
  }
  return out;
}

function int16ToBuffer(pcm16: Int16Array): Buffer {
  return Buffer.from(pcm16.buffer, pcm16.byteOffset, pcm16.byteLength);
}

interface DashScopeMessage {
  header?: {
    event?: string;
    task_id?: string;
  };
  payload?: {
    code?: string;
    message?: string;
    output?: {
      sentence?: {
        sentence_id?: number;
        text?: string;
        begin_time?: number;
        start_time?: number;
        end_time?: number;
        sentence_end?: boolean;
        heartbeat?: boolean;
      };
    };
  };
}

export class DashScopeAsrProvider implements AsrProvider {
  readonly name = 'dashscope-qwen-asr';
  private readonly credentialStore: CredentialStore;
  private model: string;
  private wsUrl: string;
  private fallbackProvider: AsrProvider | null;
  private keyPresent = false;
  private lastError: string | null = null;

  constructor(config: DashScopeAsrConfig) {
    this.credentialStore = config.credentialStore;
    this.model = config.model?.trim() || DEFAULT_DASHSCOPE_MODEL;
    this.wsUrl = config.wsUrl?.trim() || DEFAULT_DASHSCOPE_WS_URL;
    this.fallbackProvider = config.fallbackProvider ?? null;
  }

  getModelId(): string {
    return this.model;
  }

  getWsUrl(): string {
    return this.wsUrl;
  }

  getLastError(): string | null {
    return this.lastError;
  }

  setModel(model: string): void {
    const trimmed = model.trim();
    if (trimmed) this.model = trimmed;
  }

  setWsUrl(wsUrl: string): void {
    const trimmed = wsUrl.trim();
    if (trimmed) this.wsUrl = trimmed;
  }

  setFallbackProvider(provider: AsrProvider | null): void {
    this.fallbackProvider = provider;
  }

  async hasApiKey(): Promise<boolean> {
    const k = await this.credentialStore.getSecret('dashscope_api_key');
    this.keyPresent = Boolean(k && k.trim().length > 0);
    return this.keyPresent;
  }

  async init(): Promise<void> {
    await this.hasApiKey();
  }

  isReady(): boolean {
    return this.keyPresent || Boolean(this.fallbackProvider?.isReady());
  }

  createSession(hotwords?: LexiconEntry[]): AsrStreamSession {
    const modelAtStart = this.model;
    const wsUrlAtStart = this.wsUrl;
    const taskId = randomUUID();
    const fallback = this.fallbackProvider;
    const fallbackChunks: Int16Array[] = [];
    const pendingAudio: Buffer[] = [];
    let currentHotwords = hotwords ? [...hotwords] : [];
    let eventCb: ((event: AsrPartialEvent) => void) | null = null;
    const WsCtor = resolveWsCtor();
    let ws: WsClientLike | null = null;
    let started = false;
    let failed = false;
    let finished = false;
    let closed = false;
    let elapsedMs = 0;
    let emittedFinalCount = 0;
    let lastCommittedText = '';
    let lastProvisionalText = '';
    let finishResolver: (() => void) | null = null;
    let startTimer: ReturnType<typeof setTimeout> | null = null;

    const markFailed = (reason: string) => {
      if (failed) return;
      failed = true;
      this.lastError = reason;
      if (startTimer) {
        clearTimeout(startTimer);
        startTimer = null;
      }
      if (finishResolver) {
        const r = finishResolver;
        finishResolver = null;
        r();
      }
      try {
        ws?.close();
      } catch {
        // ignore
      }
    };

    const flushPendingAudio = () => {
      if (!ws || !started || failed || ws.readyState !== WsCtor.OPEN) return;
      while (pendingAudio.length > 0) {
        const chunk = pendingAudio.shift()!;
        try {
          ws.send(chunk);
        } catch {
          markFailed('ws_send_error');
          break;
        }
      }
    };

    const openSocket = async () => {
      const apiKey = (await this.credentialStore.getSecret('dashscope_api_key'))?.trim() ?? '';
      this.keyPresent = apiKey.length > 0;
      if (!apiKey) {
        markFailed('missing_api_key');
        return;
      }
      if (closed) return;

      const socket = new WsCtor(wsUrlAtStart, {
        headers: {
          Authorization: `Bearer ${apiKey}`,
        },
        handshakeTimeout: TASK_START_TIMEOUT_MS,
      });
      ws = socket;

      startTimer = setTimeout(() => {
        if (!started && !failed) {
          markFailed('task_start_timeout');
        }
      }, TASK_START_TIMEOUT_MS);

      socket.on('open', () => {
        if (closed || failed) return;
        const runTask = {
          header: {
            action: 'run-task',
            task_id: taskId,
            streaming: 'duplex',
          },
          payload: {
            task_group: 'audio',
            task: 'asr',
            function: 'recognition',
            model: modelAtStart,
            parameters: {
              format: 'pcm',
              sample_rate: 16000,
              intermediate_result_enabled: true,
              enable_punctuation_prediction: true,
              enable_disfluency_removal: true,
              enable_normalization: true,
            },
          },
        };
        try {
          socket.send(JSON.stringify(runTask));
        } catch (err) {
          markFailed(err instanceof Error ? err.message : 'run_task_send_failed');
        }
      });

      socket.on('message', (data: Buffer | ArrayBuffer | Buffer[], isBinary: boolean) => {
        if (isBinary || closed) return;
        const text = Array.isArray(data)
          ? Buffer.concat(data).toString('utf8')
          : Buffer.isBuffer(data)
            ? data.toString('utf8')
            : Buffer.from(data).toString('utf8');
        let msg: DashScopeMessage;
        try {
          msg = JSON.parse(text) as DashScopeMessage;
        } catch {
          return;
        }
        const ev = msg.header?.event;
        if (ev === 'task-started') {
          started = true;
          this.lastError = null;
          if (startTimer) {
            clearTimeout(startTimer);
            startTimer = null;
          }
          flushPendingAudio();
          return;
        }
        if (ev === 'result-generated') {
          const sentence = msg.payload?.output?.sentence;
          if (!sentence || sentence.heartbeat) return;
          const outText = (sentence.text ?? '').trim();
          if (!outText) return;
          const isEnd = Boolean(sentence.sentence_end);
          const startMs = sentence.begin_time ?? sentence.start_time ?? 0;
          const endMs = sentence.end_time ?? elapsedMs;
          if (isEnd) {
            emittedFinalCount += 1;
            lastCommittedText = outText;
            lastProvisionalText = '';
          } else {
            lastProvisionalText = outText;
          }
          eventCb?.({
            text: outText,
            is_endpoint: isEnd,
            start_ms: startMs,
            end_ms: Math.max(startMs, endMs),
            already_polished: isEnd && modelAtStart.includes('message'),
          });
          return;
        }
        if (ev === 'task-finished') {
          finished = true;
          if (finishResolver) {
            const r = finishResolver;
            finishResolver = null;
            r();
          }
          return;
        }
        if (ev === 'task-failed') {
          const code = msg.payload?.code ?? 'task_failed';
          const errMsg = msg.payload?.message ?? '';
          markFailed(`${code}: ${errMsg}`.trim());
        }
      });

      socket.on('error', (err) => {
        markFailed(err.message || 'ws_error');
      });

      socket.on('close', () => {
        if (!finished && !closed && !failed) {
          markFailed('ws_closed_early');
        }
        if (finishResolver) {
          const r = finishResolver;
          finishResolver = null;
          r();
        }
      });
    };

    const connectPromise = openSocket();

    return {
      onEvent: (cb: (event: AsrPartialEvent) => void) => {
        eventCb = cb;
      },
      acceptPcm16: (pcm16: Int16Array, timestampMs?: number): AsrPartialEvent | null => {
        if (pcm16.length === 0) return null;
        fallbackChunks.push(new Int16Array(pcm16));
        elapsedMs = timestampMs ?? elapsedMs + Math.round((pcm16.length / 16000) * 1000);
        if (!failed) {
          pendingAudio.push(Buffer.from(int16ToBuffer(pcm16)));
          flushPendingAudio();
        }
        return null;
      },
      flush: (): AsrPartialEvent | null => {
        if (lastProvisionalText) {
          return {
            text: lastProvisionalText,
            is_endpoint: true,
            start_ms: 0,
            end_ms: elapsedMs,
          };
        }
        return null;
      },
      flushAsync: async (): Promise<AsrPartialEvent | null> => {
        await connectPromise;
        if (!failed && ws && ws.readyState === WsCtor.OPEN) {
          if (!started) {
            await new Promise<void>((r) => {
              const t = setTimeout(r, 1500);
              const prev = finishResolver;
              finishResolver = () => {
                clearTimeout(t);
                prev?.();
                r();
              };
            });
          }
          flushPendingAudio();
          if (started && !failed && !finished && ws.readyState === WsCtor.OPEN) {
            const donePromise = new Promise<void>((resolve) => {
              const timer = setTimeout(resolve, TASK_FINISH_TIMEOUT_MS);
              finishResolver = () => {
                clearTimeout(timer);
                resolve();
              };
            });
            try {
              ws.send(
                JSON.stringify({
                  header: {
                    action: 'finish-task',
                    task_id: taskId,
                    streaming: 'duplex',
                  },
                  payload: {},
                }),
              );
            } catch {
              markFailed('finish_task_send_failed');
            }
            await donePromise;
          }
        }

        if (!failed && emittedFinalCount > 0) {
          return null;
        }
        if (!failed && lastProvisionalText && lastProvisionalText !== lastCommittedText) {
          return {
            text: lastProvisionalText,
            is_endpoint: true,
            start_ms: 0,
            end_ms: elapsedMs,
          };
        }

        if (failed && fallback) {
          const allPcm = concatPcm16(fallbackChunks);
          if (allPcm.length >= 1600) {
            const fallbackText = await fallback.transcribeOffline(allPcm, currentHotwords);
            if (fallbackText.trim()) {
              return {
                text: fallbackText.trim(),
                is_endpoint: true,
                replace_utterance: true,
                start_ms: 0,
                end_ms: elapsedMs,
              };
            }
          }
        }
        return null;
      },
      updateHotwords: (lexicon: LexiconEntry[]) => {
        currentHotwords = [...lexicon];
      },
      close: () => {
        closed = true;
        if (startTimer) {
          clearTimeout(startTimer);
          startTimer = null;
        }
        if (ws) {
          try {
            ws.close();
          } catch {
            // ignore
          }
          ws = null;
        }
      },
    };
  }

  async transcribeOffline(pcm16: Int16Array, hotwords?: LexiconEntry[]): Promise<string> {
    if (pcm16.length < 1600) return '';
    const hasKey = await this.hasApiKey();
    if (!hasKey) {
      if (this.fallbackProvider) {
        return this.fallbackProvider.transcribeOffline(pcm16, hotwords);
      }
      return '';
    }

    const session = this.createSession(hotwords);
    const finals: string[] = [];
    session.onEvent?.((ev) => {
      if (ev.is_endpoint && ev.text) {
        finals.push(ev.text);
      }
    });

    const bytes = int16ToBuffer(pcm16);
    for (let offset = 0; offset < bytes.byteLength; offset += STREAM_CHUNK_BYTES) {
      const slice = bytes.subarray(offset, Math.min(offset + STREAM_CHUNK_BYTES, bytes.byteLength));
      const samples = Math.floor(slice.byteLength / 2);
      const chunk = new Int16Array(samples);
      for (let i = 0; i < samples; i += 1) {
        chunk[i] = slice.readInt16LE(i * 2);
      }
      session.acceptPcm16(chunk);
    }

    try {
      const tail = session.flushAsync ? await session.flushAsync() : session.flush();
      if (tail?.text) {
        if (tail.replace_utterance) {
          return tail.text.trim();
        }
        finals.push(tail.text);
      }
    } finally {
      session.close();
    }

    const combined = finals.join('').trim();
    if (combined) return combined;
    if (this.fallbackProvider) {
      return this.fallbackProvider.transcribeOffline(pcm16, hotwords);
    }
    return '';
  }

  async dispose(): Promise<void> {
    // Stateless per-session sockets
  }
}
