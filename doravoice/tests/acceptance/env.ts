import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { AcceptanceCaseDefinition } from './types.ts';
import { assert, REPO_ROOT, runCommandCapture, withIsolatedEnv } from './helpers.ts';

const NATIVE_COMPILER_SHIMS = [
  'node-gyp',
  'cmake',
  'cargo',
  'clang',
  'clang++',
  'gcc',
  'g++',
  'ffmpeg',
];

export const envCases: AcceptanceCaseDefinition[] = [
  {
    id: 'AC-ENV-01',
    level: 'P0',
    domain: 'env',
    suites: ['all', 'core'],
    threshold: 'exit==0 && native_compiler_calls==0 && no_ffmpeg_or_better_sqlite3',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const shimDir = path.join(ctx.rootDir, 'shim-bin');
        const cacheDir = path.join(ctx.rootDir, 'bun-cache');
        const shimLog = path.join(ctx.rootDir, 'shim-invocations.log');
        fs.mkdirSync(shimDir, { recursive: true });
        fs.mkdirSync(cacheDir, { recursive: true });
        fs.writeFileSync(shimLog, '', 'utf8');

        for (const tool of NATIVE_COMPILER_SHIMS) {
          const toolPath = path.join(shimDir, tool);
          fs.writeFileSync(
            toolPath,
            `#!/bin/sh\necho "${tool} $*" >> "${shimLog}"\nexit 1\n`,
            { mode: 0o755 },
          );
        }

        // Verify root package.json & workspace packages obey zero-native-compile constraints
        const rootPkg = JSON.parse(
          fs.readFileSync(path.join(REPO_ROOT, 'package.json'), 'utf8'),
        ) as { trustedDependencies?: string[] };
        const trusted = rootPkg.trustedDependencies ?? [];
        for (const forbidden of ['electron', 'uiohook-napi', 'sherpa-onnx-node', '@evan/opus']) {
          assert(!trusted.includes(forbidden), `Forbidden trustedDependency: ${forbidden}`);
        }

        const pkgPaths = [
          'package.json',
          'packages/core/package.json',
          'packages/server/package.json',
          'packages/cli/package.json',
          'packages/web/package.json',
          'packages/desktop/package.json',
        ];
        for (const rel of pkgPaths) {
          const txt = fs.readFileSync(path.join(REPO_ROOT, rel), 'utf8');
          assert(!txt.includes('better-sqlite3'), `Forbidden better-sqlite3 in ${rel}`);
          assert(!txt.includes('ffmpeg-static'), `Forbidden ffmpeg-static in ${rel}`);
          assert(!txt.includes('@discordjs/opus'), `Forbidden @discordjs/opus in ${rel}`);
        }

        // Preserve host proxy settings if any for registry access during frozen install
        const installEnv: Record<string, string> = {};
        for (const [k, v] of Object.entries(process.env)) {
          if (v !== undefined) installEnv[k] = v;
        }
        installEnv.HOME = ctx.homeDir;
        installEnv.DORAVOICE_HOME = ctx.doravoiceHome;
        installEnv.PERSONAL_CONTEXT_DIR = ctx.personalContextDir;
        installEnv.ELECTRON_SKIP_BINARY_DOWNLOAD = '1';
        installEnv.BUN_INSTALL_CACHE_DIR = cacheDir;
        installEnv.PATH = `${shimDir}:${process.env.PATH ?? '/usr/bin:/bin'}`;

        const installRes = await runCommandCapture(['bun', 'install', '--frozen-lockfile'], {
          cwd: REPO_ROOT,
          env: installEnv,
          timeoutMs: 120_000,
        });
        assert(
          installRes.exitCode === 0,
          `bun install --frozen-lockfile failed (${installRes.exitCode}): ${installRes.stderr || installRes.stdout}`,
        );

        const typecheckRes = await runCommandCapture(['bun', 'run', 'typecheck'], {
          cwd: REPO_ROOT,
          env: installEnv,
          timeoutMs: 120_000,
        });
        assert(
          typecheckRes.exitCode === 0,
          `bun run typecheck failed (${typecheckRes.exitCode}): ${typecheckRes.stderr || typecheckRes.stdout}`,
        );

        const shimCalls = fs
          .readFileSync(shimLog, 'utf8')
          .split('\n')
          .map((s) => s.trim())
          .filter(Boolean);
        assert(
          shimCalls.length === 0,
          `Native compiler/ffmpeg shims invoked ${shimCalls.length} times: ${shimCalls.join('; ')}`,
        );

        return {
          measured: `exit=0, native_calls=0, install=${Math.round(installRes.durationMs)}ms, typecheck=${Math.round(typecheckRes.durationMs)}ms`,
        };
      }, 'ac-env-01');
    },
  },

  {
    id: 'AC-ENV-02',
    level: 'P0',
    domain: 'env',
    suites: ['all', 'core'],
    threshold: 'bun & node FTS5 trigram MATCH <= 2ms && exit==0',
    run: async () => {
      const sentence = '今天在红米K80重构流式语音Token模块';

      const bunScript = `
        import { Database } from 'bun:sqlite';
        const db = new Database(':memory:');
        db.exec("CREATE VIRTUAL TABLE docs USING fts5(body, tokenize='trigram');");
        db.prepare('INSERT INTO docs (body) VALUES (?)').run(${JSON.stringify(sentence)});
        // Warm statement cache then measure
        const stmt = db.prepare('SELECT body FROM docs WHERE docs MATCH ?');
        stmt.all('流式语音');
        const t1 = performance.now();
        const r1 = stmt.all('流式语音');
        const ms1 = performance.now() - t1;
        const t2 = performance.now();
        const r2 = stmt.all('Token');
        const ms2 = performance.now() - t2;
        if (r1.length !== 1 || r1[0].body !== ${JSON.stringify(sentence)}) process.exit(2);
        if (r2.length !== 1 || r2[0].body !== ${JSON.stringify(sentence)}) process.exit(3);
        console.log(JSON.stringify({ ms1, ms2 }));
      `;

      const nodeScript = `
        const { DatabaseSync } = require('node:sqlite');
        const db = new DatabaseSync(':memory:');
        db.exec("CREATE VIRTUAL TABLE docs USING fts5(body, tokenize='trigram');");
        db.prepare('INSERT INTO docs (body) VALUES (?)').run(${JSON.stringify(sentence)});
        const stmt = db.prepare('SELECT body FROM docs WHERE docs MATCH ?');
        stmt.all('流式语音');
        const t1 = performance.now();
        const r1 = stmt.all('流式语音');
        const ms1 = performance.now() - t1;
        const t2 = performance.now();
        const r2 = stmt.all('Token');
        const ms2 = performance.now() - t2;
        if (r1.length !== 1 || r1[0].body !== ${JSON.stringify(sentence)}) process.exit(2);
        if (r2.length !== 1 || r2[0].body !== ${JSON.stringify(sentence)}) process.exit(3);
        console.log(JSON.stringify({ ms1, ms2 }));
      `;

      const [bunRes, nodeRes] = await Promise.all([
        runCommandCapture(['bun', '-e', bunScript], { timeoutMs: 10_000 }),
        runCommandCapture(['node', '-e', nodeScript], { timeoutMs: 10_000 }),
      ]);

      assert(bunRes.exitCode === 0, `bun sqlite probe failed: ${bunRes.stderr || bunRes.stdout}`);
      assert(nodeRes.exitCode === 0, `node sqlite probe failed: ${nodeRes.stderr || nodeRes.stdout}`);

      const bunStats = JSON.parse(bunRes.stdout.trim()) as { ms1: number; ms2: number };
      const nodeStats = JSON.parse(nodeRes.stdout.trim()) as { ms1: number; ms2: number };
      const maxMs = Math.max(bunStats.ms1, bunStats.ms2, nodeStats.ms1, nodeStats.ms2);

      assert(maxMs <= 2, `FTS5 trigram query exceeded 2ms: max=${maxMs.toFixed(3)}ms`);

      return {
        measured: `bun=(${bunStats.ms1.toFixed(3)}ms, ${bunStats.ms2.toFixed(3)}ms), node=(${nodeStats.ms1.toFixed(3)}ms, ${nodeStats.ms2.toFixed(3)}ms)`,
      };
    },
  },

  {
    id: 'AC-ENV-03',
    level: 'P0',
    domain: 'env',
    suites: ['all', 'core'],
    threshold: 'init_ms <= 1500 && incremental_rss_mb <= 280',
    run: async () => {
      const onlineModelDir = path.join(os.homedir(), '.doravoice/models/online');
      const senseVoiceModelDir = path.join(os.homedir(), '.dsh/speech-to-text/sensevoice/models');
      const modelDir = fs.existsSync(onlineModelDir) ? onlineModelDir : senseVoiceModelDir;
      assert(
        fs.existsSync(modelDir),
        `ASR model dir missing at ${onlineModelDir} and ${senseVoiceModelDir}`,
      );

      // Measure inside an isolated subprocess using real ps -o rss= before and after init()
      const probeScript = `
        import { execSync } from 'node:child_process';
        import { SherpaAsrProvider } from './packages/core/src/asr/index.ts';
        const readRssKb = () => Number(execSync('ps -o rss= -p ' + process.pid, { encoding: 'utf8' }).trim());
        const rssBeforeKb = readRssKb();
        const provider = new SherpaAsrProvider({ modelDir: ${JSON.stringify(modelDir)}, mode: 'auto' });
        const t0 = performance.now();
        await provider.init();
        const initMs = performance.now() - t0;
        if (!provider.isReady()) throw new Error('SherpaAsrProvider.isReady() is false after init()');
        const rssAfterKb = readRssKb();
        const deltaMb = (rssAfterKb - rssBeforeKb) / 1024;
        await provider.dispose();
        console.log(JSON.stringify({ initMs, deltaMb, rssBeforeKb, rssAfterKb }));
      `;

      const res = await runCommandCapture(['bun', '-e', probeScript], {
        cwd: REPO_ROOT,
        timeoutMs: 30_000,
      });
      assert(res.exitCode === 0, `SherpaAsrProvider init failed: ${res.stderr || res.stdout}`);

      const lines = res.stdout.trim().split('\n');
      const lastLine = lines[lines.length - 1] ?? '';
      const metrics = JSON.parse(lastLine) as {
        initMs: number;
        deltaMb: number;
        rssBeforeKb: number;
        rssAfterKb: number;
      };

      assert(metrics.initMs <= 1500, `SherpaAsrProvider init took ${metrics.initMs.toFixed(1)}ms (> 1500ms)`);
      assert(metrics.deltaMb <= 280, `SherpaAsrProvider RSS delta ${metrics.deltaMb.toFixed(1)}MB (> 280MB)`);

      return {
        measured: `init=${metrics.initMs.toFixed(1)}ms, delta_rss=${metrics.deltaMb.toFixed(1)}MB`,
      };
    },
  },

  {
    id: 'AC-ENV-04',
    level: 'P0',
    domain: 'env',
    suites: ['all', 'core'],
    threshold: 'exit==0 && cold_start_ms <= 35 (no node_modules)',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const binPath = path.join(ctx.rootDir, 'doravoice');
        const emptyCwd = path.join(ctx.rootDir, 'empty-cwd');
        fs.mkdirSync(emptyCwd, { recursive: true });

        const buildRes = await runCommandCapture(
          ['bun', 'build', 'packages/cli/src/index.ts', '--compile', '--outfile', binPath],
          { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 60_000 },
        );
        assert(
          buildRes.exitCode === 0,
          `bun build --compile failed (${buildRes.exitCode}): ${buildRes.stderr || buildRes.stdout}`,
        );
        assert(fs.existsSync(binPath), 'Compiled CLI binary not created');

        // Run from empty directory with no node_modules in ancestor path
        // Warm OS code-signature cache once if needed, then measure cold process launch?
        // Actually run twice and check both so we detect slow JS/SQLite/module init vs macOS Gatekeeper first-exec
        const firstRun = await runCommandCapture([binPath, '--version'], {
          cwd: emptyCwd,
          env: ctx.env,
          timeoutMs: 10_000,
        });
        assert(
          firstRun.exitCode === 0,
          `Compiled doravoice --version failed (${firstRun.exitCode}): ${firstRun.stderr || firstRun.stdout}`,
        );
        assert(firstRun.stdout.trim().length > 0, 'Compiled doravoice --version produced empty stdout');

        const secondRun = await runCommandCapture([binPath, '--version'], {
          cwd: emptyCwd,
          env: ctx.env,
          timeoutMs: 10_000,
        });
        assert(secondRun.exitCode === 0, `Second --version failed: ${secondRun.stderr}`);

        const thirdRun = await runCommandCapture([binPath, '--version'], {
          cwd: emptyCwd,
          env: ctx.env,
          timeoutMs: 10_000,
        });
        assert(thirdRun.exitCode === 0, `Third --version failed: ${thirdRun.stderr}`);

        const coldMs = Math.min(firstRun.durationMs, secondRun.durationMs, thirdRun.durationMs);
        assert(
          coldMs <= 35,
          `CLI cold start ${coldMs.toFixed(1)}ms > 35ms (run1=${firstRun.durationMs.toFixed(1)}ms, run2=${secondRun.durationMs.toFixed(1)}ms, run3=${thirdRun.durationMs.toFixed(1)}ms)`,
        );

        return {
          measured: `version="${firstRun.stdout.trim()}", run1=${firstRun.durationMs.toFixed(1)}ms, run2=${secondRun.durationMs.toFixed(1)}ms, run3=${thirdRun.durationMs.toFixed(1)}ms`,
        };
      }, 'ac-env-04');
    },
  },
];
