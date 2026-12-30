import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import type { SqliteAdapter } from '../types/sqlite.ts';
import type {
  DoraVoiceUtterance,
  ExportOptions,
  LexiconEntry,
  LexiconFile,
  SearchOptions,
  StatsLedger,
  StorageEngine,
  UtteranceAudioMeta,
  UtteranceCaptureProfile,
  UtteranceCues,
  UtteranceDerivation,
  UtteranceSegment,
  WindowOptions,
} from '../types/index.ts';
import {
  acquireProcessLockSafe,
  appendAtomicLinePOSIXSafe,
  ensurePrivateDirSafe,
  redactTextSafe,
  resolveDoraVoiceHomeSafe,
  writeAtomicPrivateFileSafe,
} from './privacyBridge.ts';
import { openSqliteAdapter } from './sqliteAdapter.ts';

function toUtcDate(iso: string): string {
  const ms = Date.parse(iso);
  const d = Number.isFinite(ms) ? new Date(ms) : new Date();
  return d.toISOString().slice(0, 10);
}

function toMs(iso: string, fallback = Date.now()): number {
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? ms : fallback;
}

function sanitizeUtterance(u: DoraVoiceUtterance): DoraVoiceUtterance {
  return {
    schema: 'doravoice-utterance/v1',
    id: u.id,
    t_start: u.t_start,
    t_end: u.t_end,
    ingested_at: u.ingested_at,
    duration_ms: u.duration_ms,
    device: {
      kind: u.device.kind,
      model: u.device.model,
      ...(u.device.device_id !== undefined ? { device_id: u.device.device_id } : {}),
    },
    output_action: u.output_action,
    scene: {
      state: u.scene.state,
      app_id: u.scene.app_id,
      app_name: u.scene.app_name,
      window_title: u.scene.window_title,
    },
    verbatim_raw: u.verbatim_raw,
    clean_text: u.clean_text,
    removed_fillers: [...u.removed_fillers],
    cues: {
      self_corrected: u.cues.self_corrected,
      max_pause_ms: u.cues.max_pause_ms,
    },
    segments: u.segments.map((s) => ({
      t0_ms: s.t0_ms,
      t1_ms: s.t1_ms,
      t_abs_start: s.t_abs_start,
      t_abs_end: s.t_abs_end,
      raw: s.raw,
      clean: s.clean,
    })),
    counts: {
      verbatim_chars: u.counts.verbatim_chars,
      clean_chars: u.counts.clean_chars,
    },
    audio: {
      tier: u.audio.tier,
      local_rel_path: u.audio.local_rel_path,
      sha256: u.audio.sha256,
      bytes: u.audio.bytes,
      github_release_tag: u.audio.github_release_tag,
      github_asset_id: u.audio.github_asset_id,
      ...(u.audio.capture_profile !== undefined ? { capture_profile: { ...u.audio.capture_profile } } : {}),
    },
    ...(u.derivation !== undefined ? { derivation: { ...u.derivation } } : {}),
    redacted_count: u.redacted_count ?? 0,
  };
}

function parseSinceToMs(since: string | undefined, nowMs = Date.now()): number | null {
  if (!since) return null;
  const s = since.trim().toLowerCase();
  if (!s || s === 'all') return null;

  const relMatch = /^(\d+)\s*(s|m|h|d|w)$/.exec(s);
  if (relMatch) {
    const val = Number(relMatch[1]);
    const unit = relMatch[2]!;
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
    return nowMs - val * mult;
  }

  const isoDurMatch = /^p(?:(\d+)d)?(?:t(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?)?$/.exec(s);
  if (isoDurMatch && (isoDurMatch[1] || isoDurMatch[2] || isoDurMatch[3] || isoDurMatch[4])) {
    const days = Number(isoDurMatch[1] ?? 0);
    const hours = Number(isoDurMatch[2] ?? 0);
    const mins = Number(isoDurMatch[3] ?? 0);
    const secs = Number(isoDurMatch[4] ?? 0);
    return nowMs - (((days * 24 + hours) * 60 + mins) * 60 + secs) * 1000;
  }

  const parsed = Date.parse(since);
  return Number.isFinite(parsed) ? parsed : null;
}

function csvEscape(value: string | number): string {
  const s = String(value);
  if (s.includes('"') || s.includes(',') || s.includes('\n') || s.includes('\r')) {
    return `"${s.replaceAll('"', '""')}"`;
  }
  return s;
}

function collectJsonlFiles(dir: string, out: string[]): void {
  if (!fs.existsSync(dir)) return;
  const entries = fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name));
  for (const ent of entries) {
    const full = path.join(dir, ent.name);
    if (ent.isDirectory()) {
      collectJsonlFiles(full, out);
    } else if (ent.isFile() && ent.name.endsWith('.jsonl')) {
      out.push(full);
    }
  }
}

function isValidLexiconTerm(term: string): boolean {
  const trimmed = term.trim();
  if (trimmed.length < 2) return false;
  return /\p{L}/u.test(trimmed);
}

interface SegmentedWord {
  segment: string;
  index: number;
}

export class LocalStorageEngine implements StorageEngine {
  private readonly homeDir: string;
  private readonly db: SqliteAdapter;
  private readonly lockPath: string;
  private readonly statsPath: string;
  private readonly lexiconPath: string;
  private readonly handoffLatestPath: string;
  private readonly wordSegmenter: Intl.Segmenter;

  constructor(opts?: { homeDir?: string }) {
    this.homeDir = resolveDoraVoiceHomeSafe(opts?.homeDir);
    ensurePrivateDirSafe(this.homeDir);
    ensurePrivateDirSafe(path.join(this.homeDir, 'utterances'));
    ensurePrivateDirSafe(path.join(this.homeDir, 'hot-audio'));
    ensurePrivateDirSafe(path.join(this.homeDir, 'handoff'));

    this.lockPath = path.join(this.homeDir, '.meta.lock');
    this.statsPath = path.join(this.homeDir, 'stats.json');
    this.lexiconPath = path.join(this.homeDir, 'lexicon.json');
    this.handoffLatestPath = path.join(this.homeDir, 'handoff', 'latest.json');
    this.db = openSqliteAdapter(path.join(this.homeDir, 'index.sqlite'));
    this.wordSegmenter = new Intl.Segmenter('zh-CN', { granularity: 'word' });
  }

  private getJsonlPathForDate(dateUtc: string): string {
    const year = dateUtc.slice(0, 4);
    const month = dateUtc.slice(5, 7);
    return path.join(this.homeDir, 'utterances', year, month, `${dateUtc}.jsonl`);
  }

  private insertRowIntoDb(stored: DoraVoiceUtterance, clientUtteranceId?: string): void {
    const rawJson = JSON.stringify(stored);
    const tStartMs = toMs(stored.t_start);
    const tEndMs = toMs(stored.t_end, tStartMs);

    const ftsClean = redactTextSafe(stored.clean_text).redacted;
    const ftsRaw = redactTextSafe(stored.verbatim_raw).redacted;
    const ftsAppName = redactTextSafe(stored.scene.app_name).redacted;
    const ftsTitle = redactTextSafe(stored.scene.window_title).redacted;

    this.db
      .prepare(
        `INSERT INTO utterances (
          id, schema, t_start, t_end, ingested_at,
          t_start_ms, t_end_ms, duration_ms,
          device_kind, device_model, output_action,
          scene_state, app_id, app_name, window_title,
          verbatim_raw, clean_text, removed_fillers_json,
          self_corrected, max_pause_ms, segments_json,
          verbatim_chars, clean_chars,
          audio_tier, audio_local_rel_path, audio_sha256, audio_bytes,
          audio_github_release_tag, audio_github_asset_id,
          redacted_count, client_utterance_id, raw_json
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        stored.id,
        stored.schema,
        stored.t_start,
        stored.t_end,
        stored.ingested_at,
        tStartMs,
        tEndMs,
        stored.duration_ms,
        stored.device.kind,
        stored.device.model,
        stored.output_action,
        stored.scene.state,
        stored.scene.app_id,
        stored.scene.app_name,
        stored.scene.window_title,
        stored.verbatim_raw,
        stored.clean_text,
        JSON.stringify(stored.removed_fillers),
        stored.cues.self_corrected ? 1 : 0,
        stored.cues.max_pause_ms,
        JSON.stringify(stored.segments),
        stored.counts.verbatim_chars,
        stored.counts.clean_chars,
        stored.audio.tier,
        stored.audio.local_rel_path,
        stored.audio.sha256,
        stored.audio.bytes,
        stored.audio.github_release_tag,
        stored.audio.github_asset_id,
        stored.redacted_count,
        clientUtteranceId ?? null,
        rawJson,
      );

    this.db
      .prepare(
        `INSERT INTO utterances_fts (id, clean_text, verbatim_raw, app_name, window_title)
         VALUES (?, ?, ?, ?, ?)`,
      )
      .run(stored.id, ftsClean, ftsRaw, ftsAppName, ftsTitle);
  }

  private computeStatsFromDb(now = new Date()): StatsLedger {
    const todayUtc = now.toISOString().slice(0, 10);
    const todayStartMs = Date.parse(`${todayUtc}T00:00:00.000Z`);
    const todayEndMs = todayStartMs + 86_400_000;

    const lastRow = this.db
      .prepare(
        `SELECT id, clean_chars, verbatim_chars, duration_ms, t_end
         FROM utterances
         ORDER BY t_end_ms DESC, t_start_ms DESC, rowid DESC
         LIMIT 1`,
      )
      .get<{
        id: string;
        clean_chars: number;
        verbatim_chars: number;
        duration_ms: number;
        t_end: string;
      }>();

    const todayAgg = this.db
      .prepare(
        `SELECT
           COUNT(*) AS utterances,
           COALESCE(SUM(clean_chars), 0) AS clean_chars,
           COALESCE(SUM(verbatim_chars), 0) AS verbatim_chars,
           COALESCE(SUM(duration_ms), 0) AS duration_ms
         FROM utterances
         WHERE t_start_ms >= ? AND t_start_ms < ?`,
      )
      .get<{
        utterances: number;
        clean_chars: number;
        verbatim_chars: number;
        duration_ms: number;
      }>(todayStartMs, todayEndMs);

    const lifetimeAgg = this.db
      .prepare(
        `SELECT
           COUNT(*) AS utterances,
           COALESCE(SUM(clean_chars), 0) AS clean_chars,
           COALESCE(SUM(verbatim_chars), 0) AS verbatim_chars,
           COALESCE(SUM(duration_ms), 0) AS duration_ms
         FROM utterances`,
      )
      .get<{
        utterances: number;
        clean_chars: number;
        verbatim_chars: number;
        duration_ms: number;
      }>();

    return {
      schema: 'doravoice-stats/v1',
      updated_at: now.toISOString(),
      last_utterance: lastRow
        ? {
            id: lastRow.id,
            clean_chars: Number(lastRow.clean_chars),
            verbatim_chars: Number(lastRow.verbatim_chars),
            duration_ms: Number(lastRow.duration_ms),
            t_end: lastRow.t_end,
          }
        : null,
      today: {
        date_utc: todayUtc,
        utterances: Number(todayAgg?.utterances ?? 0),
        clean_chars: Number(todayAgg?.clean_chars ?? 0),
        verbatim_chars: Number(todayAgg?.verbatim_chars ?? 0),
        duration_ms: Number(todayAgg?.duration_ms ?? 0),
      },
      lifetime: {
        utterances: Number(lifetimeAgg?.utterances ?? 0),
        clean_chars: Number(lifetimeAgg?.clean_chars ?? 0),
        verbatim_chars: Number(lifetimeAgg?.verbatim_chars ?? 0),
        duration_ms: Number(lifetimeAgg?.duration_ms ?? 0),
      },
    };
  }

  private writeStatsLocked(now = new Date()): StatsLedger {
    const ledger = this.computeStatsFromDb(now);
    writeAtomicPrivateFileSafe(this.statsPath, JSON.stringify(ledger, null, 2));
    return ledger;
  }

  async insertUtterance(
    utterance: DoraVoiceUtterance,
    audioOggOpus?: Uint8Array,
    clientUtteranceId?: string,
  ): Promise<{ inserted: boolean; utterance: DoraVoiceUtterance }> {
    const release = acquireProcessLockSafe(this.lockPath);
    try {
      if (clientUtteranceId) {
        const existingByClient = this.db
          .prepare('SELECT raw_json FROM utterances WHERE client_utterance_id = ?')
          .get<{ raw_json: string }>(clientUtteranceId);
        if (existingByClient) {
          return {
            inserted: false,
            utterance: JSON.parse(existingByClient.raw_json) as DoraVoiceUtterance,
          };
        }
      }

      const existingById = this.db
        .prepare('SELECT raw_json FROM utterances WHERE id = ?')
        .get<{ raw_json: string }>(utterance.id);
      if (existingById) {
        return {
          inserted: false,
          utterance: JSON.parse(existingById.raw_json) as DoraVoiceUtterance,
        };
      }

      const stored = sanitizeUtterance(utterance);
      const dateUtc = toUtcDate(stored.t_start);

      if (audioOggOpus && audioOggOpus.byteLength > 0) {
        const sha256 = crypto.createHash('sha256').update(audioOggOpus).digest('hex');
        const relPath = path.posix.join('hot-audio', dateUtc, `${stored.id}.opus`);
        const absAudioPath = path.join(this.homeDir, relPath);
        writeAtomicPrivateFileSafe(absAudioPath, audioOggOpus);
        const audioMeta: UtteranceAudioMeta = {
          tier: 'hot_local',
          local_rel_path: relPath,
          sha256,
          bytes: audioOggOpus.byteLength,
          github_release_tag: stored.audio.github_release_tag ?? null,
          github_asset_id: stored.audio.github_asset_id ?? null,
          ...(stored.audio.capture_profile !== undefined
            ? { capture_profile: { ...stored.audio.capture_profile } }
            : {}),
        };
        stored.audio = audioMeta;
      }

      this.db.transaction(() => {
        this.insertRowIntoDb(stored, clientUtteranceId);
      });

      const jsonlPath = this.getJsonlPathForDate(dateUtc);
      appendAtomicLinePOSIXSafe(jsonlPath, JSON.stringify(stored));

      this.writeStatsLocked(new Date());
      writeAtomicPrivateFileSafe(
        this.handoffLatestPath,
        JSON.stringify(
          {
            schema: 'doravoice-handoff/v1',
            updated_at: new Date().toISOString(),
            utterance: stored,
          },
          null,
          2,
        ),
      );

      return { inserted: true, utterance: stored };
    } finally {
      release();
    }
  }

  getLatest(count = 10): DoraVoiceUtterance[] {
    const limit = Math.max(1, Math.min(1000, Math.floor(count)));
    const rows = this.db
      .prepare(
        `SELECT raw_json
         FROM utterances
         ORDER BY t_end_ms DESC, t_start_ms DESC, rowid DESC
         LIMIT ?`,
      )
      .all<{ raw_json: string }>(limit);
    return rows.map((r) => JSON.parse(r.raw_json) as DoraVoiceUtterance);
  }

  search(opts: SearchOptions): DoraVoiceUtterance[] {
    const q = (opts.query ?? '').trim();
    if (q.length === 0) return [];
    const limit = Math.max(1, Math.min(1000, Math.floor(opts.limit ?? 50)));
    const sinceMs = parseSinceToMs(opts.since);

    const conditions: string[] = [];
    const params: Array<string | number> = [];

    if (q.length >= 3) {
      const phrase = `"${q.replaceAll('"', '""')}"`;
      conditions.push('utterances_fts MATCH ?');
      params.push(phrase);
    } else {
      const escaped = q.replace(/[\\%_]/g, (m) => `\\${m}`);
      const pattern = `%${escaped}%`;
      conditions.push(
        "(f.clean_text LIKE ? ESCAPE '\\' OR f.verbatim_raw LIKE ? ESCAPE '\\' OR f.app_name LIKE ? ESCAPE '\\' OR f.window_title LIKE ? ESCAPE '\\')",
      );
      params.push(pattern, pattern, pattern, pattern);
    }

    if (sinceMs !== null) {
      conditions.push('u.t_start_ms >= ?');
      params.push(sinceMs);
    }
    if (opts.device) {
      conditions.push('u.device_kind = ?');
      params.push(opts.device);
    }
    if (opts.app_id) {
      conditions.push('u.app_id = ?');
      params.push(opts.app_id);
    }

    params.push(limit);

    const sql = `
      SELECT u.raw_json
      FROM utterances_fts f
      JOIN utterances u ON u.id = f.id
      WHERE ${conditions.join(' AND ')}
      ORDER BY u.t_start_ms DESC, u.rowid DESC
      LIMIT ?
    `;

    const rows = this.db.prepare(sql).all<{ raw_json: string }>(...params);
    return rows.map((r) => JSON.parse(r.raw_json) as DoraVoiceUtterance);
  }

  window(opts: WindowOptions): DoraVoiceUtterance[] {
    const limit = Math.max(1, Math.min(2000, Math.floor(opts.limit ?? 200)));
    let startBoundMs = 0;
    let endBoundMs = Number.MAX_SAFE_INTEGER;

    if (opts.around) {
      const centerMs = toMs(opts.around);
      const radiusMs = Math.max(0, (opts.radius_seconds ?? 30) * 1000);
      startBoundMs = centerMs - radiusMs;
      endBoundMs = centerMs + radiusMs;
    } else {
      if (opts.from) startBoundMs = toMs(opts.from, 0);
      if (opts.to) endBoundMs = toMs(opts.to, Number.MAX_SAFE_INTEGER);
    }

    const rows = this.db
      .prepare(
        `SELECT raw_json
         FROM utterances
         WHERE t_end_ms >= ? AND t_start_ms <= ?
         ORDER BY t_start_ms ASC, rowid ASC
         LIMIT ?`,
      )
      .all<{ raw_json: string }>(startBoundMs, endBoundMs, limit);
    return rows.map((r) => JSON.parse(r.raw_json) as DoraVoiceUtterance);
  }

  getById(id: string): DoraVoiceUtterance | null {
    const row = this.db
      .prepare('SELECT raw_json FROM utterances WHERE id = ?')
      .get<{ raw_json: string }>(id);
    return row ? (JSON.parse(row.raw_json) as DoraVoiceUtterance) : null;
  }

  getStats(): StatsLedger {
    const todayUtc = new Date().toISOString().slice(0, 10);
    if (fs.existsSync(this.statsPath)) {
      try {
        const parsed = JSON.parse(fs.readFileSync(this.statsPath, 'utf8')) as StatsLedger;
        if (parsed.schema === 'doravoice-stats/v1' && parsed.today?.date_utc === todayUtc) {
          return parsed;
        }
      } catch {
        // Fall through to recompute from SQLite
      }
    }
    return this.computeStatsFromDb(new Date());
  }

  private readLexiconUnlocked(): LexiconFile {
    if (fs.existsSync(this.lexiconPath)) {
      try {
        const parsed = JSON.parse(fs.readFileSync(this.lexiconPath, 'utf8')) as LexiconFile;
        if (parsed.schema === 'doravoice-lexicon/v1' && parsed.entries) {
          return parsed;
        }
      } catch {
        // Fallback to empty lexicon
      }
    }
    return {
      schema: 'doravoice-lexicon/v1',
      updated_at: '1970-01-01T00:00:00.000Z',
      entries: {},
    };
  }

  getLexicon(): LexiconFile {
    return this.readLexiconUnlocked();
  }

  private segmentWords(text: string): SegmentedWord[] {
    const words: SegmentedWord[] = [];
    for (const seg of this.wordSegmenter.segment(text)) {
      if (seg.isWordLike) {
        words.push({ segment: seg.segment, index: seg.index });
      }
    }
    return words;
  }

  private upsertLexiconEntry(
    entries: Record<string, LexiconEntry>,
    term: string,
    source: 'natural' | 'correction' | 'manual',
    nowIso: string,
    homophone?: string,
  ): void {
    const existing = entries[term];
    if (existing) {
      existing.freq += 1;
      existing.last_seen = nowIso;
      if (!existing.sources.includes(source)) {
        existing.sources.push(source);
      }
      if (homophone && homophone !== term && !existing.homophones.includes(homophone)) {
        existing.homophones.push(homophone);
      }
    } else {
      entries[term] = {
        term,
        freq: 1,
        sources: [source],
        homophones: homophone && homophone !== term ? [homophone] : [],
        last_seen: nowIso,
      };
    }
  }

  recordLexiconTerms(cleanText: string): LexiconFile {
    const release = acquireProcessLockSafe(this.lockPath);
    try {
      const lexicon = this.readLexiconUnlocked();
      const nowIso = new Date().toISOString();
      const words = this.segmentWords(cleanText);

      for (const w of words) {
        const term = w.segment.trim();
        if (!isValidLexiconTerm(term)) continue;
        this.upsertLexiconEntry(lexicon.entries, term, 'natural', nowIso);
      }

      lexicon.updated_at = nowIso;
      writeAtomicPrivateFileSafe(this.lexiconPath, JSON.stringify(lexicon, null, 2));
      return lexicon;
    } finally {
      release();
    }
  }

  recordLexiconCorrection(beforeText: string, afterText: string): LexiconFile {
    const release = acquireProcessLockSafe(this.lockPath);
    try {
      const lexicon = this.readLexiconUnlocked();
      const nowIso = new Date().toISOString();

      const beforeWords = this.segmentWords(beforeText);
      const afterWords = this.segmentWords(afterText);

      let prefix = 0;
      const minLen = Math.min(beforeWords.length, afterWords.length);
      while (prefix < minLen && beforeWords[prefix]!.segment === afterWords[prefix]!.segment) {
        prefix++;
      }

      let bEnd = beforeWords.length - 1;
      let aEnd = afterWords.length - 1;
      while (bEnd >= prefix && aEnd >= prefix && beforeWords[bEnd]!.segment === afterWords[aEnd]!.segment) {
        bEnd--;
        aEnd--;
      }

      const beforeDiff = beforeWords.slice(prefix, bEnd + 1);
      const afterDiff = afterWords.slice(prefix, aEnd + 1);

      if (afterDiff.length === 1) {
        const term = afterDiff[0]!.segment.trim();
        if (isValidLexiconTerm(term)) {
          let wrongVariant: string | undefined;
          if (beforeDiff.length > 0) {
            const first = beforeDiff[0]!;
            const last = beforeDiff[beforeDiff.length - 1]!;
            wrongVariant = beforeText.slice(first.index, last.index + last.segment.length).trim();
          }
          this.upsertLexiconEntry(lexicon.entries, term, 'correction', nowIso, wrongVariant);
        }
      } else if (afterDiff.length > 1 && beforeDiff.length === afterDiff.length) {
        for (let i = 0; i < afterDiff.length; i++) {
          const term = afterDiff[i]!.segment.trim();
          const wrong = beforeDiff[i]!.segment.trim();
          if (term !== wrong && isValidLexiconTerm(term)) {
            this.upsertLexiconEntry(lexicon.entries, term, 'correction', nowIso, wrong);
          }
        }
      } else {
        for (const w of afterDiff) {
          const term = w.segment.trim();
          if (isValidLexiconTerm(term)) {
            this.upsertLexiconEntry(lexicon.entries, term, 'correction', nowIso);
          }
        }
      }

      lexicon.updated_at = nowIso;
      writeAtomicPrivateFileSafe(this.lexiconPath, JSON.stringify(lexicon, null, 2));
      return lexicon;
    } finally {
      release();
    }
  }

  listPendingColdAudio(): DoraVoiceUtterance[] {
    const rows = this.db
      .prepare(
        `SELECT raw_json
         FROM utterances
         WHERE audio_bytes > 0
           AND audio_tier = 'hot_local'
           AND (audio_github_asset_id IS NULL OR audio_github_asset_id <= 0)
         ORDER BY t_start_ms ASC, rowid ASC`,
      )
      .all<{ raw_json: string }>();
    return rows.map((r) => JSON.parse(r.raw_json) as DoraVoiceUtterance);
  }

  listEvictableHotAudio(olderThanMs: number): DoraVoiceUtterance[] {
    const cutoffMs = Date.now() - olderThanMs;
    const rows = this.db
      .prepare(
        `SELECT raw_json
         FROM utterances
         WHERE audio_tier = 'hot_local'
           AND audio_local_rel_path IS NOT NULL
           AND t_start_ms <= ?
         ORDER BY t_start_ms ASC, rowid ASC`,
      )
      .all<{ raw_json: string }>(cutoffMs);
    return rows.map((r) => JSON.parse(r.raw_json) as DoraVoiceUtterance);
  }

  listUtterancesByDate(dateUtc: string): DoraVoiceUtterance[] {
    const startMs = Date.parse(`${dateUtc}T00:00:00.000Z`);
    if (!Number.isFinite(startMs)) return [];
    const endMs = startMs + 86_400_000;
    const rows = this.db
      .prepare(
        `SELECT raw_json
         FROM utterances
         WHERE t_start_ms >= ? AND t_start_ms < ?
         ORDER BY t_start_ms ASC, rowid ASC`,
      )
      .all<{ raw_json: string }>(startMs, endMs);
    return rows.map((r) => JSON.parse(r.raw_json) as DoraVoiceUtterance);
  }

  listDatesNeedingSync(): string[] {
    const rows = this.db
      .prepare(
        `SELECT DISTINCT substr(t_start, 1, 10) AS date_utc
         FROM utterances
         ORDER BY date_utc ASC`,
      )
      .all<{ date_utc: string }>();
    return rows.map((r) => r.date_utc).filter((d) => /^\d{4}-\d{2}-\d{2}$/.test(d));
  }

  private updateAudioState(
    id: string,
    updater: (u: DoraVoiceUtterance) => void,
  ): void {
    const release = acquireProcessLockSafe(this.lockPath);
    try {
      const row = this.db
        .prepare('SELECT raw_json FROM utterances WHERE id = ?')
        .get<{ raw_json: string }>(id);
      if (!row) return;

      const utt = JSON.parse(row.raw_json) as DoraVoiceUtterance;
      updater(utt);
      const updatedJson = JSON.stringify(utt);

      this.db.transaction(() => {
        this.db
          .prepare(
            `UPDATE utterances
             SET audio_tier = ?,
                 audio_local_rel_path = ?,
                 audio_github_release_tag = ?,
                 audio_github_asset_id = ?,
                 raw_json = ?
             WHERE id = ?`,
          )
          .run(
            utt.audio.tier,
            utt.audio.local_rel_path,
            utt.audio.github_release_tag,
            utt.audio.github_asset_id,
            updatedJson,
            id,
          );
      });

      const dateUtc = toUtcDate(utt.t_start);
      const jsonlPath = this.getJsonlPathForDate(dateUtc);
      if (fs.existsSync(jsonlPath)) {
        const lines = fs
          .readFileSync(jsonlPath, 'utf8')
          .split('\n')
          .filter((l) => l.trim().length > 0);
        let replaced = false;
        const nextLines = lines.map((line) => {
          try {
            const parsed = JSON.parse(line) as DoraVoiceUtterance;
            if (parsed.id === id) {
              replaced = true;
              return updatedJson;
            }
          } catch {
            // Preserve unreadable line
          }
          return line;
        });
        if (replaced) {
          writeAtomicPrivateFileSafe(jsonlPath, `${nextLines.join('\n')}\n`);
        }
      }
    } finally {
      release();
    }
  }

  markAudioColdArchived(id: string, releaseTag: string, assetId: number): void {
    this.updateAudioState(id, (utt) => {
      utt.audio.github_release_tag = releaseTag;
      utt.audio.github_asset_id = assetId;
      if (utt.audio.local_rel_path === null) {
        utt.audio.tier = 'cold_github';
      }
    });
  }

  markAudioEvicted(id: string): void {
    this.updateAudioState(id, (utt) => {
      utt.audio.tier = 'cold_github';
      utt.audio.local_rel_path = null;
    });
  }

  private rewriteJsonlRowLocked(dateUtc: string, id: string, updatedJson: string): void {
    const jsonlPath = this.getJsonlPathForDate(dateUtc);
    if (!fs.existsSync(jsonlPath)) return;
    const lines = fs
      .readFileSync(jsonlPath, 'utf8')
      .split('\n')
      .filter((l) => l.trim().length > 0);
    let replaced = false;
    const nextLines = lines.map((line) => {
      try {
        const parsed = JSON.parse(line) as DoraVoiceUtterance;
        if (parsed.id === id) {
          replaced = true;
          return updatedJson;
        }
      } catch {
        // Preserve unreadable line
      }
      return line;
    });
    if (replaced) {
      writeAtomicPrivateFileSafe(jsonlPath, `${nextLines.join('\n')}\n`);
    }
  }

  updateDerivedTranscript(
    id: string,
    patch: {
      verbatim_raw: string;
      clean_text: string;
      removed_fillers: string[];
      cues: UtteranceCues;
      segments: UtteranceSegment[];
      derivation: UtteranceDerivation;
    },
  ): DoraVoiceUtterance | null {
    const release = acquireProcessLockSafe(this.lockPath);
    try {
      const row = this.db
        .prepare('SELECT raw_json FROM utterances WHERE id = ?')
        .get<{ raw_json: string }>(id);
      if (!row) return null;

      const existing = JSON.parse(row.raw_json) as DoraVoiceUtterance;
      const verbatim_chars = Array.from(patch.verbatim_raw).length;
      const clean_chars = Array.from(patch.clean_text).length;
      const nextRevision =
        patch.derivation.revision > 0
          ? patch.derivation.revision
          : (existing.derivation?.revision ?? 1) + 1;

      const next: DoraVoiceUtterance = sanitizeUtterance({
        ...existing,
        // Immutable raw anchors preserved verbatim: id, schema, t_start, t_end,
        // ingested_at, duration_ms, device, output_action, scene, audio
        verbatim_raw: patch.verbatim_raw,
        clean_text: patch.clean_text,
        removed_fillers: [...patch.removed_fillers],
        cues: {
          self_corrected: patch.cues.self_corrected,
          max_pause_ms: Math.max(0, Math.round(patch.cues.max_pause_ms)),
        },
        segments: patch.segments.map((s) => ({ ...s })),
        counts: {
          verbatim_chars,
          clean_chars,
        },
        derivation: {
          asr_model: patch.derivation.asr_model,
          refine_model: patch.derivation.refine_model,
          derived_at: patch.derivation.derived_at || new Date().toISOString(),
          revision: nextRevision,
        },
      });

      const updatedJson = JSON.stringify(next);
      const ftsClean = redactTextSafe(next.clean_text).redacted;
      const ftsRaw = redactTextSafe(next.verbatim_raw).redacted;
      const ftsAppName = redactTextSafe(next.scene.app_name).redacted;
      const ftsTitle = redactTextSafe(next.scene.window_title).redacted;

      this.db.transaction(() => {
        this.db
          .prepare(
            `UPDATE utterances
             SET verbatim_raw = ?,
                 clean_text = ?,
                 removed_fillers_json = ?,
                 self_corrected = ?,
                 max_pause_ms = ?,
                 segments_json = ?,
                 verbatim_chars = ?,
                 clean_chars = ?,
                 raw_json = ?
             WHERE id = ?`,
          )
          .run(
            next.verbatim_raw,
            next.clean_text,
            JSON.stringify(next.removed_fillers),
            next.cues.self_corrected ? 1 : 0,
            next.cues.max_pause_ms,
            JSON.stringify(next.segments),
            next.counts.verbatim_chars,
            next.counts.clean_chars,
            updatedJson,
            id,
          );
        this.db.prepare('DELETE FROM utterances_fts WHERE id = ?').run(id);
        this.db
          .prepare(
            `INSERT INTO utterances_fts (id, clean_text, verbatim_raw, app_name, window_title)
             VALUES (?, ?, ?, ?, ?)`,
          )
          .run(id, ftsClean, ftsRaw, ftsAppName, ftsTitle);
      });

      this.rewriteJsonlRowLocked(toUtcDate(next.t_start), id, updatedJson);
      this.writeStatsLocked(new Date());

      if (fs.existsSync(this.handoffLatestPath)) {
        try {
          const latestObj = JSON.parse(fs.readFileSync(this.handoffLatestPath, 'utf8')) as {
            utterance?: { id?: string };
          };
          if (latestObj.utterance?.id === id) {
            writeAtomicPrivateFileSafe(
              this.handoffLatestPath,
              JSON.stringify(
                {
                  schema: 'doravoice-handoff/v1',
                  updated_at: new Date().toISOString(),
                  utterance: next,
                },
                null,
                2,
              ),
            );
          }
        } catch {
          // Ignore malformed handoff snapshot
        }
      }

      return next;
    } finally {
      release();
    }
  }

  replaceHotAudio(
    id: string,
    audioOggOpus: Uint8Array,
    captureProfile?: UtteranceCaptureProfile,
  ): DoraVoiceUtterance | null {
    if (audioOggOpus.byteLength === 0) return null;
    const release = acquireProcessLockSafe(this.lockPath);
    try {
      const row = this.db
        .prepare('SELECT raw_json FROM utterances WHERE id = ?')
        .get<{ raw_json: string }>(id);
      if (!row) return null;

      const existing = JSON.parse(row.raw_json) as DoraVoiceUtterance;
      const dateUtc = toUtcDate(existing.t_start);
      const relPath = path.posix.join('hot-audio', dateUtc, `${existing.id}.opus`);
      const absAudioPath = path.join(this.homeDir, relPath);
      writeAtomicPrivateFileSafe(absAudioPath, audioOggOpus);

      const sha256 = crypto.createHash('sha256').update(audioOggOpus).digest('hex');
      const next: DoraVoiceUtterance = sanitizeUtterance({
        ...existing,
        audio: {
          tier: 'hot_local',
          local_rel_path: relPath,
          sha256,
          bytes: audioOggOpus.byteLength,
          github_release_tag: null,
          github_asset_id: null,
          ...(captureProfile !== undefined
            ? { capture_profile: { ...captureProfile } }
            : existing.audio.capture_profile !== undefined
              ? { capture_profile: { ...existing.audio.capture_profile } }
              : {}),
        },
      });
      const updatedJson = JSON.stringify(next);

      this.db.transaction(() => {
        this.db
          .prepare(
            `UPDATE utterances
             SET audio_tier = ?,
                 audio_local_rel_path = ?,
                 audio_sha256 = ?,
                 audio_bytes = ?,
                 audio_github_release_tag = ?,
                 audio_github_asset_id = ?,
                 raw_json = ?
             WHERE id = ?`,
          )
          .run(
            next.audio.tier,
            next.audio.local_rel_path,
            next.audio.sha256,
            next.audio.bytes,
            next.audio.github_release_tag,
            next.audio.github_asset_id,
            updatedJson,
            id,
          );
      });

      this.rewriteJsonlRowLocked(dateUtc, id, updatedJson);
      return next;
    } finally {
      release();
    }
  }

  async rebuildIndexFromDisk(): Promise<{ rebuilt_count: number; duration_ms: number }> {
    const startMs = Date.now();
    const utterancesDir = path.join(this.homeDir, 'utterances');
    const jsonlFiles: string[] = [];
    collectJsonlFiles(utterancesDir, jsonlFiles);

    const byId = new Map<string, DoraVoiceUtterance>();
    for (const filePath of jsonlFiles) {
      const content = fs.readFileSync(filePath, 'utf8');
      const lines = content.split('\n');
      for (let i = 0; i < lines.length; i++) {
        const line = lines[i]!.trim();
        if (line.length === 0) continue;
        const parsed = sanitizeUtterance(JSON.parse(line) as DoraVoiceUtterance);
        byId.set(parsed.id, parsed);
      }
    }

    const release = acquireProcessLockSafe(this.lockPath);
    try {
      this.db.transaction(() => {
        this.db.exec('DELETE FROM utterances_fts;');
        this.db.exec('DELETE FROM utterances;');

        const insertMain = this.db.prepare(
          `INSERT INTO utterances (
            id, schema, t_start, t_end, ingested_at,
            t_start_ms, t_end_ms, duration_ms,
            device_kind, device_model, output_action,
            scene_state, app_id, app_name, window_title,
            verbatim_raw, clean_text, removed_fillers_json,
            self_corrected, max_pause_ms, segments_json,
            verbatim_chars, clean_chars,
            audio_tier, audio_local_rel_path, audio_sha256, audio_bytes,
            audio_github_release_tag, audio_github_asset_id,
            redacted_count, client_utterance_id, raw_json
          ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
        );

        const insertFts = this.db.prepare(
          `INSERT INTO utterances_fts (id, clean_text, verbatim_raw, app_name, window_title)
           VALUES (?, ?, ?, ?, ?)`,
        );

        for (const stored of byId.values()) {
          const rawJson = JSON.stringify(stored);
          const tStartMs = toMs(stored.t_start);
          const tEndMs = toMs(stored.t_end, tStartMs);

          const ftsClean = redactTextSafe(stored.clean_text).redacted;
          const ftsRaw = redactTextSafe(stored.verbatim_raw).redacted;
          const ftsAppName = redactTextSafe(stored.scene.app_name).redacted;
          const ftsTitle = redactTextSafe(stored.scene.window_title).redacted;

          insertMain.run(
            stored.id,
            stored.schema,
            stored.t_start,
            stored.t_end,
            stored.ingested_at,
            tStartMs,
            tEndMs,
            stored.duration_ms,
            stored.device.kind,
            stored.device.model,
            stored.output_action,
            stored.scene.state,
            stored.scene.app_id,
            stored.scene.app_name,
            stored.scene.window_title,
            stored.verbatim_raw,
            stored.clean_text,
            JSON.stringify(stored.removed_fillers),
            stored.cues.self_corrected ? 1 : 0,
            stored.cues.max_pause_ms,
            JSON.stringify(stored.segments),
            stored.counts.verbatim_chars,
            stored.counts.clean_chars,
            stored.audio.tier,
            stored.audio.local_rel_path,
            stored.audio.sha256,
            stored.audio.bytes,
            stored.audio.github_release_tag,
            stored.audio.github_asset_id,
            stored.redacted_count,
            null,
            rawJson,
          );

          insertFts.run(stored.id, ftsClean, ftsRaw, ftsAppName, ftsTitle);
        }
      });

      this.writeStatsLocked(new Date());
    } finally {
      release();
    }

    return {
      rebuilt_count: byId.size,
      duration_ms: Date.now() - startMs,
    };
  }

  exportUtterances(opts: ExportOptions): string {
    let rows: DoraVoiceUtterance[];
    const sinceMs = parseSinceToMs(opts.since);
    const fromMs = opts.from ? toMs(opts.from, 0) : null;
    const toBoundMs = opts.to ? toMs(opts.to, Number.MAX_SAFE_INTEGER) : null;

    if (opts.query && opts.query.trim().length > 0) {
      rows = this.search({
        query: opts.query,
        since: opts.since,
        device: opts.device,
        app_id: opts.app_id,
        limit: 1000,
      }).filter((u) => {
        const ms = toMs(u.t_start);
        if (fromMs !== null && ms < fromMs) return false;
        if (toBoundMs !== null && ms > toBoundMs) return false;
        return true;
      });
    } else {
      const conds: string[] = [];
      const params: Array<string | number> = [];

      const lowerMs = Math.max(sinceMs ?? 0, fromMs ?? 0);
      if (sinceMs !== null || fromMs !== null) {
        conds.push('t_start_ms >= ?');
        params.push(lowerMs);
      }
      if (toBoundMs !== null) {
        conds.push('t_start_ms <= ?');
        params.push(toBoundMs);
      }
      if (opts.device) {
        conds.push('device_kind = ?');
        params.push(opts.device);
      }
      if (opts.app_id) {
        conds.push('app_id = ?');
        params.push(opts.app_id);
      }

      const whereSql = conds.length > 0 ? `WHERE ${conds.join(' AND ')}` : '';
      const dbRows = this.db
        .prepare(`SELECT raw_json FROM utterances ${whereSql} ORDER BY t_start_ms ASC, rowid ASC`)
        .all<{ raw_json: string }>(...params);
      rows = dbRows.map((r) => JSON.parse(r.raw_json) as DoraVoiceUtterance);
    }

    let output = '';
    if (opts.format === 'jsonl') {
      output = rows.length > 0 ? `${rows.map((u) => JSON.stringify(u)).join('\n')}\n` : '';
    } else if (opts.format === 'csv') {
      const header = [
        'id',
        't_start',
        't_end',
        'duration_ms',
        'device_kind',
        'device_model',
        'output_action',
        'scene_state',
        'app_id',
        'app_name',
        'window_title',
        'clean_text',
        'verbatim_raw',
        'clean_chars',
        'verbatim_chars',
        'audio_tier',
      ].join(',');
      const lines = [header];
      for (const u of rows) {
        lines.push(
          [
            csvEscape(u.id),
            csvEscape(u.t_start),
            csvEscape(u.t_end),
            csvEscape(u.duration_ms),
            csvEscape(u.device.kind),
            csvEscape(u.device.model),
            csvEscape(u.output_action),
            csvEscape(u.scene.state),
            csvEscape(u.scene.app_id),
            csvEscape(u.scene.app_name),
            csvEscape(u.scene.window_title),
            csvEscape(u.clean_text),
            csvEscape(u.verbatim_raw),
            csvEscape(u.counts.clean_chars),
            csvEscape(u.counts.verbatim_chars),
            csvEscape(u.audio.tier),
          ].join(','),
        );
      }
      output = `${lines.join('\n')}\n`;
    } else {
      const lines: string[] = ['# DoraVoice Utterances Export', ''];
      for (const u of rows) {
        const sceneLabel = u.scene.app_name || u.scene.state;
        lines.push(`## ${u.t_start} · ${u.device.kind} · ${sceneLabel}`);
        lines.push('');
        lines.push(u.clean_text);
        lines.push('');
      }
      output = `${lines.join('\n')}\n`;
    }

    if (opts.out_path) {
      writeAtomicPrivateFileSafe(opts.out_path, output);
    }

    return output;
  }

  close(): void {
    this.db.close();
  }
}
