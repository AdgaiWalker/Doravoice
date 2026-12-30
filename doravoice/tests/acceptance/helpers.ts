import { createHash, randomBytes } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import type { DoraVoiceUtterance } from '@doravoice/core/types';

export const REPO_ROOT = path.resolve(import.meta.dir, '../..');

export interface IsolatedEnv {
  rootDir: string;
  homeDir: string;
  doravoiceHome: string;
  personalContextDir: string;
  env: Record<string, string>;
  cleanup: () => void;
}

export function createIsolatedEnv(prefix = 'doravoice-ac'): IsolatedEnv {
  const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), `${prefix}-`));
  const homeDir = path.join(rootDir, 'home');
  fs.mkdirSync(homeDir, { recursive: true, mode: 0o700 });
  const doravoiceHome = path.join(homeDir, '.doravoice');
  const personalContextDir = path.join(homeDir, '.personal-context');

  const baseEnv: Record<string, string> = {};
  for (const [k, v] of Object.entries(process.env)) {
    if (v !== undefined) {
      baseEnv[k] = v;
    }
  }
  baseEnv.HOME = homeDir;
  baseEnv.DORAVOICE_HOME = doravoiceHome;
  baseEnv.PERSONAL_CONTEXT_DIR = personalContextDir;
  baseEnv.NO_PROXY = '127.0.0.1,localhost,::1';
  baseEnv.no_proxy = '127.0.0.1,localhost,::1';
  delete baseEnv.HTTP_PROXY;
  delete baseEnv.HTTPS_PROXY;
  delete baseEnv.http_proxy;
  delete baseEnv.https_proxy;

  return {
    rootDir,
    homeDir,
    doravoiceHome,
    personalContextDir,
    env: baseEnv,
    cleanup: () => {
      try {
        fs.rmSync(rootDir, { recursive: true, force: true });
      } catch {
        // best-effort cleanup
      }
    },
  };
}

export async function withIsolatedEnv<T>(
  fn: (ctx: IsolatedEnv) => Promise<T>,
  prefix?: string,
): Promise<T> {
  const ctx = createIsolatedEnv(prefix);
  const prevHome = process.env.HOME;
  const prevDv = process.env.DORAVOICE_HOME;
  const prevPc = process.env.PERSONAL_CONTEXT_DIR;
  process.env.HOME = ctx.homeDir;
  process.env.DORAVOICE_HOME = ctx.doravoiceHome;
  process.env.PERSONAL_CONTEXT_DIR = ctx.personalContextDir;
  try {
    return await fn(ctx);
  } finally {
    if (prevHome === undefined) delete process.env.HOME;
    else process.env.HOME = prevHome;
    if (prevDv === undefined) delete process.env.DORAVOICE_HOME;
    else process.env.DORAVOICE_HOME = prevDv;
    if (prevPc === undefined) delete process.env.PERSONAL_CONTEXT_DIR;
    else process.env.PERSONAL_CONTEXT_DIR = prevPc;
    ctx.cleanup();
  }
}

export async function loadRepoModule<T = Record<string, unknown>>(relPath: string): Promise<T> {
  const absPath = path.resolve(REPO_ROOT, relPath);
  if (!fs.existsSync(absPath)) {
    throw new Error(`Missing module: ${relPath}`);
  }
  return (await import(pathToFileURL(absPath).href)) as T;
}

export function sha256Hex(data: Uint8Array | string): string {
  return createHash('sha256').update(data).digest('hex');
}

export function makeVoicedPcm16(durationMs: number, sampleRate = 16000, freqHz = 240): Int16Array {
  const totalSamples = Math.floor((sampleRate * durationMs) / 1000);
  const out = new Int16Array(totalSamples);
  for (let i = 0; i < totalSamples; i++) {
    const t = i / sampleRate;
    const amp = 0.25 * (Math.sin(2 * Math.PI * freqHz * t) + 0.4 * Math.sin(2 * Math.PI * freqHz * 2 * t));
    out[i] = Math.max(-32767, Math.min(32767, Math.round(amp * 32767)));
  }
  return out;
}

export function makeSilentPcm16(durationMs: number, sampleRate = 16000): Int16Array {
  return new Int16Array(Math.floor((sampleRate * durationMs) / 1000));
}

export function pcm16ToBytes(pcm: Int16Array): Uint8Array {
  return new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength);
}

export function pcm16ToBase64(pcm: Int16Array): string {
  return Buffer.from(pcm.buffer, pcm.byteOffset, pcm.byteLength).toString('base64');
}

export function percentile(sortedOrUnsorted: number[], p: number): number {
  if (sortedOrUnsorted.length === 0) return 0;
  const arr = [...sortedOrUnsorted].sort((a, b) => a - b);
  const idx = Math.min(arr.length - 1, Math.max(0, Math.ceil((p / 100) * arr.length) - 1));
  return arr[idx]!;
}

export function makeUtterance(
  overrides: Partial<DoraVoiceUtterance> & { id?: string } = {},
): DoraVoiceUtterance {
  const now = Date.now();
  const tStart = overrides.t_start ?? new Date(now - 5000).toISOString();
  const tEnd = overrides.t_end ?? new Date(now).toISOString();
  const cleanText = overrides.clean_text ?? '测试一条语音记录。';
  const verbatimRaw = overrides.verbatim_raw ?? `嗯，${cleanText}`;
  const id = overrides.id ?? `utt_${randomBytes(6).toString('hex')}`;
  return {
    schema: 'doravoice-utterance/v1',
    id,
    t_start: tStart,
    t_end: tEnd,
    ingested_at: overrides.ingested_at ?? tEnd,
    duration_ms: overrides.duration_ms ?? Math.max(100, Date.parse(tEnd) - Date.parse(tStart)),
    device: overrides.device ?? { kind: 'desktop_mac', model: 'MacBook Pro' },
    output_action: overrides.output_action ?? 'silent_archive',
    scene: overrides.scene ?? {
      state: 'active_window',
      app_id: 'com.apple.Terminal',
      app_name: 'Terminal',
      window_title: 'doravoice',
    },
    verbatim_raw: verbatimRaw,
    clean_text: cleanText,
    removed_fillers: overrides.removed_fillers ?? ['嗯'],
    cues: overrides.cues ?? { self_corrected: false, max_pause_ms: 0 },
    segments: overrides.segments ?? [
      {
        t0_ms: 0,
        t1_ms: 5000,
        t_abs_start: tStart,
        t_abs_end: tEnd,
        raw: verbatimRaw,
        clean: cleanText,
      },
    ],
    counts: overrides.counts ?? {
      verbatim_chars: verbatimRaw.length,
      clean_chars: cleanText.length,
    },
    audio: overrides.audio ?? {
      tier: 'hot_local',
      local_rel_path: null,
      sha256: sha256Hex('dummy-audio'),
      bytes: 0,
      github_release_tag: null,
      github_asset_id: null,
    },
    redacted_count: overrides.redacted_count ?? 0,
  };
}

export async function runCommandCapture(
  cmd: string[],
  opts: { cwd?: string; env?: Record<string, string>; timeoutMs?: number } = {},
): Promise<{ exitCode: number; stdout: string; stderr: string; durationMs: number }> {
  const t0 = performance.now();
  const proc = Bun.spawn(cmd, {
    cwd: opts.cwd ?? REPO_ROOT,
    env: opts.env ?? process.env,
    stdout: 'pipe',
    stderr: 'pipe',
  });
  let timedOut = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  if (opts.timeoutMs && opts.timeoutMs > 0) {
    timer = setTimeout(() => {
      timedOut = true;
      try {
        proc.kill('SIGKILL');
      } catch {
        // ignore
      }
    }, opts.timeoutMs);
  }
  const [stdout, stderr, exitCode] = await Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
    proc.exited,
  ]);
  if (timer) clearTimeout(timer);
  const durationMs = performance.now() - t0;
  if (timedOut) {
    throw new Error(`Command timed out after ${opts.timeoutMs}ms: ${cmd.join(' ')}`);
  }
  return { exitCode, stdout, stderr, durationMs };
}

export interface RunningServerHandle {
  baseUrl: string;
  wsUrl: string;
  token: string;
  pid?: number;
  stop: () => Promise<void>;
}

export async function startTestServer(opts: {
  env: Record<string, string>;
  token?: string;
  asrMode?: 'mock' | 'auto' | 'sensevoice';
  refineMode?: 'local_only' | 'cloud_with_local_fallback';
  llmBaseUrl?: string;
  githubConfig?: Record<string, unknown>;
}): Promise<RunningServerHandle> {
  const token = opts.token ?? `dv_test_${randomBytes(12).toString('hex')}`;
  const port = await getEphemeralPort();
  const serverMod = await loadRepoModule<Record<string, unknown>>('packages/server/src/index.ts');

  const startFn =
    (serverMod.startServer as undefined | ((cfg: Record<string, unknown>) => Promise<unknown>)) ??
    (serverMod.createServer as undefined | ((cfg: Record<string, unknown>) => Promise<unknown>)) ??
    (serverMod.startGatewayServer as undefined | ((cfg: Record<string, unknown>) => Promise<unknown>));

  if (typeof startFn === 'function') {
    const { MockAsrProvider, SherpaAsrProvider } = await import('@doravoice/core/asr');
    const { RefineEngine } = await import('@doravoice/core/refine');
    const { MemoryCredentialStore } = await import('@doravoice/core/privacy');
    const credStore = new MemoryCredentialStore();
    if (opts.env.DORAVOICE_LLM_API_KEY) {
      await credStore.setSecret('llm_api_key', opts.env.DORAVOICE_LLM_API_KEY);
    }

    const realModelDir = path.join(os.homedir(), '.dsh/speech-to-text/sensevoice/models');
    const asr =
      opts.asrMode === 'mock'
        ? new MockAsrProvider()
        : new SherpaAsrProvider({
            modelDir: realModelDir,
            mode: opts.asrMode ?? 'auto',
          });
    const refine = new RefineEngine({
      baseUrl: opts.llmBaseUrl,
      apiKey: opts.env.DORAVOICE_LLM_API_KEY ?? null,
      credentialStore: credStore,
    });

    const prevEnv: Record<string, string | undefined> = {};
    const patch: Record<string, string> = {
      ...opts.env,
      DORAVOICE_GATEWAY_TOKEN: token,
      DORAVOICE_PORT: String(port),
      PORT: String(port),
      DORAVOICE_ASR_MODE: opts.asrMode ?? 'mock',
      DORAVOICE_REFINE_MODE: opts.refineMode ?? 'local_only',
    };
    if (opts.llmBaseUrl) patch.DORAVOICE_LLM_BASE_URL = opts.llmBaseUrl;
    for (const [k, v] of Object.entries(patch)) {
      prevEnv[k] = process.env[k];
      process.env[k] = v;
    }
    try {
      const handle = (await startFn({
        port,
        host: '127.0.0.1',
        token,
        homeDir: opts.env.DORAVOICE_HOME,
        contextDir: opts.env.PERSONAL_CONTEXT_DIR,
        asr,
        refine,
        credentialStore: credStore,
      })) as
        | {
            port?: number;
            httpServer?: { closeAllConnections?: () => void };
            wss?: { clients?: Iterable<{ terminate?: () => void }> };
            close?: () => Promise<void> | void;
            stop?: () => Promise<void> | void;
          }
        | undefined;

      const actualPort = typeof handle?.port === 'number' && handle.port > 0 ? handle.port : port;
      return {
        baseUrl: `http://127.0.0.1:${actualPort}`,
        wsUrl: `ws://127.0.0.1:${actualPort}/ws`,
        token,
        stop: async () => {
          try {
            if (handle?.wss?.clients) {
              for (const client of handle.wss.clients) {
                try {
                  client.terminate?.();
                } catch {
                  // ignore
                }
              }
            }
            try {
              handle?.httpServer?.closeAllConnections?.();
            } catch {
              // ignore
            }
            if (handle && typeof handle.close === 'function') {
              await Promise.race([Promise.resolve(handle.close()), Bun.sleep(1000)]);
            } else if (handle && typeof handle.stop === 'function') {
              await Promise.race([Promise.resolve(handle.stop()), Bun.sleep(1000)]);
            }
          } finally {
            for (const [k, v] of Object.entries(prevEnv)) {
              if (v === undefined) delete process.env[k];
              else process.env[k] = v;
            }
          }
        },
      };
    } catch (err) {
      for (const [k, v] of Object.entries(prevEnv)) {
        if (v === undefined) delete process.env[k];
        else process.env[k] = v;
      }
      throw err;
    }
  }

  // Fallback: spawn packages/server/src/index.ts as child process
  const childEnv: Record<string, string> = {
    ...opts.env,
    PORT: String(port),
    DORAVOICE_PORT: String(port),
    HOST: '127.0.0.1',
    DORAVOICE_HOST: '127.0.0.1',
    DORAVOICE_GATEWAY_TOKEN: token,
    DORAVOICE_ASR_MODE: opts.asrMode ?? 'mock',
    DORAVOICE_REFINE_MODE: opts.refineMode ?? 'local_only',
  };
  if (opts.llmBaseUrl) childEnv.DORAVOICE_LLM_BASE_URL = opts.llmBaseUrl;

  const proc = Bun.spawn(['bun', 'run', path.resolve(REPO_ROOT, 'packages/server/src/index.ts')], {
    cwd: REPO_ROOT,
    env: childEnv,
    stdout: 'pipe',
    stderr: 'pipe',
  });

  const baseUrl = `http://127.0.0.1:${port}`;
  const deadline = Date.now() + 8000;
  let ready = false;
  while (Date.now() < deadline) {
    try {
      const res = await loopbackFetch(`${baseUrl}/healthz`);
      if (res.status < 500) {
        ready = true;
        break;
      }
    } catch {
      // retry
    }
    await Bun.sleep(50);
  }
  if (!ready) {
    try {
      proc.kill('SIGKILL');
    } catch {
      // ignore
    }
    throw new Error('Server failed to start or answer /health within 8s');
  }

  return {
    baseUrl,
    wsUrl: `ws://127.0.0.1:${port}/ws`,
    token,
    pid: proc.pid,
    stop: async () => {
      try {
        proc.kill('SIGTERM');
      } catch {
        // ignore
      }
      await Promise.race([proc.exited, Bun.sleep(2000)]);
      try {
        proc.kill('SIGKILL');
      } catch {
        // ignore
      }
    },
  };
}

export async function getEphemeralPort(): Promise<number> {
  return await new Promise((resolve, reject) => {
    const srv = http.createServer();
    srv.listen(0, '127.0.0.1', () => {
      const addr = srv.address();
      if (!addr || typeof addr === 'string') {
        srv.close();
        reject(new Error('Failed to bind ephemeral port'));
        return;
      }
      const port = addr.port;
      srv.close(() => resolve(port));
    });
    srv.on('error', reject);
  });
}

export async function loopbackFetch(
  input: URL | RequestInfo,
  init: RequestInit = {},
): Promise<Response> {
  // Node/Bun fetch respects proxy env vars if set; ensure explicit bypass via env cleanup
  return await fetch(input, init);
}

export function assert(cond: unknown, msg: string): asserts cond {
  if (!cond) {
    throw new Error(msg);
  }
}

export async function startMockOpenAIServer(handler: (reqBody: Record<string, unknown>, req: http.IncomingMessage) => Promise<{
  status?: number;
  delayMs?: number;
  body: unknown;
}>): Promise<{ baseUrl: string; getRequestCount: () => number; stop: () => Promise<void> }> {
  let count = 0;
  const server = http.createServer(async (req, res) => {
    count++;
    const chunks: Buffer[] = [];
    for await (const c of req) chunks.push(Buffer.from(c));
    let parsed: Record<string, unknown> = {};
    try {
      parsed = JSON.parse(Buffer.concat(chunks).toString('utf8')) as Record<string, unknown>;
    } catch {
      parsed = {};
    }
    const result = await handler(parsed, req);
    if (result.delayMs && result.delayMs > 0) {
      await Bun.sleep(result.delayMs);
    }
    if (res.destroyed || res.writableEnded) return;
    res.statusCode = result.status ?? 200;
    res.setHeader('Content-Type', 'application/json');
    res.end(JSON.stringify(result.body));
  });

  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const addr = server.address() as { port: number };
  return {
    baseUrl: `http://127.0.0.1:${addr.port}/v1`,
    getRequestCount: () => count,
    stop: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}
