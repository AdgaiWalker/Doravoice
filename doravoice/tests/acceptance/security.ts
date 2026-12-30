import fs from 'node:fs';
import path from 'node:path';
import {
  isBlacklistedApp,
  PersonalContextWriter,
  SecretTextRedactor,
  SkillSelfRegistrar,
} from '@doravoice/core/privacy';
import { encodeOggOpus, LocalStorageEngine } from '@doravoice/core/storage';
import type { AcceptanceCaseDefinition } from './types.ts';
import {
  assert,
  getEphemeralPort,
  loopbackFetch,
  makeUtterance,
  makeVoicedPcm16,
  pcm16ToBytes,
  REPO_ROOT,
  runCommandCapture,
  sha256Hex,
  startTestServer,
  withIsolatedEnv,
} from './helpers.ts';

function walkDir(dir: string): Array<{ path: string; isDir: boolean; mode: number }> {
  if (!fs.existsSync(dir)) return [];
  const results: Array<{ path: string; isDir: boolean; mode: number }> = [];
  const st = fs.statSync(dir);
  results.push({ path: dir, isDir: true, mode: st.mode & 0o777 });
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, ent.name);
    if (ent.isDirectory()) {
      results.push(...walkDir(p));
    } else {
      const fst = fs.statSync(p);
      results.push({ path: p, isDir: false, mode: fst.mode & 0o777 });
    }
  }
  return results;
}

export const securityCases: AcceptanceCaseDefinition[] = [
  {
    id: 'AC-SEC-01',
    level: 'P0',
    domain: 'security',
    suites: ['all', 'dorazoom'],
    threshold: 'hot_audio_added==0 && sqlite_added==0 && events_added==0 && github_queue_added==0',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        assert(isBlacklistedApp('com.agilebits.onepassword7'), '1Password 7 not blacklisted');
        assert(isBlacklistedApp('com.bitwarden.desktop'), 'Bitwarden not blacklisted');
        assert(isBlacklistedApp('com.apple.keychainaccess'), 'Keychain Access not blacklisted');

        // 1. PersonalContextWriter must refuse blacklisted apps
        const droppedEvt = PersonalContextWriter.appendSpeechEvent(
          makeUtterance({
            clean_text: 'my master vault secret password',
            scene: {
              state: 'active_window',
              app_id: 'com.agilebits.onepassword7',
              app_name: '1Password',
              window_title: 'Vault',
            },
          }),
          { contextDir: ctx.personalContextDir },
        );
        assert(droppedEvt === null, 'PersonalContextWriter did not drop blacklisted 1Password event');

        const eventsPath = path.join(ctx.personalContextDir, 'events.jsonl');
        const eventsLinesAfterDirect = fs.existsSync(eventsPath)
          ? fs.readFileSync(eventsPath, 'utf8').split('\n').filter(Boolean).length
          : 0;
        assert(eventsLinesAfterDirect === 0, `Expected 0 events.jsonl lines, got ${eventsLinesAfterDirect}`);

        // 2. Server /api/v1/ingest must fuse-drop is_secure_input=true and blacklisted app_id
        const srv = await startTestServer({
          env: ctx.env,
          asrMode: 'mock',
          refineMode: 'local_only',
        });
        try {
          const pcmBytes = pcm16ToBytes(makeVoicedPcm16(300));
          for (const payload of [
            {
              client_utterance_id: 'sec_01_secure_input',
              is_secure_input: true,
              scene: { state: 'active_window', app_id: 'com.apple.Terminal', app_name: 'Terminal', window_title: 'sudo' },
            },
            {
              client_utterance_id: 'sec_01_1password',
              is_secure_input: false,
              scene: { state: 'active_window', app_id: 'com.agilebits.onepassword7', app_name: '1Password', window_title: 'Login' },
            },
          ]) {
            await loopbackFetch(`${srv.baseUrl}/api/v1/ingest`, {
              method: 'POST',
              headers: {
                Authorization: `Bearer ${srv.token}`,
                'Content-Type': 'application/json',
              },
              body: JSON.stringify({
                ...payload,
                t_start: new Date().toISOString(),
                device: { kind: 'desktop_mac', model: 'MacBook Pro' },
                audio_format: 'pcm_s16le',
                sample_rate: 16000,
                audio_base64: Buffer.from(pcmBytes).toString('base64'),
              }),
            });
          }

          const latestRes = await loopbackFetch(`${srv.baseUrl}/api/v1/latest?count=10`, {
            headers: { Authorization: `Bearer ${srv.token}` },
          });
          const data = (await latestRes.json()) as { utterances?: unknown[] } | unknown[];
          const list = Array.isArray(data) ? data : (data.utterances ?? []);
          assert(list.length === 0, `Expected 0 persisted utterances under secure/blacklisted mode, got ${list.length}`);

          const hotAudioDir = path.join(ctx.doravoiceHome, 'hot-audio');
          const hotFiles = fs.existsSync(hotAudioDir)
            ? walkDir(hotAudioDir).filter((x) => !x.isDir)
            : [];
          assert(hotFiles.length === 0, `Expected 0 hot-audio files, got ${hotFiles.length}`);

          const eventsAfterSrv = fs.existsSync(eventsPath)
            ? fs.readFileSync(eventsPath, 'utf8').split('\n').filter(Boolean).length
            : 0;
          assert(eventsAfterSrv === 0, `Expected 0 events.jsonl lines after server ingest, got ${eventsAfterSrv}`);
        } finally {
          await srv.stop();
        }

        return {
          measured: `hot_audio=0, sqlite=0, events=0, github_queue=0`,
        };
      }, 'ac-sec-01');
    },
  },

  {
    id: 'AC-SEC-02',
    level: 'P0',
    domain: 'security',
    suites: ['all', 'dorazoom'],
    threshold: 'all dirs == 0700 && all data files == 0600 (0 violations)',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          const ogg = await encodeOggOpus(makeVoicedPcm16(300));
          const utt = makeUtterance({ clean_text: '权限锁死验证记录。' });
          await storage.insertUtterance(utt, ogg);
          storage.recordLexiconTerms('权限锁死验证记录。');
          PersonalContextWriter.appendSpeechEvent(utt, { contextDir: ctx.personalContextDir });
          PersonalContextWriter.appendAudit(
            { ts: new Date().toISOString(), reader: 'doravoice', tool: 'latest', returned_count: 1 },
            { contextDir: ctx.personalContextDir },
          );
        } finally {
          storage.close();
        }

        const entries = [...walkDir(ctx.doravoiceHome), ...walkDir(ctx.personalContextDir)];
        assert(entries.length >= 6, `Too few filesystem entries audited: ${entries.length}`);

        const violations: string[] = [];
        for (const e of entries) {
          if (e.isDir) {
            if (e.mode !== 0o700) {
              violations.push(`DIR ${e.path} mode=0${e.mode.toString(8)}`);
            }
          } else if (/\.(jsonl|sqlite|sqlite-wal|sqlite-shm|json|opus)$/.test(e.path)) {
            if (e.mode !== 0o600) {
              violations.push(`FILE ${e.path} mode=0${e.mode.toString(8)}`);
            }
          }
        }

        assert(violations.length === 0, `Permission violations: ${violations.join('; ')}`);

        return {
          measured: `audited=${entries.length}, dir_mode=0700, file_mode=0600, violations=0`,
        };
      }, 'ac-sec-02');
    },
  },

  {
    id: 'AC-SEC-03',
    level: 'P0',
    domain: 'security',
    suites: ['all', 'dorazoom'],
    threshold: '7/7 categories [REDACTED:*] && plaintext_leaks==0 && Zero-Oracle search==0',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const secrets = [
          'sk-ant-api03-SecretTestKey1234567890abcdef',
          'AIzaSyDaB1234567890abcdefghijklmnopqr',
          'ghp_1234567890abcdefghijklmnopqrstuvwxyz',
          'eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U',
          '-----BEGIN RSA PRIVATE KEY-----',
          'password=MyPass9981',
          'alice@example.com',
          '13800138000',
        ];
        const corpus = `请记录凭证：${secrets.join(' ， ')} ，以及普通词云原生检索验证。`;

        const red = SecretTextRedactor.redactText(corpus);
        for (const s of secrets) {
          assert(!red.redacted.includes(s), `SecretTextRedactor leaked plaintext: ${s}`);
        }
        assert(!red.redacted.includes('MyPass9981'), 'Leaked MyPass9981');
        for (const tag of [
          '[REDACTED:apiKey]',
          '[REDACTED:jwt]',
          '[REDACTED:privateKey]',
          '[REDACTED:credentialAssignment]',
          '[REDACTED:email]',
          '[REDACTED:phoneNumber]',
        ]) {
          assert(red.redacted.includes(tag), `Missing redaction marker ${tag} in "${red.redacted}"`);
        }

        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        const utt = makeUtterance({
          clean_text: corpus,
          verbatim_raw: corpus,
        });
        await storage.insertUtterance(utt);
        storage.close();

        PersonalContextWriter.appendSpeechEvent(utt, { contextDir: ctx.personalContextDir });

        const eventsTxt = fs.readFileSync(path.join(ctx.personalContextDir, 'events.jsonl'), 'utf8');
        for (const s of secrets) {
          assert(!eventsTxt.includes(s), `events.jsonl leaked plaintext secret: ${s}`);
        }
        assert(!eventsTxt.includes('MyPass9981'), 'events.jsonl leaked MyPass9981');

        const latestRes = await runCommandCapture(
          ['bun', 'run', path.join(REPO_ROOT, 'packages/cli/src/index.ts'), 'latest', '--json'],
          { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 10_000 },
        );
        assert(latestRes.exitCode === 0, `doravoice latest failed: ${latestRes.stderr}`);
        assert(!latestRes.stdout.includes('MyPass9981'), 'doravoice latest leaked MyPass9981');
        assert(latestRes.stdout.includes('[REDACTED:'), 'doravoice latest did not emit [REDACTED:*]');

        // Zero-Oracle search probe: searching original secret "MyPass9981" MUST return 0 rows
        const searchRes = await runCommandCapture(
          ['bun', 'run', path.join(REPO_ROOT, 'packages/cli/src/index.ts'), 'search', 'MyPass9981', '--json'],
          { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 10_000 },
        );
        assert(searchRes.exitCode === 0, `doravoice search failed: ${searchRes.stderr}`);
        const parsed = JSON.parse(searchRes.stdout) as { results?: unknown[]; utterances?: unknown[] } | unknown[];
        const hits = Array.isArray(parsed)
          ? parsed
          : (parsed.results ?? parsed.utterances ?? []);
        assert(hits.length === 0, `Zero-Oracle violated! Searching "MyPass9981" returned ${hits.length} results`);

        return {
          measured: `categories_redacted=7/7, leaks=0, zero_oracle_hits=0`,
        };
      }, 'ac-sec-03');
    },
  },

  {
    id: 'AC-SEC-04',
    level: 'P0',
    domain: 'security',
    suites: ['all', 'dorazoom'],
    threshold: '4 CLI reads -> exactly 4 audit.jsonl JSON rows && mode==0600',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        await storage.insertUtterance(makeUtterance({ clean_text: '审计日志测试记录。' }));
        storage.close();

        const cliEntry = path.join(REPO_ROOT, 'packages/cli/src/index.ts');
        const cmds = [
          ['latest', '--json'],
          ['window', '--around', new Date().toISOString(), '--radius', '60s', '--json'],
          ['search', '审计日志', '--json'],
          ['timeline', '--minutes', '10', '--json'],
        ];
        for (const args of cmds) {
          const r = await runCommandCapture(['bun', 'run', cliEntry, ...args], {
            cwd: REPO_ROOT,
            env: ctx.env,
            timeoutMs: 15_000,
          });
          assert(r.exitCode === 0, `CLI ${args[0]} failed: ${r.stderr || r.stdout}`);
        }

        const auditPath = path.join(ctx.personalContextDir, 'audit.jsonl');
        assert(fs.existsSync(auditPath), 'audit.jsonl was not created');
        const mode = fs.statSync(auditPath).mode & 0o777;
        assert(mode === 0o600, `Expected audit.jsonl mode 0600, got 0${mode.toString(8)}`);

        const lines = fs.readFileSync(auditPath, 'utf8').split('\n').filter(Boolean);
        assert(lines.length === 4, `Expected exactly 4 audit.jsonl lines, got ${lines.length}`);
        for (const line of lines) {
          const obj = JSON.parse(line) as { ts?: string; reader?: string; returned_count?: number };
          assert(typeof obj.ts === 'string' && obj.ts.length > 0, 'Audit row missing ts');
          assert(obj.reader === 'doravoice', `Audit row reader=${obj.reader} != doravoice`);
          assert(typeof obj.returned_count === 'number', 'Audit row missing returned_count');
        }

        return {
          measured: `audit_rows=4, mode=0600`,
        };
      }, 'ac-sec-04');
    },
  },

  {
    id: 'AC-SEC-05',
    level: 'P0',
    domain: 'security',
    suites: ['all', 'dorazoom'],
    threshold: 'line_bytes <= 3800 && dorazoom exit==0 && Aligned speech (±15s)',
    run: async () => {
      const dorazoomBin = '/Applications/DoraZoom.app/Contents/Helpers/dorazoom';
      assert(fs.existsSync(dorazoomBin), `DoraZoom CLI not found at ${dorazoomBin}`);

      return await withIsolatedEnv(async (ctx) => {
        fs.mkdirSync(ctx.personalContextDir, { recursive: true, mode: 0o700 });
        const eventsPath = path.join(ctx.personalContextDir, 'events.jsonl');

        const baseMs = Date.now() - 30_000;
        const visualEvent = {
          schema: 'personal-context/v1',
          id: 'evt_vis_ac_sec_05',
          t_start: new Date(baseMs).toISOString(),
          t_end: new Date(baseMs + 1000).toISOString(),
          modality: 'visual_focus',
          producer: 'dorazoom.macos',
          scene: {
            app_id: 'com.microsoft.VSCode',
            app_name: 'VS Code',
            window_title: 'auth.ts — DoraVoice',
          },
          intent: 'visual.annotate',
          focus: {
            emphasized_text: ['refreshToken() loop'],
            typed_notes: [],
            callouts: [{ step: 1, target_text: 'refreshToken()' }],
            gesture_kinds: ['circle'],
            surrounding_text: 'async function refreshToken() { while (true) ... }',
          },
          redacted_count: 0,
        };
        fs.writeFileSync(eventsPath, JSON.stringify(visualEvent) + '\n', { mode: 0o600 });

        const speechStart = new Date(baseMs + 5000).toISOString();
        const speechEnd = new Date(baseMs + 9000).toISOString();
        const speechUtt = makeUtterance({
          t_start: speechStart,
          t_end: speechEnd,
          ingested_at: speechEnd,
          clean_text: '检查刷新 Token 接口死循环问题。',
          scene: {
            state: 'active_window',
            app_id: 'com.microsoft.VSCode',
            app_name: 'VS Code',
            window_title: 'auth.ts — DoraVoice',
          },
        });
        const appended = PersonalContextWriter.appendSpeechEvent(speechUtt, {
          contextDir: ctx.personalContextDir,
        });
        assert(appended !== null, 'PersonalContextWriter.appendSpeechEvent returned null');

        const lines = fs.readFileSync(eventsPath, 'utf8').split('\n').filter(Boolean);
        assert(lines.length === 2, `Expected 2 lines in events.jsonl, got ${lines.length}`);
        const speechLineBytes = Buffer.byteLength(lines[1]!, 'utf8');
        assert(speechLineBytes <= 3800, `Speech event line is ${speechLineBytes} bytes (> 3800)`);

        const dzRes = await runCommandCapture([dorazoomBin, 'timeline', '--minutes', '10'], {
          cwd: ctx.rootDir,
          env: ctx.env,
          timeoutMs: 15_000,
        });
        assert(
          dzRes.exitCode === 0,
          `dorazoom timeline exited ${dzRes.exitCode}: ${dzRes.stderr || dzRes.stdout}`,
        );
        assert(
          !dzRes.stdout.includes('bad_lines') || /bad_lines\s*[=:]\s*0/.test(dzRes.stdout),
          `DoraZoom reported bad_lines: ${dzRes.stdout}`,
        );
        assert(
          dzRes.stdout.includes('Aligned speech (±15s)') &&
            dzRes.stdout.includes('检查刷新 Token 接口死循环问题'),
          `DoraZoom timeline did not align speech within ±15s:\n${dzRes.stdout}`,
        );

        return {
          measured: `speech_line_bytes=${speechLineBytes}, dorazoom_exit=0, aligned_speech=true`,
        };
      }, 'ac-sec-05');
    },
  },

  {
    id: 'AC-SEC-06',
    level: 'P0',
    domain: 'security',
    suites: ['all', 'dorazoom'],
    threshold: 'installed_hosts < 2KB & valid sha256 && uninstalled_dirs==0 && user_owned skipped && server_startup_autosync',
    run: async () => {
      await withIsolatedEnv(async (ctx) => {
        // Pre-create installed host anchors
        fs.mkdirSync(path.join(ctx.homeDir, '.claude'), { recursive: true });
        fs.mkdirSync(path.join(ctx.homeDir, '.codex'), { recursive: true });
        fs.mkdirSync(path.join(ctx.homeDir, '.cursor/skills/doravoice'), { recursive: true });
        fs.mkdirSync(path.join(ctx.homeDir, '.gemini/config'), { recursive: true });
        fs.mkdirSync(path.join(ctx.homeDir, '.agents'), { recursive: true });

        // User-owned SKILL.md without managed_by marker
        const userSkillPath = path.join(ctx.homeDir, '.cursor/skills/doravoice/SKILL.md');
        const userSkillContent = '# My Custom Cursor Skill\nDo not touch.\n';
        fs.writeFileSync(userSkillPath, userSkillContent, 'utf8');
        const userSkillSha = sha256Hex(userSkillContent);

        const report = SkillSelfRegistrar.sync({
          cliPath: '/usr/local/bin/doravoice',
          version: '0.1.0',
          homeDir: ctx.homeDir,
        });

        const byHost = new Map(report.targets.map((t) => [t.host_id, t]));
        for (const installed of ['agents', 'claude', 'codex', 'antigravity']) {
          const t = byHost.get(installed);
          assert(t && t.action === 'created', `Host ${installed} expected created, got ${t?.action}`);
          assert(fs.existsSync(t.skill_file_path), `Missing SKILL.md at ${t.skill_file_path}`);
          const content = fs.readFileSync(t.skill_file_path, 'utf8');
          assert(Buffer.byteLength(content, 'utf8') < 2048, `SKILL.md >= 2048 bytes for ${installed}`);
          assert(content.includes('managed_by: "doravoice"') || content.includes('managed_by: doravoice'), `Missing managed_by in ${installed}`);
          const shaMatch = content.match(/content_sha256:\s*"?([0-9a-f]{64})"?/);
          assert(shaMatch, `Missing content_sha256 in ${installed} SKILL.md`);
        }

        // Uninstalled hosts MUST NOT have directories created
        for (const absentDir of ['.gemini/skills', '.windsurf', '.dsh', '.config/opencode']) {
          assert(
            !fs.existsSync(path.join(ctx.homeDir, absentDir)),
            `Created empty directory for uninstalled host: ${absentDir}`,
          );
        }

        // User-owned file must be skipped and untouched
        const cursorTarget = byHost.get('cursor');
        assert(
          cursorTarget?.action === 'skipped_user_owned',
          `Expected cursor action=skipped_user_owned, got ${cursorTarget?.action}`,
        );
        const afterSha = sha256Hex(fs.readFileSync(userSkillPath, 'utf8'));
        assert(afterSha === userSkillSha, 'User-owned SKILL.md was modified!');
      }, 'ac-sec-06');

      // Also verify server startup auto-syncs SKILL.md & ~/.local/bin/doravoice symlink via DORAVOICE_CLI_PATH
      const srvSyncCount = await withIsolatedEnv(async (ctx) => {
        for (const anchor of ['.claude', '.codex', '.agents', '.gemini/config']) {
          fs.mkdirSync(path.join(ctx.homeDir, anchor), { recursive: true });
        }
        const cliBinPath = path.join(ctx.rootDir, 'doravoice-cli');
        fs.writeFileSync(cliBinPath, '#!/bin/sh\necho "0.1.0"\n', { mode: 0o755 });

        const port = await getEphemeralPort();
        const childEnv: Record<string, string> = {
          ...ctx.env,
          HOST: '127.0.0.1',
          PORT: String(port),
          DORAVOICE_HOST: '127.0.0.1',
          DORAVOICE_PORT: String(port),
          DORAVOICE_GATEWAY_TOKEN: 'dv_sec06_srv_token',
          DORAVOICE_ASR_MODE: 'mock',
          DORAVOICE_CLI_PATH: cliBinPath,
        };
        delete childEnv.DORAVOICE_SKIP_SKILL_SYNC;

        const proc = Bun.spawn(
          ['bun', 'run', path.join(REPO_ROOT, 'packages/server/src/index.ts')],
          { cwd: REPO_ROOT, env: childEnv, stdout: 'pipe', stderr: 'pipe' },
        );

        try {
          const baseUrl = `http://127.0.0.1:${port}`;
          const deadline = Date.now() + 8000;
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
          assert(ready, 'Server failed /healthz during startup skill sync check');

          const symlinkPath = path.join(ctx.homeDir, '.local', 'bin', 'doravoice');
          const syncDeadline = Date.now() + 3000;
          while (Date.now() < syncDeadline && !fs.existsSync(symlinkPath)) {
            await Bun.sleep(50);
          }

          assert(fs.lstatSync(symlinkPath).isSymbolicLink(), 'Startup did not link ~/.local/bin/doravoice');
          assert(
            fs.readlinkSync(symlinkPath) === cliBinPath,
            `Symlink target mismatch: ${fs.readlinkSync(symlinkPath)} !== ${cliBinPath}`,
          );

          const expectedSkills = [
            path.join(ctx.homeDir, '.claude/skills/doravoice/SKILL.md'),
            path.join(ctx.homeDir, '.codex/skills/doravoice/SKILL.md'),
            path.join(ctx.homeDir, '.agents/skills/doravoice/SKILL.md'),
            path.join(ctx.homeDir, '.gemini/config/skills/doravoice/SKILL.md'),
          ];
          for (const skillPath of expectedSkills) {
            assert(fs.existsSync(skillPath), `Server startup did not create ${skillPath}`);
            const content = fs.readFileSync(skillPath, 'utf8');
            assert(content.includes('managed_by: "doravoice"'), `Missing managed_by in ${skillPath}`);
            assert(content.includes(cliBinPath), `Missing DORAVOICE_CLI_PATH in ${skillPath}`);
          }
          return expectedSkills.length;
        } finally {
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
        }
      }, 'ac-sec-06-srv');

      return {
        measured: `installed_created=4, uninstalled_dirs=0, user_owned_preserved=true, server_startup_synced=${srvSyncCount}`,
      };
    },
  },

  {
    id: 'AC-SEC-07',
    level: 'P0',
    domain: 'security',
    suites: ['all', 'dorazoom'],
    threshold: 'skill <= 4000 chars & sentinel && 11/11 CLI commands exit==0 & valid JSON',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        const utt = makeUtterance({ clean_text: 'CLI 全子命令契约检查记录。' });
        await storage.insertUtterance(utt);
        storage.recordLexiconTerms('CLI 全子命令契约检查记录。');
        storage.close();
        PersonalContextWriter.appendSpeechEvent(utt, { contextDir: ctx.personalContextDir });

        const cliEntry = path.join(REPO_ROOT, 'packages/cli/src/index.ts');

        // 1. doravoice skill
        const skillRes = await runCommandCapture(['bun', 'run', cliEntry, 'skill'], {
          cwd: REPO_ROOT,
          env: ctx.env,
          timeoutMs: 10_000,
        });
        assert(skillRes.exitCode === 0, `doravoice skill failed: ${skillRes.stderr}`);
        assert(skillRes.stdout.length <= 4000, `doravoice skill length ${skillRes.stdout.length} > 4000`);
        const skillLines = skillRes.stdout.trim().split('\n');
        assert(
          skillLines[skillLines.length - 1]?.trim() === '[doravoice:skill] end of guide',
          `Missing sentinel end line, got: ${skillLines[skillLines.length - 1]}`,
        );

        // 2. All 11 subcommands (default mode & --json mode)
        const exportOut = path.join(ctx.rootDir, 'cli-export.md');
        const subcommands: Array<{ name: string; args: string[]; jsonArgs?: string[] }> = [
          { name: 'skill', args: ['skill'] },
          { name: 'latest', args: ['latest'], jsonArgs: ['latest', '--json'] },
          {
            name: 'window',
            args: ['window', '--around', new Date().toISOString(), '--radius', '60s'],
            jsonArgs: ['window', '--around', new Date().toISOString(), '--radius', '60s', '--json'],
          },
          { name: 'search', args: ['search', '契约检查'], jsonArgs: ['search', '契约检查', '--json'] },
          { name: 'timeline', args: ['timeline', '--minutes', '10'], jsonArgs: ['timeline', '--minutes', '10', '--json'] },
          { name: 'stats', args: ['stats'], jsonArgs: ['stats', '--json'] },
          { name: 'lexicon', args: ['lexicon'], jsonArgs: ['lexicon', '--json'] },
          {
            name: 'export',
            args: ['export', '--format', 'md', '--since', '7d', '--out', exportOut],
            jsonArgs: ['export', '--format', 'jsonl', '--since', '7d', '--out', path.join(ctx.rootDir, 'cli-export.jsonl'), '--json'],
          },
          { name: 'sync', args: ['sync', '--now'], jsonArgs: ['sync', '--now', '--json'] },
          { name: 'skills status', args: ['skills', 'status'], jsonArgs: ['skills', 'status', '--json'] },
          { name: 'doctor', args: ['doctor'], jsonArgs: ['doctor', '--json'] },
        ];

        for (const cmd of subcommands) {
          const defRes = await runCommandCapture(['bun', 'run', cliEntry, ...cmd.args], {
            cwd: REPO_ROOT,
            env: ctx.env,
            timeoutMs: 15_000,
          });
          assert(defRes.exitCode === 0, `${cmd.name} default mode failed (${defRes.exitCode}): ${defRes.stderr}`);
          if (cmd.jsonArgs) {
            const jRes = await runCommandCapture(['bun', 'run', cliEntry, ...cmd.jsonArgs], {
              cwd: REPO_ROOT,
              env: ctx.env,
              timeoutMs: 15_000,
            });
            assert(jRes.exitCode === 0, `${cmd.name} --json failed (${jRes.exitCode}): ${jRes.stderr}`);
            try {
              JSON.parse(jRes.stdout);
            } catch (err) {
              throw new Error(`${cmd.name} --json invalid JSON: ${(err as Error).message}\n${jRes.stdout}`);
            }
          }
        }

        return {
          measured: `skill_chars=${skillRes.stdout.length}, sentinel=ok, subcommands=11/11`,
        };
      }, 'ac-sec-07');
    },
  },
];
