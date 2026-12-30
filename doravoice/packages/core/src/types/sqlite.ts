export const SQLITE_PRAGMAS = [
  'PRAGMA busy_timeout = 5000;',
  'PRAGMA journal_mode = WAL;',
  'PRAGMA synchronous = NORMAL;',
] as const;

export const SQLITE_DDL = `
CREATE TABLE IF NOT EXISTS utterances (
  id TEXT PRIMARY KEY,
  schema TEXT NOT NULL,
  t_start TEXT NOT NULL,
  t_end TEXT NOT NULL,
  ingested_at TEXT NOT NULL,
  t_start_ms INTEGER NOT NULL,
  t_end_ms INTEGER NOT NULL,
  duration_ms INTEGER NOT NULL,
  device_kind TEXT NOT NULL,
  device_model TEXT NOT NULL,
  output_action TEXT NOT NULL,
  scene_state TEXT NOT NULL,
  app_id TEXT NOT NULL,
  app_name TEXT NOT NULL,
  window_title TEXT NOT NULL,
  verbatim_raw TEXT NOT NULL,
  clean_text TEXT NOT NULL,
  removed_fillers_json TEXT NOT NULL,
  self_corrected INTEGER NOT NULL,
  max_pause_ms INTEGER NOT NULL,
  segments_json TEXT NOT NULL,
  verbatim_chars INTEGER NOT NULL,
  clean_chars INTEGER NOT NULL,
  audio_tier TEXT NOT NULL,
  audio_local_rel_path TEXT,
  audio_sha256 TEXT NOT NULL,
  audio_bytes INTEGER NOT NULL,
  audio_github_release_tag TEXT,
  audio_github_asset_id INTEGER,
  redacted_count INTEGER NOT NULL DEFAULT 0,
  client_utterance_id TEXT UNIQUE,
  raw_json TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_utterances_window_scene
  ON utterances (t_start_ms, t_end_ms, device_kind, app_id);

CREATE INDEX IF NOT EXISTS idx_utterances_audio_tier
  ON utterances (audio_tier, t_start_ms);

CREATE VIRTUAL TABLE IF NOT EXISTS utterances_fts USING fts5(
  id UNINDEXED,
  clean_text,
  verbatim_raw,
  app_name,
  window_title,
  tokenize = 'trigram'
);
`.trim();

export type SqliteBindValue = string | number | bigint | Uint8Array | null;

export interface SqliteStatement {
  run(...params: SqliteBindValue[]): { changes?: number | bigint; lastInsertRowid?: number | bigint };
  get<T = Record<string, unknown>>(...params: SqliteBindValue[]): T | undefined;
  all<T = Record<string, unknown>>(...params: SqliteBindValue[]): T[];
}

export interface SqliteAdapter {
  exec(sql: string): void;
  prepare(sql: string): SqliteStatement;
  transaction<T>(fn: () => T): T;
  close(): void;
}
