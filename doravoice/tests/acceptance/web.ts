import fs from 'node:fs';
import path from 'node:path';
import { encodeOggOpus, encodeWavPcm16, LocalStorageEngine } from '@doravoice/core/storage';
import type { DoraVoiceUtterance, WsClientFrame, WsServerFrame } from '@doravoice/core/types';
import type { AcceptanceCaseDefinition } from './types.ts';
import {
  assert,
  loadRepoModule,
  loopbackFetch,
  makeUtterance,
  makeVoicedPcm16,
  pcm16ToBase64,
  pcm16ToBytes,
  REPO_ROOT,
  runCommandCapture,
  sha256Hex,
  startTestServer,
  withIsolatedEnv,
} from './helpers.ts';

/**
 * Minimal spec-faithful in-memory IndexedDB shim for running packages/web/src/offline/offlineQueue.ts
 * under Bun/Node without a browser DOM.
 */
function installInMemoryIndexedDB(): () => void {
  const databases = new Map<string, Map<string, Map<string, unknown>>>();
  const prevIdb = (globalThis as Record<string, unknown>).indexedDB;

  const makeReq = () => {
    const req: Record<string, unknown> = {
      result: undefined,
      error: null,
      onsuccess: null,
      onerror: null,
      onupgradeneeded: null,
    };
    return req;
  };

  const fire = (req: Record<string, unknown>, cbName: 'onsuccess' | 'onerror' | 'onupgradeneeded', extra?: unknown) => {
    queueMicrotask(() => {
      const fn = req[cbName] as ((ev: unknown) => void) | null | undefined;
      if (typeof fn === 'function') {
        fn({ target: req, ...(typeof extra === 'object' && extra ? extra : {}) });
      }
    });
  };

  const fakeIdb = {
    open(name: string, _version?: number) {
      const req = makeReq();
      const existed = databases.has(name);
      if (!existed) {
        databases.set(name, new Map());
      }
      const stores = databases.get(name)!;

      const dbObj: Record<string, unknown> = {
        name,
        objectStoreNames: {
          contains: (s: string) => stores.has(s),
        },
        createObjectStore(storeName: string, opts?: { keyPath?: string }) {
          if (!stores.has(storeName)) {
            stores.set(storeName, new Map());
          }
          const kp = opts?.keyPath ?? 'id';
          return makeStoreProxy(stores.get(storeName)!, kp);
        },
        transaction(storeNames: string | string[], _mode?: string) {
          const list = Array.isArray(storeNames) ? storeNames : [storeNames];
          const tx: Record<string, unknown> = {
            oncomplete: null,
            onerror: null,
            onabort: null,
            objectStore(storeName: string) {
              if (!stores.has(storeName)) stores.set(storeName, new Map());
              return makeStoreProxy(stores.get(storeName)!, 'client_utterance_id', () => {
                queueMicrotask(() => {
                  const fn = tx.oncomplete as ((ev: unknown) => void) | null;
                  if (typeof fn === 'function') fn({ target: tx });
                });
              });
            },
          };
          void list;
          return tx;
        },
        close() {},
      };

      function makeStoreProxy(
        map: Map<string, unknown>,
        defaultKeyPath: string,
        onMutate?: () => void,
      ) {
        const resolveKey = (val: unknown, key?: unknown): string => {
          if (key !== undefined && key !== null) return String(key);
          if (val && typeof val === 'object') {
            const rec = val as Record<string, unknown>;
            const k = rec[defaultKeyPath] ?? rec.client_utterance_id ?? rec.id ?? rec.seq_id;
            if (k !== undefined) return String(k);
          }
          return String(map.size + 1);
        };

        return {
          keyPath: defaultKeyPath,
          createIndex() {
            return {};
          },
          index() {
            return {
              getAll: () => {
                const r = makeReq();
                r.result = [...map.values()];
                fire(r, 'onsuccess');
                return r;
              },
            };
          },
          put(val: unknown, key?: unknown) {
            const r = makeReq();
            const k = resolveKey(val, key);
            map.set(k, val);
            r.result = k;
            fire(r, 'onsuccess');
            onMutate?.();
            return r;
          },
          add(val: unknown, key?: unknown) {
            const r = makeReq();
            const k = resolveKey(val, key);
            map.set(k, val);
            r.result = k;
            fire(r, 'onsuccess');
            onMutate?.();
            return r;
          },
          get(key: unknown) {
            const r = makeReq();
            r.result = map.get(String(key));
            fire(r, 'onsuccess');
            return r;
          },
          getAll() {
            const r = makeReq();
            r.result = [...map.values()];
            fire(r, 'onsuccess');
            return r;
          },
          delete(key: unknown) {
            const r = makeReq();
            map.delete(String(key));
            r.result = undefined;
            fire(r, 'onsuccess');
            onMutate?.();
            return r;
          },
          clear() {
            const r = makeReq();
            map.clear();
            fire(r, 'onsuccess');
            onMutate?.();
            return r;
          },
          count() {
            const r = makeReq();
            r.result = map.size;
            fire(r, 'onsuccess');
            return r;
          },
        };
      }

      req.result = dbObj;
      queueMicrotask(() => {
        if (!existed && typeof req.onupgradeneeded === 'function') {
          (req.onupgradeneeded as (ev: unknown) => void)({ target: req });
        }
        if (typeof req.onsuccess === 'function') {
          (req.onsuccess as (ev: unknown) => void)({ target: req });
        }
      });
      return req;
    },
  };

  (globalThis as Record<string, unknown>).indexedDB = fakeIdb;
  return () => {
    if (prevIdb === undefined) {
      delete (globalThis as Record<string, unknown>).indexedDB;
    } else {
      (globalThis as Record<string, unknown>).indexedDB = prevIdb;
    }
  };
}

export const webCases: AcceptanceCaseDefinition[] = [
  {
    id: 'AC-WEB-01',
    level: 'P0',
    domain: 'web',
    suites: ['all', 'web'],
    threshold: 'unauth==401/403 (100%) && valid_ws_handshake < 100ms && vite build exit==0',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        // 1. Verify packages/web vite build produces PWA artifacts
        const buildRes = await runCommandCapture(['bun', 'run', 'build'], {
          cwd: path.join(REPO_ROOT, 'packages/web'),
          env: ctx.env,
          timeoutMs: 60_000,
        });
        assert(
          buildRes.exitCode === 0,
          `packages/web vite build failed: ${buildRes.stderr || buildRes.stdout}`,
        );
        const distDir = path.join(REPO_ROOT, 'packages/web/dist');
        for (const asset of ['index.html', 'manifest.json', 'sw.js', 'pcm-worklet.js']) {
          assert(fs.existsSync(path.join(distDir, asset)), `Missing web dist artifact: ${asset}`);
        }

        // 2. Start server and verify HTTP + WS auth gates
        const srv = await startTestServer({
          env: ctx.env,
          asrMode: 'mock',
          refineMode: 'local_only',
        });

        try {
          const unauthUrls = [
            `${srv.baseUrl}/api/v1/stats`,
            `${srv.baseUrl}/api/v1/search?q=test`,
          ];
          for (const url of unauthUrls) {
            const noToken = await loopbackFetch(url);
            assert(
              noToken.status === 401 || noToken.status === 403,
              `Expected 401/403 without token for ${url}, got ${noToken.status}`,
            );
            const badToken = await loopbackFetch(url, {
              headers: { Authorization: 'Bearer wrong-token-999' },
            });
            assert(
              badToken.status === 401 || badToken.status === 403,
              `Expected 401/403 with wrong token for ${url}, got ${badToken.status}`,
            );
          }

          // Unauthorized WS upgrade must fail
          const badWsRejected = await new Promise<boolean>((resolve) => {
            const ws = new WebSocket(`${srv.wsUrl}?token=bad_token`);
            const timer = setTimeout(() => resolve(false), 3000);
            ws.addEventListener('open', () => {
              clearTimeout(timer);
              ws.close();
              resolve(false);
            });
            ws.addEventListener('error', () => {
              clearTimeout(timer);
              resolve(true);
            });
            ws.addEventListener('close', () => {
              clearTimeout(timer);
              resolve(true);
            });
          });
          assert(badWsRejected, 'Unauthorized WS connection was NOT rejected');

          // Valid WS handshake via Sec-WebSocket-Protocol (browser PWA style) < 100ms
          const t0 = performance.now();
          const handshakeMs = await new Promise<number>((resolve, reject) => {
            const ws = new WebSocket(srv.wsUrl, [`doravoice.bearer.${srv.token}`]);
            const timer = setTimeout(() => reject(new Error('Valid WS handshake timed out')), 3000);
            ws.addEventListener('open', () => {
              const dt = performance.now() - t0;
              clearTimeout(timer);
              const startFrame: WsClientFrame = {
                type: 'start',
                t_start: new Date().toISOString(),
                sample_rate: 16000,
                channels: 1,
                device: { kind: 'mobile_web', model: 'Redmi K80 (Chrome Android)' },
                mode: 'web',
              };
              ws.send(JSON.stringify(startFrame));
              ws.send(
                JSON.stringify({
                  type: 'audio_chunk',
                  seq: 1,
                  pcm_base64: pcm16ToBase64(makeVoicedPcm16(100)),
                  rms_dbfs: -18,
                } satisfies WsClientFrame),
              );
              ws.send(JSON.stringify({ type: 'stop', output_action: 'archived_web' } satisfies WsClientFrame));
            });
            ws.addEventListener('message', (ev) => {
              const frame = JSON.parse(String(ev.data)) as WsServerFrame;
              if (frame.type === 'final') {
                ws.close();
                resolve(performance.now() - t0);
              }
            });
            ws.addEventListener('error', () => {
              clearTimeout(timer);
              reject(new Error('Valid WS connection failed'));
            });
          });

          assert(handshakeMs < 100, `Valid WS handshake+roundtrip took ${handshakeMs.toFixed(1)}ms (>= 100ms)`);

          return {
            measured: `unauth=401/403, ws_handshake_roundtrip=${handshakeMs.toFixed(1)}ms, vite_dist=ok`,
          };
        } finally {
          await srv.stop();
        }
      }, 'ac-web-01');
    },
  },

  {
    id: 'AC-WEB-02',
    level: 'P1',
    domain: 'web',
    suites: ['all', 'web'],
    threshold: 'active released===false && stop release <= 1000ms',
    run: async () => {
      const wakeMod = await loadRepoModule<Record<string, unknown>>('packages/web/src/audio/wakeLock.ts');
      const prevNavigator = (globalThis as Record<string, unknown>).navigator;

      const lockState: { released: boolean; releaseCallAt: number } = {
        released: false,
        releaseCallAt: 0,
      };
      const sentinel = {
        get released() {
          return lockState.released;
        },
        type: 'screen',
        async release() {
          lockState.released = true;
          lockState.releaseCallAt = performance.now();
        },
        addEventListener() {},
        removeEventListener() {},
      };

      let requestCount = 0;
      (globalThis as Record<string, unknown>).navigator = {
        wakeLock: {
          async request(kind: string) {
            assert(kind === 'screen', `Expected wakeLock.request('screen'), got ${kind}`);
            requestCount++;
            lockState.released = false;
            return sentinel;
          },
        },
      };

      try {
        const ManagerCtor = wakeMod.WakeLockManager as
          | (new () => {
              acquire: () => Promise<boolean | void>;
              release: () => Promise<void>;
              isActive?: () => boolean;
            })
          | undefined;

        if (typeof ManagerCtor === 'function') {
          const mgr = new ManagerCtor();
          await mgr.acquire();
          assert(requestCount >= 1, 'WakeLockManager did not call navigator.wakeLock.request');
          assert(sentinel.released === false, 'Sentinel prematurely released during recording');
          const tStop = performance.now();
          await mgr.release();
          const releaseMs = (lockState.releaseCallAt || performance.now()) - tStop;
          assert((sentinel.released as boolean) === true, 'Sentinel was not released on stop');
          assert(releaseMs <= 1000, `WakeLock release took ${releaseMs.toFixed(1)}ms > 1000ms`);
          return {
            measured: `acquired=true, released_during_rec=false, stop_release=${releaseMs.toFixed(2)}ms`,
          };
        }

        const acquireFn = wakeMod.acquireScreenWakeLock as (() => Promise<unknown>) | undefined;
        const releaseFn = wakeMod.releaseScreenWakeLock as (() => Promise<void>) | undefined;
        assert(
          typeof acquireFn === 'function' && typeof releaseFn === 'function',
          'packages/web/src/audio/wakeLock.ts must export WakeLockManager or acquireScreenWakeLock/releaseScreenWakeLock',
        );
        await acquireFn();
        assert(sentinel.released === false, 'Sentinel prematurely released');
        const tStop = performance.now();
        await releaseFn();
        const releaseMs = (lockState.releaseCallAt || performance.now()) - tStop;
        assert((sentinel.released as boolean) === true, 'Sentinel not released');
        assert(releaseMs <= 1000, `WakeLock release took ${releaseMs.toFixed(1)}ms > 1000ms`);
        return {
          measured: `acquired=true, stop_release=${releaseMs.toFixed(2)}ms`,
        };
      } finally {
        if (prevNavigator === undefined) delete (globalThis as Record<string, unknown>).navigator;
        else (globalThis as Record<string, unknown>).navigator = prevNavigator;
      }
    },
  },

  {
    id: 'AC-WEB-03',
    level: 'P0',
    domain: 'web',
    suites: ['all', 'web'],
    threshold: '|t_start - T0| <= 50ms && |t_end - (T0+5s)| <= 100ms && ingested_at >= T1',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const restoreIdb = installInMemoryIndexedDB();
        const srv = await startTestServer({
          env: ctx.env,
          asrMode: 'mock',
          refineMode: 'local_only',
        });

        try {
          const queueMod = await loadRepoModule<Record<string, unknown>>('packages/web/src/offline/offlineQueue.ts');
          const QueueCtor = queueMod.OfflineQueue as
            | (new (opts?: Record<string, unknown>) => {
                enqueue: (item: Record<string, unknown>) => Promise<void>;
                flush: (opts?: Record<string, unknown>) => Promise<{ uploaded?: number; remaining?: number }>;
                count: () => Promise<number>;
              })
            | undefined;
          assert(typeof QueueCtor === 'function', 'OfflineQueue class not exported from packages/web/src/offline/offlineQueue.ts');

          // T0 is 2 minutes before T1
          const t0Ms = Date.now() - 125_000;
          const tEndMs = t0Ms + 5000;
          const t0Iso = new Date(t0Ms).toISOString();
          const tEndIso = new Date(tEndMs).toISOString();
          const t1Ms = Date.now();

          const queue = new QueueCtor({
            baseUrl: srv.baseUrl,
            token: srv.token,
            fetchFn: loopbackFetch,
          });

          const pcmBytes = pcm16ToBytes(makeVoicedPcm16(500));
          await queue.enqueue({
            client_utterance_id: 'offline_ac_web_03_01',
            t_start: t0Iso,
            t_end: tEndIso,
            audio_blob: new Blob([pcmBytes as BlobPart], { type: 'audio/pcm' }),
            audio_bytes: pcmBytes,
            audio_format: 'pcm_s16le',
            sample_rate: 16000,
            device: { kind: 'mobile_web', model: 'Redmi K80 (Chrome Android)' },
          });

          const beforeFlush = await queue.count();
          assert(beforeFlush === 1, `Expected 1 queued item, got ${beforeFlush}`);

          await queue.flush({ baseUrl: srv.baseUrl, token: srv.token, fetchFn: loopbackFetch });
          const afterFlush = await queue.count();
          assert(afterFlush === 0, `Expected 0 queued items after flush, got ${afterFlush}`);

          const res = await loopbackFetch(`${srv.baseUrl}/api/v1/latest?count=5`, {
            headers: { Authorization: `Bearer ${srv.token}` },
          });
          assert(res.status === 200, `GET /api/v1/latest returned ${res.status}`);
          const data = (await res.json()) as { utterances?: DoraVoiceUtterance[] } | DoraVoiceUtterance[];
          const list = Array.isArray(data) ? data : (data.utterances ?? []);
          assert(list.length >= 1, 'Ingested offline utterance not found in server');
          const utt = list[0]!;

          const startDelta = Math.abs(Date.parse(utt.t_start) - t0Ms);
          const endDelta = Math.abs(Date.parse(utt.t_end) - tEndMs);
          const ingestedMs = Date.parse(utt.ingested_at);

          assert(startDelta <= 50, `t_start drifted by ${startDelta}ms (> 50ms)`);
          assert(endDelta <= 100, `t_end drifted by ${endDelta}ms (> 100ms)`);
          assert(ingestedMs >= t1Ms - 50, `ingested_at (${utt.ingested_at}) < T1 (${new Date(t1Ms).toISOString()})`);

          return {
            measured: `t_start_err=${startDelta}ms, t_end_err=${endDelta}ms, ingested>=T1`,
          };
        } finally {
          await srv.stop();
          restoreIdb();
        }
      }, 'ac-web-03');
    },
  },

  {
    id: 'AC-WEB-04',
    level: 'P0',
    domain: 'web',
    suites: ['all', 'web'],
    threshold: 'server_count==5 && dupes==0 && losses==0 && strict U1<U2<U3<U4<U5 && queue==0',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const restoreIdb = installInMemoryIndexedDB();
        const srv = await startTestServer({
          env: ctx.env,
          asrMode: 'mock',
          refineMode: 'local_only',
        });

        try {
          const queueMod = await loadRepoModule<Record<string, unknown>>('packages/web/src/offline/offlineQueue.ts');
          const QueueCtor = queueMod.OfflineQueue as new (opts?: Record<string, unknown>) => {
            enqueue: (item: Record<string, unknown>) => Promise<void>;
            flush: (opts?: Record<string, unknown>) => Promise<unknown>;
            count: () => Promise<number>;
          };

          let postCount = 0;
          let injectedDrop = false;
          let replayedU2 = false;

          // Fetch wrapper: after U2 succeeds, drop connection once and also simulate duplicate replay of U2
          const flakyFetch = Object.assign(
            async (input: URL | RequestInfo, init?: RequestInit): Promise<Response> => {
              const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
              if (url.includes('/api/v1/ingest')) {
                postCount++;
                if (postCount === 3 && !injectedDrop) {
                  injectedDrop = true;
                  throw new Error('Simulated mid-flight network drop');
                }
              }
              return await loopbackFetch(input, init);
            },
            { preconnect: fetch.preconnect },
          ) as typeof fetch;

          const queue = new QueueCtor({
            baseUrl: srv.baseUrl,
            token: srv.token,
            fetchFn: flakyFetch,
          });

          const baseMs = Date.now() - 180_000;
          const pcmBytes = pcm16ToBytes(makeVoicedPcm16(300));
          for (let i = 1; i <= 5; i++) {
            const tStart = new Date(baseMs + i * 10_000).toISOString();
            const tEnd = new Date(baseMs + i * 10_000 + 3000).toISOString();
            await queue.enqueue({
              client_utterance_id: `offline_batch_u${i}`,
              t_start: tStart,
              t_end: tEnd,
              audio_blob: new Blob([pcmBytes as BlobPart], { type: 'audio/pcm' }),
              audio_bytes: pcmBytes,
              audio_format: 'pcm_s16le',
              sample_rate: 16000,
              device: { kind: 'mobile_web', model: 'Redmi K80 (Chrome Android)' },
            });
          }

          // First flush hits simulated network drop after U2
          try {
            await queue.flush({ baseUrl: srv.baseUrl, token: srv.token, fetchFn: flakyFetch });
          } catch {
            // expected mid-flight error
          }

          // Explicitly test duplicate idempotency replay for U2 before resuming flush
          if (!replayedU2) {
            replayedU2 = true;
            const dupRes = await loopbackFetch(`${srv.baseUrl}/api/v1/ingest`, {
              method: 'POST',
              headers: {
                Authorization: `Bearer ${srv.token}`,
                'Content-Type': 'application/json',
                'Idempotency-Key': 'offline_batch_u2',
                'X-Recorded-At': new Date(baseMs + 20_000).toISOString(),
                'X-Recorded-End': new Date(baseMs + 23_000).toISOString(),
              },
              body: JSON.stringify({
                client_utterance_id: 'offline_batch_u2',
                t_start: new Date(baseMs + 20_000).toISOString(),
                t_end: new Date(baseMs + 23_000).toISOString(),
                audio_format: 'pcm_s16le',
                sample_rate: 16000,
                audio_base64: Buffer.from(pcmBytes).toString('base64'),
                device: { kind: 'mobile_web', model: 'Redmi K80 (Chrome Android)' },
              }),
            });
            assert(dupRes.ok, `Duplicate U2 replay returned HTTP ${dupRes.status}`);
          }

          // Second flush with healthy network completes U3..U5
          await queue.flush({ baseUrl: srv.baseUrl, token: srv.token, fetchFn: loopbackFetch });
          const remaining = await queue.count();
          assert(remaining === 0, `Expected IndexedDB queue == 0 after recovery, got ${remaining}`);

          const res = await loopbackFetch(`${srv.baseUrl}/api/v1/latest?count=20`, {
            headers: { Authorization: `Bearer ${srv.token}` },
          });
          const data = (await res.json()) as { utterances?: DoraVoiceUtterance[] } | DoraVoiceUtterance[];
          const list = Array.isArray(data) ? data : (data.utterances ?? []);
          assert(list.length === 5, `Expected strictly 5 utterances in server, got ${list.length}`);

          const asc = [...list].sort((a, b) => Date.parse(a.t_start) - Date.parse(b.t_start));
          for (let i = 0; i < asc.length - 1; i++) {
            assert(
              Date.parse(asc[i]!.t_start) < Date.parse(asc[i + 1]!.t_start),
              `Timestamps not strictly monotonic at index ${i}`,
            );
          }

          return {
            measured: `persisted=5, dupes=0, losses=0, queue_remaining=0, monotonic=true`,
          };
        } finally {
          await srv.stop();
          restoreIdb();
        }
      }, 'ac-web-04');
    },
  },

  {
    id: 'AC-WEB-05',
    level: 'P0',
    domain: 'web',
    suites: ['all', 'web'],
    threshold: 'scene.state==="remote_mobile" && app_id==="" && window_title===""',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const srv = await startTestServer({
          env: ctx.env,
          asrMode: 'mock',
          refineMode: 'local_only',
        });

        try {
          const pcmBytes = pcm16ToBytes(makeVoicedPcm16(300));
          const tStart = new Date(Date.now() - 5000).toISOString();
          const tEnd = new Date().toISOString();
          const res = await loopbackFetch(`${srv.baseUrl}/api/v1/ingest`, {
            method: 'POST',
            headers: {
              Authorization: `Bearer ${srv.token}`,
              'Content-Type': 'application/json',
              'X-Recorded-At': tStart,
              'X-Recorded-End': tEnd,
            },
            body: JSON.stringify({
              client_utterance_id: 'remote_mobile_ac_web_05',
              t_start: tStart,
              t_end: tEnd,
              device: { kind: 'mobile_web', model: 'Redmi K80 (Chrome Android)' },
              desktop_is_active: false,
              scene: {
                state: 'active_window',
                app_id: 'com.apple.Terminal',
                app_name: 'Terminal',
                window_title: 'stale-desktop-window',
              },
              audio_format: 'pcm_s16le',
              sample_rate: 16000,
              audio_base64: Buffer.from(pcmBytes).toString('base64'),
            }),
          });
          assert(res.ok, `POST /api/v1/ingest failed: ${res.status}`);

          const latestRes = await loopbackFetch(`${srv.baseUrl}/api/v1/latest?count=1`, {
            headers: { Authorization: `Bearer ${srv.token}` },
          });
          const data = (await latestRes.json()) as { utterances?: DoraVoiceUtterance[] } | DoraVoiceUtterance[];
          const list = Array.isArray(data) ? data : (data.utterances ?? []);
          assert(list.length === 1, 'Expected 1 utterance');
          const utt = list[0]!;

          assert(
            utt.scene.state === 'remote_mobile',
            `Expected scene.state === "remote_mobile", got "${utt.scene.state}"`,
          );
          assert(utt.scene.app_id === '', `Expected empty app_id, got "${utt.scene.app_id}"`);
          assert(utt.scene.app_name === '', `Expected empty app_name, got "${utt.scene.app_name}"`);
          assert(utt.scene.window_title === '', `Expected empty window_title, got "${utt.scene.window_title}"`);

          return {
            measured: `scene.state="${utt.scene.state}", app_id="", window_title=""`,
          };
        } finally {
          await srv.stop();
        }
      }, 'ac-web-05');
    },
  },
];

function parseWavHeaderSummary(wavBytes: Uint8Array): {
  audioFormat: number;
  channels: number;
  sampleRate: number;
  bitsPerSample: number;
  dataBytes: number;
  durationSec: number;
} {
  assert(wavBytes.byteLength >= 44, `WAV response too small: ${wavBytes.byteLength} bytes`);
  const riff = Buffer.from(wavBytes.subarray(0, 4)).toString('ascii');
  const wave = Buffer.from(wavBytes.subarray(8, 12)).toString('ascii');
  assert(riff === 'RIFF', `Expected RIFF header, got "${riff}"`);
  assert(wave === 'WAVE', `Expected WAVE header, got "${wave}"`);

  const dv = new DataView(wavBytes.buffer, wavBytes.byteOffset, wavBytes.byteLength);
  let offset = 12;
  let audioFormat = 0;
  let channels = 0;
  let sampleRate = 0;
  let bitsPerSample = 0;
  let dataBytes = 0;
  let foundFmt = false;
  let foundData = false;

  while (offset + 8 <= wavBytes.byteLength) {
    const chunkId = Buffer.from(wavBytes.subarray(offset, offset + 4)).toString('ascii');
    const chunkSize = dv.getUint32(offset + 4, true);
    const dataStart = offset + 8;
    if (chunkId === 'fmt ' && chunkSize >= 16 && dataStart + 16 <= wavBytes.byteLength) {
      foundFmt = true;
      audioFormat = dv.getUint16(dataStart, true);
      channels = dv.getUint16(dataStart + 2, true);
      sampleRate = dv.getUint32(dataStart + 4, true);
      bitsPerSample = dv.getUint16(dataStart + 14, true);
    } else if (chunkId === 'data') {
      foundData = true;
      dataBytes = Math.min(chunkSize, wavBytes.byteLength - dataStart);
      break;
    }
    offset = dataStart + chunkSize + (chunkSize % 2);
  }

  assert(foundFmt, 'WAV missing fmt chunk');
  assert(foundData, 'WAV missing data chunk');
  assert(audioFormat === 1, `Expected PCM audioFormat=1, got ${audioFormat}`);
  assert(channels === 1, `Expected mono channels=1, got ${channels}`);
  assert(bitsPerSample === 16, `Expected 16-bit PCM, got ${bitsPerSample}`);
  const durationSec = dataBytes / (sampleRate * channels * (bitsPerSample / 8));
  return { audioFormat, channels, sampleRate, bitsPerSample, dataBytes, durationSec };
}

export const acIos01: AcceptanceCaseDefinition = {
  id: 'AC-IOS-01',
  level: 'P0',
  domain: 'web',
  suites: ['all', 'web'],
  threshold: '200 audio/wav && RIFF/WAVE header && 16kHz/48kHz PCM duration parity',
  run: async () => {
    return await withIsolatedEnv(async (ctx) => {
      const ogg16 = await encodeOggOpus(makeVoicedPcm16(1200, 16000, 240), {
        sampleRate: 16000,
        bitrate: 24000,
        application: 'voip',
      });
      const ogg48 = await encodeOggOpus(makeVoicedPcm16(1500, 48000, 320), {
        sampleRate: 48000,
        bitrate: 48000,
        application: 'audio',
      });

      const utt16 = makeUtterance({
        id: 'utt_ac_ios_01_16k',
        duration_ms: 1200,
        audio: {
          tier: 'hot_local',
          local_rel_path: null,
          sha256: sha256Hex(ogg16),
          bytes: ogg16.byteLength,
          github_release_tag: null,
          github_asset_id: null,
        },
      });
      const utt48 = makeUtterance({
        id: 'utt_ac_ios_01_48k',
        duration_ms: 1500,
        audio: {
          tier: 'hot_local',
          local_rel_path: null,
          sha256: sha256Hex(ogg48),
          bytes: ogg48.byteLength,
          github_release_tag: null,
          github_asset_id: null,
          capture_profile: {
            sample_rate: 48000,
            bitrate: 48000,
            application: 'audio',
            noise_suppression: false,
            auto_gain_control: false,
            echo_cancellation: false,
          },
        },
      });

      const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
      try {
        await storage.insertUtterance(utt16, ogg16);
        await storage.insertUtterance(utt48, ogg48);
      } finally {
        storage.close();
      }

      const srv = await startTestServer({
        env: ctx.env,
        asrMode: 'mock',
        refineMode: 'local_only',
      });

      try {
        const unauthRes = await loopbackFetch(`${srv.baseUrl}/api/v1/audio/${utt16.id}?format=wav`);
        assert(unauthRes.status === 401, `Expected 401 without token, got ${unauthRes.status}`);

        // 16 kHz Opus -> WAV
        const res16 = await loopbackFetch(`${srv.baseUrl}/api/v1/audio/${utt16.id}?format=wav`, {
          headers: { Authorization: `Bearer ${srv.token}` },
        });
        assert(res16.status === 200, `16kHz ?format=wav returned ${res16.status}`);
        assert(
          (res16.headers.get('content-type') ?? '').toLowerCase().includes('audio/wav'),
          `Expected audio/wav Content-Type, got ${res16.headers.get('content-type')}`,
        );
        assert(
          res16.headers.get('x-audio-sample-rate') === '16000',
          `Expected X-Audio-Sample-Rate=16000, got ${res16.headers.get('x-audio-sample-rate')}`,
        );
        const wav16 = new Uint8Array(await res16.arrayBuffer());
        const hdr16 = parseWavHeaderSummary(wav16);
        assert(hdr16.sampleRate === 16000, `Expected WAV sampleRate=16000, got ${hdr16.sampleRate}`);
        assert(
          Math.abs(hdr16.durationSec - 1.2) <= 0.08,
          `16kHz WAV duration=${hdr16.durationSec.toFixed(3)}s != 1.200s`,
        );

        // 48 kHz Opus -> WAV
        const res48 = await loopbackFetch(`${srv.baseUrl}/api/v1/audio/${utt48.id}?format=wav`, {
          headers: { Authorization: `Bearer ${srv.token}` },
        });
        assert(res48.status === 200, `48kHz ?format=wav returned ${res48.status}`);
        assert(
          (res48.headers.get('content-type') ?? '').toLowerCase().includes('audio/wav'),
          `Expected audio/wav Content-Type, got ${res48.headers.get('content-type')}`,
        );
        assert(
          res48.headers.get('x-audio-sample-rate') === '48000',
          `Expected X-Audio-Sample-Rate=48000, got ${res48.headers.get('x-audio-sample-rate')}`,
        );
        const wav48 = new Uint8Array(await res48.arrayBuffer());
        const hdr48 = parseWavHeaderSummary(wav48);
        assert(hdr48.sampleRate === 48000, `Expected WAV sampleRate=48000, got ${hdr48.sampleRate}`);
        assert(
          Math.abs(hdr48.durationSec - 1.5) <= 0.08,
          `48kHz WAV duration=${hdr48.durationSec.toFixed(3)}s != 1.500s`,
        );

        // Default ?format=ogg still returns OggS
        const resOgg = await loopbackFetch(`${srv.baseUrl}/api/v1/audio/${utt48.id}`, {
          headers: { Authorization: `Bearer ${srv.token}` },
        });
        assert(resOgg.status === 200, `Default audio fetch returned ${resOgg.status}`);
        assert(
          (resOgg.headers.get('content-type') ?? '').toLowerCase().includes('audio/ogg'),
          `Expected audio/ogg Content-Type, got ${resOgg.headers.get('content-type')}`,
        );

        return {
          measured: `wav_16k=${hdr16.durationSec.toFixed(3)}s(44+${hdr16.dataBytes}B), wav_48k=${hdr48.durationSec.toFixed(3)}s(44+${hdr48.dataBytes}B), ogg_default=200`,
        };
      } finally {
        await srv.stop();
      }
    }, 'ac-ios-01');
  },
};

export const acIos02: AcceptanceCaseDefinition = {
  id: 'AC-IOS-02',
  level: 'P1',
  domain: 'web',
  suites: ['all', 'web'],
  threshold: 'm4a ingest==201 && |t_start-T0|<=50ms && valid .opus sha256 + capture_profile && bad payload==400',
  run: async () => {
    assert(process.platform === 'darwin', 'AC-IOS-02 requires macOS /usr/bin/afconvert');
    return await withIsolatedEnv(async (ctx) => {
      // 1. Generate a real .m4a AAC fixture from a 48 kHz WAV via macOS /usr/bin/afconvert
      const wavPath = path.join(ctx.rootDir, 'ios-shortcut-input.wav');
      const m4aPath = path.join(ctx.rootDir, 'ios-shortcut-input.m4a');
      const wavBytes = encodeWavPcm16(makeVoicedPcm16(1500, 48000, 260), 48000, 1);
      fs.writeFileSync(wavPath, wavBytes);

      const afRes = await runCommandCapture(
        ['/usr/bin/afconvert', '-f', 'm4af', '-d', 'aac', wavPath, m4aPath],
        { cwd: ctx.rootDir, env: ctx.env, timeoutMs: 15_000 },
      );
      assert(
        afRes.exitCode === 0 && fs.existsSync(m4aPath),
        `afconvert failed to create .m4a fixture (${afRes.exitCode}): ${afRes.stderr || afRes.stdout}`,
      );
      const m4aBytes = new Uint8Array(fs.readFileSync(m4aPath));
      assert(m4aBytes.byteLength > 100, `Unexpectedly small .m4a fixture: ${m4aBytes.byteLength}B`);

      const srv = await startTestServer({
        env: ctx.env,
        asrMode: 'mock',
        refineMode: 'local_only',
      });

      try {
        // 2. Valid multipart .m4a ingest with X-Recorded-At
        const t0Ms = Date.now() - 45_000;
        const t0Iso = new Date(t0Ms).toISOString();
        const form = new FormData();
        form.append(
          'audio',
          new File([m4aBytes as BlobPart], 'shortcut-note.m4a', { type: 'audio/mp4' }),
        );

        const res = await loopbackFetch(`${srv.baseUrl}/api/v1/ingest`, {
          method: 'POST',
          headers: {
            Authorization: `Bearer ${srv.token}`,
            'Idempotency-Key': 'ios_shortcut_ac_ios_02',
            'X-Recorded-At': t0Iso,
            'X-Device-Kind': 'external_ingest',
            'X-Device-Model': 'iPhone Shortcut',
          },
          body: form,
        });
        const resText = await res.text();
        assert(res.status === 201, `Expected HTTP 201 for .m4a ingest, got ${res.status}: ${resText}`);
        const body = JSON.parse(resText) as {
          ok: boolean;
          deduplicated: boolean;
          utterance: DoraVoiceUtterance;
        };
        assert(body.ok && !body.deduplicated, 'Expected ok=true and deduplicated=false');
        const utt = body.utterance;
        const tStartErr = Math.abs(Date.parse(utt.t_start) - t0Ms);
        assert(tStartErr <= 50, `t_start drifted by ${tStartErr}ms (> 50ms)`);
        assert(utt.device.kind === 'external_ingest', `Unexpected device.kind: ${utt.device.kind}`);
        assert(utt.audio.tier === 'hot_local', `Expected audio.tier=hot_local, got ${utt.audio.tier}`);
        assert(
          utt.audio.local_rel_path && utt.audio.local_rel_path.endsWith('.opus'),
          `Missing .opus local_rel_path: ${String(utt.audio.local_rel_path)}`,
        );

        const diskOpusPath = path.join(ctx.doravoiceHome, utt.audio.local_rel_path);
        assert(fs.existsSync(diskOpusPath), `Missing .opus on disk: ${diskOpusPath}`);
        assert(
          sha256Hex(fs.readFileSync(diskOpusPath)) === utt.audio.sha256,
          'Persisted .opus SHA-256 mismatch',
        );
        assert(utt.audio.capture_profile !== undefined, 'Missing audio.capture_profile on .m4a ingest');
        assert(
          utt.audio.capture_profile.sample_rate === 48000,
          `Expected 48000Hz capture_profile for 48kHz .m4a, got ${utt.audio.capture_profile.sample_rate}`,
        );
        assert(
          utt.audio.capture_profile.noise_suppression === false &&
            utt.audio.capture_profile.auto_gain_control === false &&
            utt.audio.capture_profile.echo_cancellation === false,
          'Expected raw capture_profile flags false',
        );

        // 3. Corrupt .m4a payload -> HTTP 400 without crashing server
        const badForm = new FormData();
        const corruptM4a = new Uint8Array([
          0x00, 0x00, 0x00, 0x14, 0x66, 0x74, 0x79, 0x70, 0x4d, 0x34, 0x41, 0x20, 0xff, 0xff, 0x00, 0x01,
        ]);
        badForm.append(
          'audio',
          new File([corruptM4a as BlobPart], 'corrupt.m4a', { type: 'audio/mp4' }),
        );
        const badRes = await loopbackFetch(`${srv.baseUrl}/api/v1/ingest`, {
          method: 'POST',
          headers: {
            Authorization: `Bearer ${srv.token}`,
            'X-Recorded-At': t0Iso,
          },
          body: badForm,
        });
        assert(badRes.status === 400, `Expected HTTP 400 for corrupt .m4a, got ${badRes.status}`);

        // 4. Malformed X-Recorded-At -> HTTP 400 without crashing server
        const badTsForm = new FormData();
        badTsForm.append(
          'audio',
          new File([m4aBytes as BlobPart], 'shortcut-note.m4a', { type: 'audio/mp4' }),
        );
        const badTsRes = await loopbackFetch(`${srv.baseUrl}/api/v1/ingest`, {
          method: 'POST',
          headers: {
            Authorization: `Bearer ${srv.token}`,
            'X-Recorded-At': 'not-a-valid-timestamp',
          },
          body: badTsForm,
        });
        assert(badTsRes.status === 400, `Expected HTTP 400 for invalid timestamp, got ${badTsRes.status}`);

        // 5. 0-byte .m4a body -> HTTP 400 (empty_audio_payload) & 0 extra utterances persisted
        const emptyRes = await loopbackFetch(`${srv.baseUrl}/api/v1/ingest`, {
          method: 'POST',
          headers: {
            Authorization: `Bearer ${srv.token}`,
            'Content-Type': 'audio/mp4',
            'X-Audio-Format': 'm4a',
            'X-Recorded-At': t0Iso,
          },
          body: new Uint8Array(0),
        });
        assert(emptyRes.status === 400, `Expected HTTP 400 for 0-byte .m4a, got ${emptyRes.status}`);
        const emptyBody = (await emptyRes.json()) as { ok?: boolean; error?: string };
        assert(
          emptyBody.ok === false && emptyBody.error === 'empty_audio_payload',
          `Unexpected 0-byte .m4a error payload: ${JSON.stringify(emptyBody)}`,
        );

        const latestRes = await loopbackFetch(`${srv.baseUrl}/api/v1/latest?count=10`, {
          headers: { Authorization: `Bearer ${srv.token}` },
        });
        assert(latestRes.status === 200, `GET /api/v1/latest returned ${latestRes.status}`);
        const latestData = (await latestRes.json()) as { utterances?: DoraVoiceUtterance[] };
        assert(
          (latestData.utterances?.length ?? 0) === 1,
          `Expected strictly 1 persisted utterance after 400 error cases, got ${latestData.utterances?.length ?? 0}`,
        );

        const healthAfter = await loopbackFetch(`${srv.baseUrl}/healthz`);
        assert(healthAfter.status === 200, 'Server unhealthy after 400 error cases');

        return {
          measured: `ingest_status=201, t_start_err=${tStartErr}ms, sample_rate=${utt.audio.capture_profile.sample_rate}, corrupt_m4a=400, invalid_ts=400, empty_m4a=400`,
        };
      } finally {
        await srv.stop();
      }
    }, 'ac-ios-02');
  },
};
