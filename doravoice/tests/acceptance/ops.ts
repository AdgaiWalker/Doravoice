import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { MemoryCredentialStore } from '@doravoice/core/privacy';
import { LocalStorageEngine, openSqliteAdapter } from '@doravoice/core/storage';
import type { AcceptanceCaseDefinition } from './types.ts';
import {
  assert,
  getEphemeralPort,
  loadRepoModule,
  loopbackFetch,
  REPO_ROOT,
  runCommandCapture,
  startMockOpenAIServer,
  withIsolatedEnv,
} from './helpers.ts';

function parsePsCpuTimeSeconds(raw: string): number {
  const trimmed = raw.trim();
  // Format can be MM:SS.cc or HH:MM:SS or DD-HH:MM:SS
  const parts = trimmed.split(':');
  if (parts.length === 2) {
    return Number(parts[0]) * 60 + Number(parts[1]);
  }
  if (parts.length === 3) {
    return Number(parts[0]) * 3600 + Number(parts[1]) * 60 + Number(parts[2]);
  }
  return Number(trimmed) || 0;
}

function scanDirectoryForStrings(dir: string, needles: string[]): string[] {
  const hits: string[] = [];
  if (!fs.existsSync(dir)) return hits;
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, ent.name);
    if (ent.name === 'node_modules' || ent.name === '.git' || ent.name === 'dist') continue;
    if (ent.isDirectory()) {
      hits.push(...scanDirectoryForStrings(p, needles));
    } else if (ent.isFile()) {
      const buf = fs.readFileSync(p);
      const txt = buf.toString('utf8');
      for (const n of needles) {
        if (txt.includes(n)) {
          hits.push(`${p} matched ${n}`);
        }
      }
    }
  }
  return hits;
}

export const opsCases: AcceptanceCaseDefinition[] = [
  {
    id: 'AC-OPS-01',
    level: 'P1',
    domain: 'ops',
    suites: ['all', 'core'],
    threshold: 'avg_idle_cpu < 0.2% && idle_llm_requests === 0',
    run: async () => {
      const hostHomeDir = os.homedir();
      return await withIsolatedEnv(async (ctx) => {
        const mockLlm = await startMockOpenAIServer(async () => ({
          body: { choices: [{ message: { role: 'assistant', content: 'noop' } }] },
        }));
        const port = await getEphemeralPort();
        const token = 'dv_ops_idle_token';

        const realModelDir = path.join(hostHomeDir, '.dsh/speech-to-text/sensevoice/models');
        const bootScript = `
          import { startServer } from './packages/server/src/index.ts';
          import { MockAsrProvider, SherpaAsrProvider } from './packages/core/src/asr/index.ts';
          import { RefineEngine } from './packages/core/src/refine/index.ts';
          import { MemoryCredentialStore } from './packages/core/src/privacy/index.ts';
          import fs from 'node:fs';
          const modelDir = ${JSON.stringify(realModelDir)};
          const asr = fs.existsSync(modelDir)
            ? new SherpaAsrProvider({ modelDir, mode: 'auto' })
            : new MockAsrProvider();
          const credStore = new MemoryCredentialStore();
          const handle = await startServer({
            host: '127.0.0.1',
            port: ${port},
            token: ${JSON.stringify(token)},
            homeDir: process.env.DORAVOICE_HOME,
            contextDir: process.env.PERSONAL_CONTEXT_DIR,
            asr,
            refine: new RefineEngine({
              baseUrl: ${JSON.stringify(mockLlm.baseUrl)},
              apiKey: 'sk-idle-probe',
              credentialStore: credStore,
            }),
            credentialStore: credStore,
          });
          const shutdown = async () => { await handle.close(); process.exit(0); };
          process.on('SIGTERM', () => void shutdown());
          process.on('SIGINT', () => void shutdown());
        `;

        const proc = Bun.spawn(
          ['node', '--input-type=module', '-e', bootScript],
          {
            cwd: REPO_ROOT,
            env: {
              ...ctx.env,
              PORT: String(port),
              DORAVOICE_PORT: String(port),
              HOST: '127.0.0.1',
              DORAVOICE_HOST: '127.0.0.1',
              DORAVOICE_GATEWAY_TOKEN: token,
              DORAVOICE_REFINE_MODE: 'cloud_with_local_fallback',
              DORAVOICE_LLM_BASE_URL: mockLlm.baseUrl,
              DORAVOICE_LLM_API_KEY: 'sk-idle-probe',
            },
            stdout: 'pipe',
            stderr: 'pipe',
          },
        );

        try {
          // Wait for server /healthz
          const baseUrl = `http://127.0.0.1:${port}`;
          const deadline = Date.now() + 10_000;
          let ready = false;
          while (Date.now() < deadline) {
            try {
              const r = await loopbackFetch(`${baseUrl}/healthz`);
              if (r.status === 200) {
                ready = true;
                break;
              }
            } catch {
              // retry
            }
            await Bun.sleep(50);
          }
          assert(ready, 'Server failed to respond to /healthz');

          // Settle after startup, then sample cumulative CPU time over a 10-second idle window
          await Bun.sleep(2000);
          const llmCountStart = mockLlm.getRequestCount();
          const tStart = performance.now();
          const cpuStartRes = await runCommandCapture(['ps', '-o', 'time=', '-p', String(proc.pid)]);
          const cpuStartSec = parsePsCpuTimeSeconds(cpuStartRes.stdout);

          await Bun.sleep(10_000);

          const cpuEndRes = await runCommandCapture(['ps', '-o', 'time=', '-p', String(proc.pid)]);
          const cpuEndSec = parsePsCpuTimeSeconds(cpuEndRes.stdout);
          const wallSec = (performance.now() - tStart) / 1000;
          const llmCountEnd = mockLlm.getRequestCount();

          const avgCpuPct = Math.max(0, ((cpuEndSec - cpuStartSec) / wallSec) * 100);
          const idleLlmRequests = llmCountEnd - llmCountStart;

          assert(idleLlmRequests === 0, `Server made ${idleLlmRequests} idle LLM requests`);
          assert(avgCpuPct < 0.2, `Idle server CPU ${avgCpuPct.toFixed(3)}% >= 0.2%`);

          return {
            measured: `idle_cpu=${avgCpuPct.toFixed(3)}%, idle_llm_requests=0, window=${wallSec.toFixed(1)}s`,
          };
        } finally {
          try {
            proc.kill('SIGTERM');
          } catch {
            // ignore
          }
          await Promise.race([proc.exited, Bun.sleep(1500)]);
          try {
            proc.kill('SIGKILL');
          } catch {
            // ignore
          }
          await mockLlm.stop();
        }
      }, 'ac-ops-01');
    },
  },

  {
    id: 'AC-OPS-02',
    level: 'P0',
    domain: 'ops',
    suites: ['all', 'core'],
    threshold: '5 concurrent procs x 40 writes = 200 rows in sqlite/events.jsonl/stats, 0 corrupted lines',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const workerCode = `
          import { LocalStorageEngine } from './packages/core/src/storage/index.ts';
          import { PersonalContextWriter } from './packages/core/src/privacy/index.ts';
          const workerId = process.env.WORKER_ID;
          const storage = new LocalStorageEngine({ homeDir: process.env.DORAVOICE_HOME });
          for (let i = 0; i < 40; i++) {
            const now = Date.now() + i * 10;
            const tStart = new Date(now).toISOString();
            const tEnd = new Date(now + 1000).toISOString();
            const id = \`utt_w\${workerId}_\${String(i).padStart(3, '0')}\`;
            const clean = \`并发压测工作进程\${workerId}第\${i}条记录。\`;
            const utt = {
              schema: 'doravoice-utterance/v1',
              id,
              t_start: tStart,
              t_end: tEnd,
              ingested_at: tEnd,
              duration_ms: 1000,
              device: { kind: 'desktop_mac', model: 'MacBook Pro' },
              output_action: 'silent_archive',
              scene: { state: 'active_window', app_id: 'com.apple.Terminal', app_name: 'Terminal', window_title: 'stress' },
              verbatim_raw: \`嗯，\${clean}\`,
              clean_text: clean,
              removed_fillers: ['嗯'],
              cues: { self_corrected: false, max_pause_ms: 0 },
              segments: [{ t0_ms: 0, t1_ms: 1000, t_abs_start: tStart, t_abs_end: tEnd, raw: \`嗯，\${clean}\`, clean }],
              counts: { verbatim_chars: clean.length + 2, clean_chars: clean.length },
              audio: { tier: 'hot_local', local_rel_path: null, sha256: '0'.repeat(64), bytes: 0, github_release_tag: null, github_asset_id: null },
              redacted_count: 0,
            };
            await storage.insertUtterance(utt);
            PersonalContextWriter.appendSpeechEvent(utt, { contextDir: process.env.PERSONAL_CONTEXT_DIR });
          }
          storage.close();
        `;

        const t0 = performance.now();
        const procs = Array.from({ length: 5 }, (_, idx) =>
          runCommandCapture(['bun', '-e', workerCode], {
            cwd: REPO_ROOT,
            env: { ...ctx.env, WORKER_ID: String(idx) },
            timeoutMs: 30_000,
          }),
        );
        const results = await Promise.all(procs);
        const elapsedMs = performance.now() - t0;

        for (let i = 0; i < results.length; i++) {
          assert(
            results[i]!.exitCode === 0,
            `Concurrent worker ${i} failed (${results[i]!.exitCode}): ${results[i]!.stderr || results[i]!.stdout}`,
          );
        }

        const eventsPath = path.join(ctx.personalContextDir, 'events.jsonl');
        assert(fs.existsSync(eventsPath), 'events.jsonl missing after concurrent writes');
        const rawLines = fs.readFileSync(eventsPath, 'utf8').split('\n').filter(Boolean);
        let corrupted = 0;
        for (const l of rawLines) {
          try {
            JSON.parse(l);
          } catch {
            corrupted++;
          }
        }
        assert(corrupted === 0, `Detected ${corrupted} corrupted lines in events.jsonl`);
        assert(rawLines.length === 200, `Expected 200 lines in events.jsonl, got ${rawLines.length}`);

        const db = openSqliteAdapter(path.join(ctx.doravoiceHome, 'index.sqlite'));
        const dbCount = db.prepare('SELECT COUNT(*) AS c FROM utterances').get<{ c: number }>()?.c ?? 0;
        db.close();
        assert(dbCount === 200, `Expected 200 rows in index.sqlite, got ${dbCount}`);

        const stats = JSON.parse(
          fs.readFileSync(path.join(ctx.doravoiceHome, 'stats.json'), 'utf8'),
        ) as { lifetime: { utterances: number } };
        assert(
          stats.lifetime.utterances === 200,
          `Expected stats.lifetime.utterances=200, got ${stats.lifetime.utterances}`,
        );

        return {
          measured: `elapsed=${elapsedMs.toFixed(0)}ms, events=200, sqlite=200, stats=200, corrupted=0`,
        };
      }, 'ac-ops-02');
    },
  },

  {
    id: 'AC-OPS-03',
    level: 'P0',
    domain: 'ops',
    suites: ['all', 'core'],
    threshold: 'plaintext secret grep hits === 0 across ~/.doravoice and workspace',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const llmProbe = 'sk-test-plaintext-probe-991';
        const patProbe = 'github_pat_probe_882';

        const credStore = new MemoryCredentialStore();
        await credStore.setSecret('llm_api_key', llmProbe);
        await credStore.setSecret('github_pat', patProbe);

        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        storage.recordLexiconTerms('密钥隔离验证。');
        storage.close();

        // Run CLI sync & stats with secret passed strictly via runtime env vars
        const cliEnv = {
          ...ctx.env,
          DORAVOICE_LLM_API_KEY: llmProbe,
          DORAVOICE_GITHUB_TOKEN: patProbe,
        };
        const syncRes = await runCommandCapture(
          ['bun', 'run', path.join(REPO_ROOT, 'packages/cli/src/index.ts'), 'sync', '--now', '--json'],
          { cwd: REPO_ROOT, env: cliEnv, timeoutMs: 10_000 },
        );
        assert(syncRes.exitCode === 0, `doravoice sync failed: ${syncRes.stderr}`);

        const hits = [
          ...scanDirectoryForStrings(ctx.doravoiceHome, [llmProbe, patProbe]),
          ...scanDirectoryForStrings(ctx.personalContextDir, [llmProbe, patProbe]),
          ...scanDirectoryForStrings(path.join(REPO_ROOT, 'packages'), [llmProbe, patProbe]),
        ];
        assert(hits.length === 0, `Plaintext secret found on disk: ${hits.join('; ')}`);

        return {
          measured: `plaintext_hits=0 across doravoice_home, personal_context, and packages/`,
        };
      }, 'ac-ops-03');
    },
  },
];

export const acSvc01: AcceptanceCaseDefinition = {
  id: 'AC-SVC-01',
  level: 'P1',
  domain: 'ops',
  suites: ['all', 'core'],
  threshold: 'config 0600 + secret_reject(exit=2) && server loads config.json && launchd plist isolated in $HOME',
  run: async () => {
    const hostHomeDir = os.homedir();
    const realPlistPath = path.join(hostHomeDir, 'Library', 'LaunchAgents', 'com.doravoice.server.plist');
    const realPlistSnapshot = fs.existsSync(realPlistPath) ? fs.readFileSync(realPlistPath, 'utf8') : null;

    return await withIsolatedEnv(async (ctx) => {
      const cliEntry = path.join(REPO_ROOT, 'packages/cli/src/index.ts');
      const expectedConfigPath = path.join(ctx.doravoiceHome, 'config.json');

      // 1. doravoice config path/set/get/show + mode 0600 + secret key rejection
      const pathRes = await runCommandCapture(['bun', 'run', cliEntry, 'config', 'path', '--json'], {
        cwd: REPO_ROOT,
        env: ctx.env,
        timeoutMs: 10_000,
      });
      assert(pathRes.exitCode === 0, `config path failed: ${pathRes.stderr}`);
      const pathJson = JSON.parse(pathRes.stdout) as { path: string };
      assert(pathJson.path === expectedConfigPath, `Expected config path ${expectedConfigPath}, got ${pathJson.path}`);

      for (const [k, v] of [
        ['asr.mode', 'mock'],
        ['audio.opus_bitrate', '32000'],
        ['github.retention_days', '14'],
        ['llm.model', 'gpt-4o-mini'],
      ]) {
        const setRes = await runCommandCapture(['bun', 'run', cliEntry, 'config', 'set', k!, v!, '--json'], {
          cwd: REPO_ROOT,
          env: ctx.env,
          timeoutMs: 10_000,
        });
        assert(setRes.exitCode === 0, `config set ${k}=${v} failed: ${setRes.stderr}`);
      }

      assert(fs.existsSync(expectedConfigPath), 'config.json was not written');
      const cfgMode = fs.statSync(expectedConfigPath).mode & 0o777;
      assert(cfgMode === 0o600, `Expected config.json mode 0600, got 0${cfgMode.toString(8)}`);

      const getRes = await runCommandCapture(
        ['bun', 'run', cliEntry, 'config', 'get', 'audio.opus_bitrate', '--json'],
        { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 10_000 },
      );
      assert(getRes.exitCode === 0, `config get failed: ${getRes.stderr}`);
      assert((JSON.parse(getRes.stdout) as { value: number }).value === 32000, 'config get mismatch');

      const showRes = await runCommandCapture(['bun', 'run', cliEntry, 'config', 'show', '--json'], {
        cwd: REPO_ROOT,
        env: ctx.env,
        timeoutMs: 10_000,
      });
      assert(showRes.exitCode === 0, `config show failed: ${showRes.stderr}`);
      const showJson = JSON.parse(showRes.stdout) as {
        config: { asr: { mode: string }; audio: { opus_bitrate: number }; github: { retention_days: number }; llm: { model?: string } };
      };
      assert(showJson.config.asr.mode === 'mock', 'config show asr.mode mismatch');
      assert(showJson.config.github.retention_days === 14, 'config show retention_days mismatch');
      assert(showJson.config.llm.model === 'gpt-4o-mini', 'config show llm.model mismatch');

      for (const [badKey, badVal] of [
        ['llm.api_key', 'sk-secret-probe-123'],
        ['github.token', 'ghp_secret_probe_456'],
      ]) {
        const rejRes = await runCommandCapture(['bun', 'run', cliEntry, 'config', 'set', badKey!, badVal!], {
          cwd: REPO_ROOT,
          env: ctx.env,
          timeoutMs: 10_000,
        });
        assert(rejRes.exitCode === 2, `Expected exitCode=2 for secret key ${badKey}, got ${rejRes.exitCode}`);
      }
      const cfgText = fs.readFileSync(expectedConfigPath, 'utf8');
      assert(!cfgText.includes('sk-secret-probe-123') && !cfgText.includes('ghp_secret_probe_456'), 'Secret leaked into config.json');

      // 2. Server startup reads config.json without explicit overrides
      const serverMod = await loadRepoModule<{
        createDoraVoiceServer: (opts?: Record<string, unknown>) => Promise<{
          asr: { name: string };
          start: () => Promise<{ url: string }>;
          close: () => Promise<void>;
        }>;
      }>('packages/server/src/app.ts');

      const envKeysToClear = [
        'DORAVOICE_ASR_MODE',
        'DORAVOICE_OPUS_BITRATE',
        'DORAVOICE_LLM_MODEL',
        'DORAVOICE_LLM_BASE_URL',
        'DORAVOICE_GITHUB_OWNER',
        'DORAVOICE_GITHUB_REPO',
      ];
      const savedEnv: Record<string, string | undefined> = {};
      for (const k of envKeysToClear) {
        savedEnv[k] = process.env[k];
        delete process.env[k];
      }

      const srvPort = await getEphemeralPort();
      const srv = await serverMod.createDoraVoiceServer({
        host: '127.0.0.1',
        port: srvPort,
        homeDir: ctx.doravoiceHome,
        contextDir: ctx.personalContextDir,
        token: 'dv_svc_cfg_tok',
        credentialStore: new MemoryCredentialStore(),
      });
      try {
        assert(srv.asr.name === 'mock-asr', `Expected server to load asr.mode=mock from config.json, got ${srv.asr.name}`);
        const started = await srv.start();
        const hz = await loopbackFetch(`${started.url}/healthz`);
        assert(hz.status === 200, `Server /healthz failed: ${hz.status}`);
      } finally {
        await srv.close();
        for (const [k, v] of Object.entries(savedEnv)) {
          if (v === undefined) delete process.env[k];
          else process.env[k] = v;
        }
      }

      // 3. doravoice service install (--dry-run + --skip-launchctl), status, uninstall under isolated HOME
      const isolatedPlistPath = path.join(ctx.homeDir, 'Library', 'LaunchAgents', 'com.doravoice.server.plist');

      const dryRes = await runCommandCapture(
        ['bun', 'run', cliEntry, 'service', 'install', '--dry-run', '--port', '47991', '--json'],
        { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 10_000 },
      );
      assert(dryRes.exitCode === 0, `service install --dry-run failed: ${dryRes.stderr}`);
      const dryJson = JSON.parse(dryRes.stdout) as { dry_run: boolean; plist_path: string; plist_xml: string };
      assert(dryJson.dry_run === true, 'Expected dry_run=true');
      assert(dryJson.plist_path === isolatedPlistPath, `Expected isolated plist path, got ${dryJson.plist_path}`);
      assert(!fs.existsSync(isolatedPlistPath), 'dry-run must not write plist file');
      assert(dryJson.plist_xml.includes('<string>com.doravoice.server</string>'), 'dry-run plist missing label');

      const instRes = await runCommandCapture(
        ['bun', 'run', cliEntry, 'service', 'install', '--skip-launchctl', '--port', '47991', '--json'],
        { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 10_000 },
      );
      assert(instRes.exitCode === 0, `service install --skip-launchctl failed: ${instRes.stderr}`);
      assert(fs.existsSync(isolatedPlistPath), 'Isolated LaunchAgent plist was not created');
      const plistXml = fs.readFileSync(isolatedPlistPath, 'utf8');
      assert(plistXml.includes('<?xml version="1.0"') && plistXml.includes('<plist version="1.0">'), 'Invalid plist XML');
      assert(plistXml.includes('<string>com.doravoice.server</string>'), 'Plist missing Label');
      assert(plistXml.includes('<string>47991</string>'), 'Plist missing DORAVOICE_PORT');
      for (const secretNeedle of ['DORAVOICE_GATEWAY_TOKEN', 'DORAVOICE_LLM_API_KEY', 'DORAVOICE_GITHUB_TOKEN', 'sk-', 'ghp_']) {
        assert(!plistXml.includes(secretNeedle), `Plist leaked secret marker: ${secretNeedle}`);
      }

      const statusRes = await runCommandCapture(
        ['bun', 'run', cliEntry, 'service', 'status', '--skip-launchctl', '--json'],
        { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 10_000 },
      );
      assert(statusRes.exitCode === 0, `service status failed: ${statusRes.stderr}`);
      const statusJson = JSON.parse(statusRes.stdout) as { plist_exists: boolean; port: number };
      assert(statusJson.plist_exists === true && statusJson.port === 47991, 'service status mismatch');

      const uninstRes = await runCommandCapture(
        ['bun', 'run', cliEntry, 'service', 'uninstall', '--skip-launchctl', '--json'],
        { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 10_000 },
      );
      assert(uninstRes.exitCode === 0, `service uninstall failed: ${uninstRes.stderr}`);
      const uninstJson = JSON.parse(uninstRes.stdout) as { removed: boolean };
      assert(uninstJson.removed === true && !fs.existsSync(isolatedPlistPath), 'service uninstall did not remove plist');

      // Verify zero writes to host ~/Library/LaunchAgents/
      const realPlistAfter = fs.existsSync(realPlistPath) ? fs.readFileSync(realPlistPath, 'utf8') : null;
      assert(realPlistAfter === realPlistSnapshot, 'Isolated service test mutated real ~/Library/LaunchAgents!');

      return {
        measured: `config_mode=0600, secret_rejected=2/2, server_config_asr=mock, plist_isolated=true`,
      };
    }, 'ac-svc-01');
  },
};
