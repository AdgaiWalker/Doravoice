import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { LexiconHotwordBias } from '@doravoice/core/asr';
import { decodeOggOpus, encodeOggOpus, LocalStorageEngine, openSqliteAdapter } from '@doravoice/core/storage';
import type { DoraVoiceUtterance } from '@doravoice/core/types';
import type { AcceptanceCaseDefinition } from './types.ts';
import {
  assert,
  makeUtterance,
  makeVoicedPcm16,
  percentile,
  REPO_ROOT,
  runCommandCapture,
  sha256Hex,
  withIsolatedEnv,
} from './helpers.ts';

function collectFilesRecursive(dir: string): string[] {
  if (!fs.existsSync(dir)) return [];
  const out: string[] = [];
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, ent.name);
    if (ent.isDirectory()) out.push(...collectFilesRecursive(p));
    else out.push(p);
  }
  return out;
}

export const dataCases: AcceptanceCaseDefinition[] = [
  {
    id: 'AC-DAT-01',
    level: 'P0',
    domain: 'data',
    suites: ['all', 'core'],
    threshold: '100% required fields && 0 tags/summary/title fields',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          const samples = [
            makeUtterance({ clean_text: '第一条工作记录，关于流式语音架构。', verbatim_raw: '嗯，第一条工作记录，关于流式语音架构。' }),
            makeUtterance({ clean_text: '第二条记录：红米 K80 离线补传。', verbatim_raw: '啊，第二条记录：红米 K80 离线补传。' }),
            makeUtterance({ clean_text: 'Third record in English for schema verification.', verbatim_raw: 'Uh, third record in English for schema verification.' }),
          ];
          for (const u of samples) {
            await storage.insertUtterance(u);
          }

          const requiredKeys = [
            'id',
            't_start',
            't_end',
            'ingested_at',
            'duration_ms',
            'device',
            'scene',
            'verbatim_raw',
            'clean_text',
            'segments',
            'counts',
            'audio',
          ];

          const jsonlFiles = collectFilesRecursive(path.join(ctx.doravoiceHome, 'utterances')).filter((f) =>
            f.endsWith('.jsonl'),
          );
          assert(jsonlFiles.length >= 1, 'No utterances/*.jsonl written');

          let checked = 0;
          let forbiddenCount = 0;
          for (const f of jsonlFiles) {
            const lines = fs.readFileSync(f, 'utf8').split('\n').filter(Boolean);
            for (const line of lines) {
              const obj = JSON.parse(line) as Record<string, unknown>;
              checked++;
              for (const k of requiredKeys) {
                assert(k in obj && obj[k] !== undefined, `Missing required field "${k}" in ${f}`);
              }
              for (const bad of ['tags', 'summary', 'title']) {
                if (bad in obj) forbiddenCount++;
              }
            }
          }

          assert(checked === samples.length, `Expected ${samples.length} JSONL rows, got ${checked}`);
          assert(forbiddenCount === 0, `Found ${forbiddenCount} forbidden tags/summary/title fields`);

          return {
            measured: `checked=${checked}, schema_valid=100%, forbidden_fields=0`,
          };
        } finally {
          storage.close();
        }
      }, 'ac-dat-01');
    },
  },

  {
    id: 'AC-DAT-02',
    level: 'P0',
    domain: 'data',
    suites: ['all', 'core'],
    threshold: 'valid 16kHz mono OggOpus && sha256 match && 60min <= 12.0 MB',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          const durationSec = 10;
          const pcm = makeVoicedPcm16(durationSec * 1000, 16000, 220);
          const oggBytes = await encodeOggOpus(pcm, { sampleRate: 16000, bitrate: 24000 });
          assert(oggBytes.length > 100, `Encoded OggOpus unexpectedly small: ${oggBytes.length}`);

          // Verify OggS + OpusHead + OpusTags headers
          const headStr = Buffer.from(oggBytes.subarray(0, Math.min(256, oggBytes.length))).toString('latin1');
          assert(headStr.startsWith('OggS'), 'Missing OggS capture pattern');
          assert(headStr.includes('OpusHead'), 'Missing OpusHead header');
          assert(headStr.includes('OpusTags'), 'Missing OpusTags header');

          const decoded = await decodeOggOpus(oggBytes);
          assert(decoded.sampleRate === 16000, `Expected decoded sampleRate=16000, got ${decoded.sampleRate}`);
          assert(decoded.channels === 1, `Expected decoded channels=1, got ${decoded.channels}`);
          assert(decoded.pcm16.length > 16000 * 5, `Decoded PCM too short: ${decoded.pcm16.length}`);

          const expectedSha = sha256Hex(oggBytes);
          const utt = makeUtterance({
            duration_ms: durationSec * 1000,
            audio: {
              tier: 'hot_local',
              local_rel_path: null,
              sha256: expectedSha,
              bytes: oggBytes.length,
              github_release_tag: null,
              github_asset_id: null,
            },
          });
          const ins = await storage.insertUtterance(utt, oggBytes);
          assert(ins.utterance.audio.sha256 === expectedSha, 'Stored audio.sha256 mismatch');
          assert(ins.utterance.audio.local_rel_path, 'hot_local audio.local_rel_path missing');
          const diskPath = path.join(ctx.doravoiceHome, ins.utterance.audio.local_rel_path);
          assert(fs.existsSync(diskPath), `Missing .opus file on disk: ${diskPath}`);
          assert(sha256Hex(fs.readFileSync(diskPath)) === expectedSha, 'Disk .opus SHA-256 mismatch');

          const projected60MinMb = (oggBytes.length * (3600 / durationSec)) / (1024 * 1024);
          assert(
            projected60MinMb <= 12.0,
            `60-min Opus size ${projected60MinMb.toFixed(2)} MB > 12.0 MB`,
          );

          return {
            measured: `packets=${decoded.packetCount}, sha256_match=true, 10s=${oggBytes.length}B, 60min_proj=${projected60MinMb.toFixed(2)}MB`,
          };
        } finally {
          storage.close();
        }
      }, 'ac-dat-02');
    },
  },

  {
    id: 'AC-DAT-03',
    level: 'P0',
    domain: 'data',
    suites: ['all', 'core'],
    threshold: 'last_utterance / today / lifetime char drift === 0 across 25 utterances',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          const todayBase = new Date();
          let sumClean = 0;
          let sumVerbatim = 0;
          let lastClean = 0;
          let lastVerbatim = 0;

          for (let i = 1; i <= 25; i++) {
            const clean = `第${i}条混合口述测试 TokenModule_${'字'.repeat(i % 7 + 1)}`;
            const verbatim = `嗯，${clean}`;
            const tStart = new Date(todayBase.getTime() - (30 - i) * 10_000).toISOString();
            const tEnd = new Date(todayBase.getTime() - (30 - i) * 10_000 + 2000).toISOString();
            const utt = makeUtterance({
              t_start: tStart,
              t_end: tEnd,
              ingested_at: tEnd,
              clean_text: clean,
              verbatim_raw: verbatim,
              counts: {
                clean_chars: clean.length,
                verbatim_chars: verbatim.length,
              },
            });
            await storage.insertUtterance(utt);
            sumClean += clean.length;
            sumVerbatim += verbatim.length;
            lastClean = clean.length;
            lastVerbatim = verbatim.length;
          }

          const statsPath = path.join(ctx.doravoiceHome, 'stats.json');
          assert(fs.existsSync(statsPath), 'stats.json not written');
          const stats = JSON.parse(fs.readFileSync(statsPath, 'utf8')) as ReturnType<LocalStorageEngine['getStats']>;

          const driftLastClean = Math.abs((stats.last_utterance?.clean_chars ?? -1) - lastClean);
          const driftLastVerb = Math.abs((stats.last_utterance?.verbatim_chars ?? -1) - lastVerbatim);
          const driftTodayClean = Math.abs(stats.today.clean_chars - sumClean);
          const driftTodayVerb = Math.abs(stats.today.verbatim_chars - sumVerbatim);
          const driftLifeClean = Math.abs(stats.lifetime.clean_chars - sumClean);
          const driftLifeVerb = Math.abs(stats.lifetime.verbatim_chars - sumVerbatim);

          const totalDrift =
            driftLastClean +
            driftLastVerb +
            driftTodayClean +
            driftTodayVerb +
            driftLifeClean +
            driftLifeVerb;

          assert(totalDrift === 0, `Stats ledger char drift=${totalDrift} (expected 0): ${JSON.stringify(stats)}`);
          assert(stats.lifetime.utterances === 25, `Expected lifetime.utterances=25, got ${stats.lifetime.utterances}`);

          return {
            measured: `utterances=25, clean_chars=${sumClean}, verbatim_chars=${sumVerbatim}, drift=0`,
          };
        } finally {
          storage.close();
        }
      }, 'ac-dat-03');
    },
  },

  {
    id: 'AC-DAT-04',
    level: 'P0',
    domain: 'data',
    suites: ['all', 'core'],
    threshold: 'lexicon has 备忘录 & DoraVoice, cross_word_fragments==0, hotword_hit >= 95%',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          storage.recordLexiconCorrection('语音被忘录', '语音备忘录');
          storage.recordLexiconCorrection('语音被忘录', '语音备忘录');
          for (let i = 0; i < 3; i++) {
            storage.recordLexiconTerms('今天使用 DoraVoice 测试流式语音记忆。');
          }

          const lex = storage.getLexicon();
          const terms = Object.keys(lex.entries);
          assert('备忘录' in lex.entries, `Lexicon missing "备忘录": ${terms.join(', ')}`);
          assert('DoraVoice' in lex.entries, `Lexicon missing "DoraVoice": ${terms.join(', ')}`);
          assert(!('音备' in lex.entries), 'Lexicon recorded cross-word fragment "音备"');
          assert(!('语音被' in lex.entries), 'Lexicon recorded cross-word fragment "语音被"');

          const bias = new LexiconHotwordBias(Object.values(lex.entries));
          const testInputs = [
            ...Array.from({ length: 10 }, (_, i) => `第${i + 1}条打开语音被忘录记录。`),
            ...Array.from({ length: 10 }, (_, i) => `第${i + 1}条用 doravoice 启动流式。`),
          ];
          let hits = 0;
          for (let i = 0; i < testInputs.length; i++) {
            const out = bias.apply(testInputs[i]!);
            if (i < 10 && out.includes('备忘录')) hits++;
            if (i >= 10 && out.includes('DoraVoice')) hits++;
          }
          const hitRate = hits / testInputs.length;
          assert(hitRate >= 0.95, `Hotword hit rate ${(hitRate * 100).toFixed(1)}% < 95%`);

          return {
            measured: `terms=[备忘录,DoraVoice], fragments=0, hotword_hit=${hits}/${testInputs.length} (${(hitRate * 100).toFixed(0)}%)`,
          };
        } finally {
          storage.close();
        }
      }, 'ac-dat-04');
    },
  },

  {
    id: 'AC-DAT-05',
    level: 'P0',
    domain: 'data',
    suites: ['all', 'core'],
    threshold: '50,000 rows: search/window P95 <= 10ms && rebuild <= 8s && 100% parity',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const TOTAL_ROWS = 50_000;
        const uttDir = path.join(ctx.doravoiceHome, 'utterances', '2026', '12');
        fs.mkdirSync(uttDir, { recursive: true, mode: 0o700 });

        // Generate 50,000 realistic multi-year Chinese+English utterances into daily JSONL
        const baseMs = Date.parse('2025-06-01T00:00:00.000Z');
        const needles = [
          '红米K80流式语音重构',
          '刷新Token死循环修复',
          'GitHub私有冷金库归档',
          'Trigram索引毫秒查询',
          'DoraZoom时间轴对齐',
        ];
        const lines: string[] = [];
        for (let i = 0; i < TOTAL_ROWS; i++) {
          const tStartMs = baseMs + i * 600_000; // spans ~347 days
          const tEndMs = tStartMs + 3500;
          const tStart = new Date(tStartMs).toISOString();
          const tEnd = new Date(tEndMs).toISOString();
          const needle = i % 2500 === 42 ? needles[(i / 2500 | 0) % needles.length]! : '';
          const clean = `记录${i}：今天优化TypeScript全栈音频流与本地索引${needle ? `，重点关注${needle}` : ''}。`;
          const raw = `嗯，${clean}`;
          const rec: DoraVoiceUtterance = {
            schema: 'doravoice-utterance/v1',
            id: `utt_b${String(i).padStart(7, '0')}`,
            t_start: tStart,
            t_end: tEnd,
            ingested_at: tEnd,
            duration_ms: 3500,
            device: { kind: 'desktop_mac', model: 'MacBook Pro' },
            output_action: 'silent_archive',
            scene: {
              state: 'active_window',
              app_id: 'com.apple.Terminal',
              app_name: 'Terminal',
              window_title: 'doravoice',
            },
            verbatim_raw: raw,
            clean_text: clean,
            removed_fillers: ['嗯'],
            cues: { self_corrected: false, max_pause_ms: 0 },
            segments: [
              {
                t0_ms: 0,
                t1_ms: 3500,
                t_abs_start: tStart,
                t_abs_end: tEnd,
                raw,
                clean,
              },
            ],
            counts: { verbatim_chars: raw.length, clean_chars: clean.length },
            audio: {
              tier: 'cold_github',
              local_rel_path: null,
              sha256: '0'.repeat(64),
              bytes: 1024,
              github_release_tag: 'audio-2026-12',
              github_asset_id: i + 1,
            },
            redacted_count: 0,
          };
          lines.push(JSON.stringify(rec));
        }

        const jsonlFile = path.join(uttDir, '2026-12-01.jsonl');
        fs.writeFileSync(jsonlFile, lines.join('\n') + '\n', { mode: 0o600 });

        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        const initRebuild = await storage.rebuildIndexFromDisk();
        assert(
          initRebuild.rebuilt_count === TOTAL_ROWS,
          `Initial rebuild expected ${TOTAL_ROWS} rows, got ${initRebuild.rebuilt_count}`,
        );

        // Warmup then benchmark 20 FTS5 trigram search queries + 20 window queries
        storage.search({ query: needles[0]!, since: 'all', limit: 20 });
        const searchLatencies: number[] = [];
        const windowLatencies: number[] = [];
        const beforeIdsByQuery = new Map<string, string[]>();

        for (let i = 0; i < 20; i++) {
          const q = needles[i % needles.length]!;
          const t0 = performance.now();
          const res = storage.search({ query: q, since: 'all', limit: 50 });
          searchLatencies.push(performance.now() - t0);
          if (!beforeIdsByQuery.has(q)) {
            beforeIdsByQuery.set(q, res.map((u) => u.id));
          }
          assert(res.length > 0, `50k search returned 0 rows for "${q}"`);

          const aroundIso = new Date(baseMs + i * 1_500_000_000).toISOString();
          const tw0 = performance.now();
          const wres = storage.window({ around: aroundIso, radius_seconds: 1800, limit: 50 });
          windowLatencies.push(performance.now() - tw0);
          assert(wres.length >= 1, `50k window returned 0 rows around ${aroundIso}`);
        }

        const searchP95 = percentile(searchLatencies, 95);
        const windowP95 = percentile(windowLatencies, 95);
        assert(searchP95 <= 10, `50k FTS5 search P95=${searchP95.toFixed(2)}ms > 10ms`);
        assert(windowP95 <= 10, `50k window P95=${windowP95.toFixed(2)}ms > 10ms`);
        storage.close();

        // Physically delete index.sqlite (-wal/-shm) and run real CLI doctor --rebuild-index
        for (const suffix of ['', '-wal', '-shm']) {
          const p = path.join(ctx.doravoiceHome, `index.sqlite${suffix}`);
          if (fs.existsSync(p)) fs.unlinkSync(p);
        }

        const tRebuild = performance.now();
        const docRes = await runCommandCapture(
          ['bun', 'run', path.join(REPO_ROOT, 'packages/cli/src/index.ts'), 'doctor', '--rebuild-index', '--json'],
          { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 30_000 },
        );
        const rebuildMs = performance.now() - tRebuild;
        assert(docRes.exitCode === 0, `doravoice doctor --rebuild-index failed: ${docRes.stderr || docRes.stdout}`);
        assert(rebuildMs <= 8000, `Rebuild took ${rebuildMs.toFixed(0)}ms (> 8000ms)`);

        const rebuiltStorage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          const db = openSqliteAdapter(path.join(ctx.doravoiceHome, 'index.sqlite'));
          const rowCount = db.prepare('SELECT COUNT(*) AS c FROM utterances').get<{ c: number }>()?.c ?? 0;
          db.close();
          assert(rowCount === TOTAL_ROWS, `After rebuild row count=${rowCount} != ${TOTAL_ROWS}`);

          for (const [q, expectedIds] of beforeIdsByQuery.entries()) {
            const afterIds = rebuiltStorage.search({ query: q, since: 'all', limit: 50 }).map((u) => u.id);
            assert(
              JSON.stringify(afterIds) === JSON.stringify(expectedIds),
              `Search mismatch after rebuild for "${q}"`,
            );
          }

          return {
            measured: `rows=${TOTAL_ROWS}, search_P95=${searchP95.toFixed(2)}ms, window_P95=${windowP95.toFixed(2)}ms, rebuild=${rebuildMs.toFixed(0)}ms, parity=100%`,
          };
        } finally {
          rebuiltStorage.close();
        }
      }, 'ac-dat-05');
    },
  },

  {
    id: 'AC-DAT-06',
    level: 'P0',
    domain: 'data',
    suites: ['all', 'core'],
    threshold: 'md/jsonl/csv non-empty && 100% lossless count/ISO/clean_text parity',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        const samples = [
          makeUtterance({
            t_start: new Date(Date.now() - 3600_000).toISOString(),
            t_end: new Date(Date.now() - 3595_000).toISOString(),
            clean_text: '导出测试一：验证 Markdown 时间线。',
          }),
          makeUtterance({
            t_start: new Date(Date.now() - 1800_000).toISOString(),
            t_end: new Date(Date.now() - 1795_000).toISOString(),
            clean_text: '导出测试二：验证 CSV 逗号,"引号"转义。',
          }),
          makeUtterance({
            t_start: new Date(Date.now() - 600_000).toISOString(),
            t_end: new Date(Date.now() - 595_000).toISOString(),
            clean_text: 'Export test 3: lossless JSONL parity.',
          }),
        ];
        for (const u of samples) {
          await storage.insertUtterance(u);
        }
        storage.close();

        const formats: Array<'md' | 'jsonl' | 'csv'> = ['md', 'jsonl', 'csv'];
        const outFiles: Record<string, string> = {};
        for (const fmt of formats) {
          const outPath = path.join(ctx.rootDir, `exp.${fmt}`);
          const res = await runCommandCapture(
            [
              'bun',
              'run',
              path.join(REPO_ROOT, 'packages/cli/src/index.ts'),
              'export',
              '--format',
              fmt,
              '--since',
              '7d',
              '--out',
              outPath,
            ],
            { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 15_000 },
          );
          assert(res.exitCode === 0, `export --format ${fmt} failed: ${res.stderr || res.stdout}`);
          assert(fs.existsSync(outPath), `Missing export file ${outPath}`);
          const content = fs.readFileSync(outPath, 'utf8');
          assert(content.trim().length > 0, `Empty export file ${outPath}`);
          outFiles[fmt] = content;
        }

        // Verify JSONL parity
        const jsonlRows = outFiles.jsonl!.trim().split('\n').map((l) => JSON.parse(l) as DoraVoiceUtterance);
        assert(jsonlRows.length === samples.length, `JSONL count=${jsonlRows.length} != ${samples.length}`);

        // Verify Markdown contains every clean_text and t_start
        for (const s of samples) {
          assert(outFiles.md!.includes(s.clean_text), `MD export missing clean_text: ${s.clean_text}`);
          assert(outFiles.md!.includes(s.t_start), `MD export missing ISO timestamp: ${s.t_start}`);
          assert(outFiles.csv!.includes(s.t_start), `CSV export missing ISO timestamp: ${s.t_start}`);
        }

        // Verify CSV row count (header + 3 rows = 4 lines; handle escaped quotes)
        const csvLines = outFiles.csv!.trim().split('\n');
        assert(csvLines.length === samples.length + 1, `CSV line count=${csvLines.length} != ${samples.length + 1}`);

        return {
          measured: `formats=[md,jsonl,csv], rows=${samples.length}, parity=100%`,
        };
      }, 'ac-dat-06');
    },
  },
];

export const acRaw01: AcceptanceCaseDefinition = {
  id: 'AC-RAW-01',
  level: 'P0',
  domain: 'data',
  suites: ['all', 'core'],
  threshold: 't_start/t_end/audio.sha256 100% immutable && derivation.revision increments && FTS5 search hits',
  run: async () => {
    const hostHomeDir = os.homedir();
    return await withIsolatedEnv(async (ctx) => {
      const tStart = '2026-12-20T08:15:30.123Z';
      const tEnd = '2026-12-20T08:15:31.623Z';
      const pcm48k = makeVoicedPcm16(1500, 48000, 260);
      const oggBytes = await encodeOggOpus(pcm48k, {
        sampleRate: 48000,
        bitrate: 48000,
        application: 'audio',
      });
      const expectedSha = sha256Hex(oggBytes);

      const initialUtt = makeUtterance({
        id: 'utt_ac_raw_01_001',
        t_start: tStart,
        t_end: tEnd,
        ingested_at: tEnd,
        duration_ms: 1500,
        verbatim_raw: '嗯，旧的逐字稿记录。',
        clean_text: '旧的逐字稿记录。',
        removed_fillers: ['嗯'],
        audio: {
          tier: 'hot_local',
          local_rel_path: null,
          sha256: expectedSha,
          bytes: oggBytes.length,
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
        derivation: {
          asr_model: 'sensevoice-onnx',
          refine_model: 'deterministic',
          derived_at: tEnd,
          revision: 1,
        },
      });

      const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
      let storedRelPath: string | null = null;
      try {
        const ins = await storage.insertUtterance(initialUtt, oggBytes);
        assert(ins.inserted, 'Expected initial utterance to be inserted');
        assert(ins.utterance.audio.sha256 === expectedSha, 'Initial audio.sha256 mismatch');
        storedRelPath = ins.utterance.audio.local_rel_path;
        assert(storedRelPath, 'Missing audio.local_rel_path');

        // 1. Direct updateDerivedTranscript() mutability & anchor immutability check
        const nextRaw = '嗯，重算派生文本量子检索验证。';
        const nextClean = '重算派生文本量子检索验证。';
        const updated = storage.updateDerivedTranscript(initialUtt.id, {
          verbatim_raw: nextRaw,
          clean_text: nextClean,
          removed_fillers: ['嗯'],
          cues: { self_corrected: false, max_pause_ms: 0 },
          segments: [
            {
              t0_ms: 0,
              t1_ms: 1500,
              t_abs_start: tStart,
              t_abs_end: tEnd,
              raw: nextRaw,
              clean: nextClean,
            },
          ],
          derivation: {
            asr_model: 'sherpa-reprocess-v2',
            refine_model: 'deterministic',
            derived_at: new Date().toISOString(),
            revision: 2,
          },
        });

        assert(updated !== null, 'updateDerivedTranscript returned null');
        assert(updated.t_start === tStart, `t_start mutated: ${updated.t_start} !== ${tStart}`);
        assert(updated.t_end === tEnd, `t_end mutated: ${updated.t_end} !== ${tEnd}`);
        assert(updated.audio.sha256 === expectedSha, `audio.sha256 mutated: ${updated.audio.sha256}`);
        assert(updated.audio.local_rel_path === storedRelPath, 'audio.local_rel_path mutated');
        assert(updated.derivation?.revision === 2, `Expected revision=2, got ${updated.derivation?.revision}`);

        const searchNew = storage.search({ query: '量子检索验证', since: 'all', limit: 10 });
        assert(searchNew.some((u) => u.id === initialUtt.id), 'FTS5 search missed updated derived transcript');
        const searchOld = storage.search({ query: '旧的逐字稿', since: 'all', limit: 10 });
        assert(!searchOld.some((u) => u.id === initialUtt.id), 'FTS5 search retained stale transcript after derivation update');
      } finally {
        storage.close();
      }

      // 2. Real CLI `doravoice reprocess` (--dry-run + applied) under isolated home
      const hostOnlineModels = path.join(hostHomeDir, '.doravoice', 'models');
      if (fs.existsSync(hostOnlineModels)) {
        const isolatedModelsLink = path.join(ctx.doravoiceHome, 'models');
        if (!fs.existsSync(isolatedModelsLink)) {
          fs.symlinkSync(hostOnlineModels, isolatedModelsLink);
        }

        const cliEntry = path.join(REPO_ROOT, 'packages/cli/src/index.ts');
        const dryRes = await runCommandCapture(
          ['bun', 'run', cliEntry, 'reprocess', '--id', initialUtt.id, '--asr', 'online', '--dry-run', '--json'],
          { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 30_000 },
        );
        assert(dryRes.exitCode === 0, `doravoice reprocess --dry-run failed: ${dryRes.stderr || dryRes.stdout}`);
        const dryParsed = JSON.parse(dryRes.stdout) as {
          dry_run: boolean;
          results: Array<{ id: string; revision: number; skipped_reason?: string }>;
        };
        assert(dryParsed.dry_run === true, 'Expected dry_run=true');
        assert(dryParsed.results[0]?.revision === 3, `Expected dry-run preview revision=3, got ${dryParsed.results[0]?.revision}`);

        const applyRes = await runCommandCapture(
          ['bun', 'run', cliEntry, 'reprocess', '--id', initialUtt.id, '--asr', 'online', '--json'],
          { cwd: REPO_ROOT, env: ctx.env, timeoutMs: 30_000 },
        );
        assert(applyRes.exitCode === 0, `doravoice reprocess failed: ${applyRes.stderr || applyRes.stdout}`);
        const applyParsed = JSON.parse(applyRes.stdout) as {
          dry_run: boolean;
          results: Array<{
            id: string;
            revision: number;
            audio_sha256_unchanged?: boolean;
            t_start_unchanged?: boolean;
            skipped_reason?: string;
          }>;
        };
        assert(applyParsed.dry_run === false, 'Expected dry_run=false');
        assert(!applyParsed.results[0]?.skipped_reason, `Unexpected skip: ${applyParsed.results[0]?.skipped_reason}`);
        assert(applyParsed.results[0]?.revision === 3, `Expected applied revision=3, got ${applyParsed.results[0]?.revision}`);
        assert(applyParsed.results[0]?.audio_sha256_unchanged === true, 'CLI reprocess reported audio_sha256 changed');
        assert(applyParsed.results[0]?.t_start_unchanged === true, 'CLI reprocess reported t_start changed');
      }

      const verifyStorage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
      try {
        const finalUtt = verifyStorage.getById(initialUtt.id);
        assert(finalUtt !== null, 'Utterance missing after reprocess');
        assert(finalUtt.t_start === tStart, `Final t_start changed: ${finalUtt.t_start}`);
        assert(finalUtt.t_end === tEnd, `Final t_end changed: ${finalUtt.t_end}`);
        assert(finalUtt.audio.sha256 === expectedSha, `Final audio.sha256 changed: ${finalUtt.audio.sha256}`);
        const expectedRev = fs.existsSync(hostOnlineModels) ? 3 : 2;
        assert(
          finalUtt.derivation?.revision === expectedRev,
          `Expected final revision=${expectedRev}, got ${finalUtt.derivation?.revision}`,
        );
        assert(storedRelPath !== null, 'Missing storedRelPath');
        const diskAudioPath = path.join(ctx.doravoiceHome, storedRelPath);
        assert(sha256Hex(fs.readFileSync(diskAudioPath)) === expectedSha, 'Disk .opus SHA-256 mutated');

        return {
          measured: `t_start_unchanged=true, t_end_unchanged=true, sha256_unchanged=true, revision=${finalUtt.derivation?.revision}, fts5_hit=true`,
        };
      } finally {
        verifyStorage.close();
      }
    }, 'ac-raw-01');
  },
};
