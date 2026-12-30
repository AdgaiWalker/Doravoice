import * as fs from 'node:fs';
import * as path from 'node:path';
import type { DoraVoiceUtterance } from '@doravoice/core/types';
import { LexiconHotwordBias, SherpaAsrProvider } from '@doravoice/core/asr';
import { resolveDoraVoiceHome } from '@doravoice/core/privacy';
import { DeterministicCleaner } from '@doravoice/core/refine';
import { LocalStorageEngine, decodeOggOpus } from '@doravoice/core/storage';

interface ReprocessRunnerArgs {
  targetId?: string;
  since?: string;
  all: boolean;
  asrMode: 'sensevoice' | 'online' | 'auto';
  dryRun: boolean;
}

function parseArgsJson(raw: string): ReprocessRunnerArgs {
  const parsed = JSON.parse(raw) as Partial<ReprocessRunnerArgs>;
  return {
    targetId: parsed.targetId,
    since: parsed.since,
    all: Boolean(parsed.all),
    asrMode:
      parsed.asrMode === 'online' || parsed.asrMode === 'auto' ? parsed.asrMode : 'sensevoice',
    dryRun: Boolean(parsed.dryRun),
  };
}

function parseSinceWindowMs(since: string): number | null {
  const rawSince = since.trim().toLowerCase();
  const rel = /^(\d+(?:\.\d+)?)\s*(s|m|h|d|w)$/.exec(rawSince);
  if (rel) {
    const val = Number(rel[1]);
    const unit = rel[2]!;
    const mult =
      unit === 's'
        ? 1000
        : unit === 'm'
          ? 60_000
          : unit === 'h'
            ? 3_600_000
            : unit === 'd'
              ? 86_400_000
              : 7 * 86_400_000;
    return Date.now() - val * mult;
  }
  const parsedTs = Date.parse(since);
  return Number.isFinite(parsedTs) ? parsedTs : null;
}

async function run(): Promise<void> {
  const argRaw = process.argv[2] ?? '{}';
  const opts = parseArgsJson(argRaw);
  const homeDir = resolveDoraVoiceHome();
  const storage = new LocalStorageEngine({ homeDir });
  const asr = new SherpaAsrProvider({ mode: opts.asrMode });

  try {
    let targets: DoraVoiceUtterance[] = [];
    if (opts.targetId) {
      const single = storage.getById(opts.targetId);
      if (!single) {
        process.stderr.write(`error: utterance '${opts.targetId}' not found\n`);
        process.exit(1);
      }
      targets = [single];
    } else if (opts.all) {
      targets = storage.getLatest(1000);
    } else {
      const fromMs = parseSinceWindowMs(opts.since ?? '7d');
      if (fromMs === null) {
        process.stderr.write(
          `error: invalid --since value '${opts.since}' (expected e.g. 24h, 7d, 30d, or ISO timestamp)\n`,
        );
        process.exit(2);
      }
      targets = storage.window({
        from: new Date(fromMs).toISOString(),
        to: new Date().toISOString(),
        limit: 1000,
      });
    }

    await asr.init();
    const asrModelId = asr.getModelId();
    const lexiconEntries = Object.values(storage.getLexicon().entries);
    const bias = new LexiconHotwordBias(lexiconEntries);

    const results: Array<{
      id: string;
      before_raw: string;
      after_raw: string;
      before_clean: string;
      after_clean: string;
      asr_model: string;
      revision: number;
      dry_run: boolean;
      audio_sha256_unchanged: boolean;
      t_start_unchanged: boolean;
      skipped_reason?: string;
    }> = [];

    for (const u of targets) {
      if (u.audio.tier !== 'hot_local' || !u.audio.local_rel_path) {
        results.push({
          id: u.id,
          before_raw: u.verbatim_raw,
          after_raw: u.verbatim_raw,
          before_clean: u.clean_text,
          after_clean: u.clean_text,
          asr_model: asrModelId,
          revision: u.derivation?.revision ?? 1,
          dry_run: opts.dryRun,
          audio_sha256_unchanged: true,
          t_start_unchanged: true,
          skipped_reason: 'no_local_hot_audio',
        });
        continue;
      }

      const audioPath = path.resolve(homeDir, u.audio.local_rel_path);
      if (!fs.existsSync(audioPath)) {
        results.push({
          id: u.id,
          before_raw: u.verbatim_raw,
          after_raw: u.verbatim_raw,
          before_clean: u.clean_text,
          after_clean: u.clean_text,
          asr_model: asrModelId,
          revision: u.derivation?.revision ?? 1,
          dry_run: opts.dryRun,
          audio_sha256_unchanged: true,
          t_start_unchanged: true,
          skipped_reason: 'audio_file_missing',
        });
        continue;
      }

      const oggBytes = new Uint8Array(fs.readFileSync(audioPath));
      const decoded = await decodeOggOpus(oggBytes, { sampleRate: 16000 });
      const transcribed = await asr.transcribeOffline(decoded.pcm16, lexiconEntries);
      const afterRaw = bias.apply(transcribed).trim();
      const cleaned = DeterministicCleaner.clean(afterRaw);
      const nextRevision = (u.derivation?.revision ?? 1) + 1;

      if (!opts.dryRun) {
        const updated = storage.updateDerivedTranscript(u.id, {
          verbatim_raw: afterRaw,
          clean_text: cleaned.clean_text,
          removed_fillers: cleaned.removed_fillers,
          cues: {
            self_corrected: cleaned.self_corrected,
            max_pause_ms: u.cues.max_pause_ms,
          },
          segments: afterRaw
            ? [
                {
                  t0_ms: 0,
                  t1_ms: u.duration_ms,
                  t_abs_start: u.t_start,
                  t_abs_end: u.t_end,
                  raw: afterRaw,
                  clean: cleaned.clean_text,
                },
              ]
            : [],
          derivation: {
            asr_model: asrModelId,
            refine_model: 'deterministic',
            derived_at: new Date().toISOString(),
            revision: nextRevision,
          },
        });
        results.push({
          id: u.id,
          before_raw: u.verbatim_raw,
          after_raw: afterRaw,
          before_clean: u.clean_text,
          after_clean: cleaned.clean_text,
          asr_model: asrModelId,
          revision: updated?.derivation?.revision ?? nextRevision,
          dry_run: false,
          audio_sha256_unchanged: updated?.audio.sha256 === u.audio.sha256,
          t_start_unchanged: updated?.t_start === u.t_start,
        });
      } else {
        results.push({
          id: u.id,
          before_raw: u.verbatim_raw,
          after_raw: afterRaw,
          before_clean: u.clean_text,
          after_clean: cleaned.clean_text,
          asr_model: asrModelId,
          revision: nextRevision,
          dry_run: true,
          audio_sha256_unchanged: true,
          t_start_unchanged: true,
        });
      }
    }

    process.stdout.write(
      JSON.stringify({
        dry_run: opts.dryRun,
        asr_model: asrModelId,
        count: results.length,
        results,
      }),
    );
  } finally {
    await asr.dispose();
    storage.close();
  }
}

run().catch((err: unknown) => {
  process.stderr.write(`error: ${err instanceof Error ? err.message : String(err)}\n`);
  process.exit(1);
});
