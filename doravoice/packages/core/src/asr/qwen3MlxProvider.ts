import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as readline from 'node:readline';
import { encodeWavPcm16 } from '../storage/oggOpus.ts';
import type {
  AsrPartialEvent,
  AsrProvider,
  AsrStreamSession,
  LexiconEntry,
} from '../types/index.ts';

const SAMPLE_RATE = 16000;
const DEFAULT_MLX_MODEL = 'mlx-community/Qwen3-ASR-0.6B-6bit';
const INIT_TIMEOUT_MS = 90_000;
const REQUEST_TIMEOUT_MS = 30_000;

export interface Qwen3MlxAsrConfig {
  modelId?: string;
  pythonBin?: string;
  workerScript?: string;
  previewProvider?: AsrProvider | null;
}

interface PendingRequest {
  resolve: (res: { ok: boolean; text?: string; error?: string; latency_ms?: number }) => void;
  reject: (err: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

function effectiveHomeDir(): string {
  const envHome = process.env.HOME?.trim();
  return envHome && envHome.length > 0 ? envHome : os.homedir();
}

function resolveDefaultPythonBin(): string {
  const envPy = process.env.DORAVOICE_MLX_PYTHON?.trim();
  if (envPy) return envPy;
  const candidates = [
    path.join(effectiveHomeDir(), '.doravoice', 'venv-mlx', 'bin', 'python3'),
    path.join(os.homedir(), '.doravoice', 'venv-mlx', 'bin', 'python3'),
  ];
  return candidates.find((p) => fs.existsSync(p)) ?? candidates[0]!;
}

function resolveDefaultWorkerScript(): string {
  const envScript = process.env.DORAVOICE_MLX_WORKER_PATH?.trim();
  if (envScript) return envScript;
  const dir = import.meta.dir ?? path.dirname(new URL(import.meta.url).pathname);
  const candidates = [
    path.join(dir, 'qwen3_mlx_worker.py'),
    path.join(effectiveHomeDir(), '.doravoice', 'runtime', 'packages', 'core', 'src', 'asr', 'qwen3_mlx_worker.py'),
  ];
  return candidates.find((p) => fs.existsSync(p)) ?? candidates[0]!;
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

function buildHotwordContext(hotwords?: LexiconEntry[]): string {
  if (!hotwords || hotwords.length === 0) return '';
  const terms = [...hotwords]
    .sort((a, b) => (b.freq ?? 0) - (a.freq ?? 0))
    .slice(0, 30)
    .map((e) => e.term.trim())
    .filter((t) => t.length > 0 && t.length <= 32);
  if (terms.length === 0) return '';
  return terms.join('、');
}

export class Qwen3MlxAsrProvider implements AsrProvider {
  readonly name = 'qwen3-mlx-asr';
  private readonly modelId: string;
  private readonly pythonBin: string;
  private readonly workerScript: string;
  private readonly previewProvider: AsrProvider | null;
  private child: ChildProcessWithoutNullStreams | null = null;
  private ready = false;
  private disposed = false;
  private initPromise: Promise<void> | null = null;
  private restarts = 0;
  private pending = new Map<string, PendingRequest>();

  constructor(config: Qwen3MlxAsrConfig = {}) {
    this.modelId =
      config.modelId?.trim() ||
      process.env.DORAVOICE_QWEN3_MLX_MODEL?.trim() ||
      DEFAULT_MLX_MODEL;
    this.pythonBin = config.pythonBin?.trim() || resolveDefaultPythonBin();
    this.workerScript = config.workerScript?.trim() || resolveDefaultWorkerScript();
    this.previewProvider = config.previewProvider ?? null;
  }

  getModelId(): string {
    return this.modelId;
  }

  isAvailable(): boolean {
    return fs.existsSync(this.pythonBin) && fs.existsSync(this.workerScript);
  }

  isReady(): boolean {
    return this.ready || Boolean(this.previewProvider?.isReady());
  }

  isWorkerReady(): boolean {
    return this.ready;
  }

  async init(): Promise<void> {
    if (this.ready && this.child) return;
    if (this.initPromise) return this.initPromise;
    this.disposed = false;
    this.initPromise = this.spawnWorker().finally(() => {
      this.initPromise = null;
    });
    return this.initPromise;
  }

  private async spawnWorker(): Promise<void> {
    if (!this.isAvailable()) {
      throw new Error(
        `Qwen3 MLX environment missing (python=${this.pythonBin}, worker=${this.workerScript})`,
      );
    }
    this.killChild();

    await new Promise<void>((resolve, reject) => {
      let settled = false;
      const proc = spawn(this.pythonBin, [this.workerScript], {
        stdio: ['pipe', 'pipe', 'pipe'],
        env: {
          ...process.env,
          DORAVOICE_QWEN3_MLX_MODEL: this.modelId,
          PYTHONUNBUFFERED: '1',
        },
      });
      this.child = proc;

      const initTimer = setTimeout(() => {
        if (!settled) {
          settled = true;
          this.killChild();
          reject(new Error('Qwen3 MLX worker startup timed out'));
        }
      }, INIT_TIMEOUT_MS);

      const rl = readline.createInterface({ input: proc.stdout });
      rl.on('line', (line) => {
        const trimmed = line.trim();
        if (!trimmed) return;
        let msg: Record<string, unknown>;
        try {
          msg = JSON.parse(trimmed) as Record<string, unknown>;
        } catch {
          return;
        }
        if (typeof msg.ready === 'boolean') {
          clearTimeout(initTimer);
          if (!settled) {
            settled = true;
            if (msg.ready) {
              this.ready = true;
              resolve();
            } else {
              this.ready = false;
              reject(new Error(String(msg.error ?? 'Qwen3 MLX worker failed to initialize')));
            }
          }
          return;
        }
        const id = typeof msg.id === 'string' ? msg.id : '';
        const pending = this.pending.get(id);
        if (pending) {
          this.pending.delete(id);
          clearTimeout(pending.timer);
          pending.resolve({
            ok: Boolean(msg.ok),
            text: typeof msg.text === 'string' ? msg.text : undefined,
            error: typeof msg.error === 'string' ? msg.error : undefined,
            latency_ms: typeof msg.latency_ms === 'number' ? msg.latency_ms : undefined,
          });
        }
      });

      proc.stderr.on('data', () => {
        // Drain stderr so child never blocks
      });

      proc.on('exit', (code) => {
        clearTimeout(initTimer);
        this.ready = false;
        if (this.child === proc) {
          this.child = null;
        }
        for (const [, p] of this.pending) {
          clearTimeout(p.timer);
          p.reject(new Error(`Qwen3 MLX worker exited (code=${code})`));
        }
        this.pending.clear();
        if (!settled) {
          settled = true;
          reject(new Error(`Qwen3 MLX worker exited during startup (code=${code})`));
        }
      });

      proc.on('error', (err) => {
        clearTimeout(initTimer);
        this.ready = false;
        if (!settled) {
          settled = true;
          reject(err);
        }
      });
    });
  }

  private killChild(): void {
    const proc = this.child;
    this.child = null;
    this.ready = false;
    if (proc) {
      try {
        proc.kill('SIGTERM');
      } catch {
        // ignore
      }
    }
  }

  private async transcribePcmViaWorker(
    pcm16: Int16Array,
    hotwords?: LexiconEntry[],
  ): Promise<string> {
    if (pcm16.length < 1600) return '';
    if (!this.ready || !this.child) {
      await this.init();
    }
    const wavBytes = encodeWavPcm16(pcm16, SAMPLE_RATE, 1);
    const tmpWav = path.join(os.tmpdir(), `dv-qwen3-${randomUUID()}.wav`);
    fs.writeFileSync(tmpWav, wavBytes, { mode: 0o600 });
    const context = buildHotwordContext(hotwords);

    try {
      const res = await this.sendWorkerRequest({
        wav_path: tmpWav,
        ...(context ? { context } : {}),
      });
      if (!res.ok) {
        throw new Error(res.error ?? 'Qwen3 MLX transcribe failed');
      }
      return (res.text ?? '').trim();
    } catch (err) {
      if (!this.disposed && this.restarts < 1) {
        this.restarts += 1;
        await this.spawnWorker();
        const retry = await this.sendWorkerRequest({
          wav_path: tmpWav,
          ...(context ? { context } : {}),
        });
        if (!retry.ok) {
          throw new Error(retry.error ?? 'Qwen3 MLX transcribe retry failed');
        }
        return (retry.text ?? '').trim();
      }
      throw err;
    } finally {
      try {
        fs.unlinkSync(tmpWav);
      } catch {
        // ignore cleanup failure
      }
    }
  }

  private sendWorkerRequest(payload: Record<string, unknown>): Promise<{
    ok: boolean;
    text?: string;
    error?: string;
    latency_ms?: number;
  }> {
    const proc = this.child;
    if (!proc || !proc.stdin.writable) {
      return Promise.reject(new Error('Qwen3 MLX worker stdin unavailable'));
    }
    const id = randomUUID();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error('Qwen3 MLX transcribe timed out'));
      }, REQUEST_TIMEOUT_MS);
      this.pending.set(id, { resolve, reject, timer });
      try {
        proc.stdin.write(`${JSON.stringify({ id, ...payload })}\n`);
      } catch (err) {
        this.pending.delete(id);
        clearTimeout(timer);
        reject(err instanceof Error ? err : new Error(String(err)));
      }
    });
  }

  createSession(hotwords?: LexiconEntry[]): AsrStreamSession {
    const previewSession = this.previewProvider?.isReady()
      ? this.previewProvider.createSession(hotwords)
      : null;
    const chunks: Int16Array[] = [];
    let currentHotwords = hotwords ? [...hotwords] : [];
    let elapsedMs = 0;
    let previewParts: string[] = [];
    let currentPartial = '';

    return {
      acceptPcm16: (pcm16: Int16Array, timestampMs?: number): AsrPartialEvent | null => {
        if (pcm16.length === 0) return null;
        chunks.push(new Int16Array(pcm16));
        elapsedMs = timestampMs ?? elapsedMs + Math.round((pcm16.length / SAMPLE_RATE) * 1000);
        if (!previewSession) return null;
        const ev = previewSession.acceptPcm16(pcm16, elapsedMs);
        if (!ev || !ev.text) return null;
        if (ev.is_endpoint) {
          previewParts.push(ev.text);
          currentPartial = '';
          const combined = previewParts.join('，');
          return {
            text: combined,
            is_endpoint: false,
            start_ms: 0,
            end_ms: elapsedMs,
          };
        }
        currentPartial = ev.text;
        const combined = previewParts.length > 0 ? `${previewParts.join('，')}，${ev.text}` : ev.text;
        return {
          text: combined,
          is_endpoint: false,
          start_ms: 0,
          end_ms: elapsedMs,
        };
      },
      flush: (): AsrPartialEvent | null => {
        const previewFlushed = previewSession?.flush()?.text ?? currentPartial;
        const fallback = [...previewParts, previewFlushed].filter(Boolean).join('，').trim();
        if (!fallback) return null;
        return {
          text: fallback,
          is_endpoint: true,
          start_ms: 0,
          end_ms: elapsedMs,
        };
      },
      flushAsync: async (): Promise<AsrPartialEvent | null> => {
        const previewFlushed = previewSession?.flush()?.text ?? currentPartial;
        const fallback = [...previewParts, previewFlushed].filter(Boolean).join('，').trim();
        const fullPcm = concatPcm16(chunks);
        if (fullPcm.length < 1600) {
          return fallback
            ? { text: fallback, is_endpoint: true, start_ms: 0, end_ms: elapsedMs }
            : null;
        }
        try {
          const text = await this.transcribePcmViaWorker(fullPcm, currentHotwords);
          if (text) {
            return {
              text,
              is_endpoint: true,
              replace_utterance: true,
              start_ms: 0,
              end_ms: elapsedMs,
            };
          }
        } catch {
          // Graceful fallback to local Sherpa preview/offline transcript
        }
        if (fallback) {
          return {
            text: fallback,
            is_endpoint: true,
            replace_utterance: true,
            start_ms: 0,
            end_ms: elapsedMs,
          };
        }
        return null;
      },
      updateHotwords: (lexicon: LexiconEntry[]) => {
        currentHotwords = [...lexicon];
        previewSession?.updateHotwords(lexicon);
      },
      close: () => {
        try {
          previewSession?.close();
        } catch {
          // ignore
        }
      },
    };
  }

  async transcribeOffline(pcm16: Int16Array, hotwords?: LexiconEntry[]): Promise<string> {
    try {
      const text = await this.transcribePcmViaWorker(pcm16, hotwords);
      if (text) return text;
    } catch {
      // Fallback to preview provider if available
    }
    if (this.previewProvider) {
      return this.previewProvider.transcribeOffline(pcm16, hotwords);
    }
    return '';
  }

  async dispose(): Promise<void> {
    this.disposed = true;
    const proc = this.child;
    if (proc && proc.stdin.writable) {
      try {
        proc.stdin.write(`${JSON.stringify({ id: 'shutdown', cmd: 'shutdown' })}\n`);
      } catch {
        // ignore
      }
    }
    await new Promise((r) => setTimeout(r, 150));
    this.killChild();
  }
}
