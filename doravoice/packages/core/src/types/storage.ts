import type {
  UtteranceDevice,
  UtteranceDeviceKind,
  UtteranceOutputAction,
  UtteranceScene,
} from './utterance.ts';

export interface LexiconEntry {
  term: string;
  freq: number;
  sources: Array<'natural' | 'correction' | 'manual'>;
  homophones: string[]; // wrong/homophone variants mapped to `term`
  last_seen: string;
}

export interface LexiconFile {
  schema: 'doravoice-lexicon/v1';
  updated_at: string;
  entries: Record<string, LexiconEntry>;
}

export interface StatsLedger {
  schema: 'doravoice-stats/v1';
  updated_at: string;
  last_utterance: {
    id: string;
    clean_chars: number;
    verbatim_chars: number;
    duration_ms: number;
    t_end: string;
  } | null;
  today: {
    date_utc: string; // YYYY-MM-DD
    utterances: number;
    clean_chars: number;
    verbatim_chars: number;
    duration_ms: number;
  };
  lifetime: {
    utterances: number;
    clean_chars: number;
    verbatim_chars: number;
    duration_ms: number;
  };
}

export interface IngestRequest {
  client_utterance_id: string; // Idempotency key (AC-WEB-04)
  t_start: string;
  t_end?: string;
  device: UtteranceDevice;
  scene?: Partial<UtteranceScene>;
  output_action?: UtteranceOutputAction;
  audio_format: 'ogg_opus' | 'webm_opus' | 'wav' | 'pcm_s16le' | 'm4a' | 'mp4';
  sample_rate?: number;
  audio_bytes: Uint8Array;
  desktop_is_active?: boolean;
  is_secure_input?: boolean;
}

export interface SearchOptions {
  query: string;
  since?: string; // '24h' | '7d' | '30d' | 'all' or ISO duration
  device?: UtteranceDeviceKind;
  app_id?: string;
  limit?: number;
}

export interface WindowOptions {
  around?: string; // ISO-8601
  radius_seconds?: number; // default 30
  from?: string;
  to?: string;
  limit?: number;
}

export interface ExportOptions {
  format: 'md' | 'jsonl' | 'csv';
  since?: string;
  from?: string;
  to?: string;
  device?: UtteranceDeviceKind;
  app_id?: string;
  query?: string;
  out_path?: string;
}

export interface GitHubConfig {
  enabled: boolean;
  owner: string;
  repo: string;
  branch: string; // default 'main'
  retention_days: number; // default 7, range 3..30
  api_base_url?: string; // for mock/enterprise tests
}

export interface SyncResult {
  synced_dates: string[];
  uploaded_utterances: number;
  uploaded_audio_assets: number;
  verified_sha256_count: number;
  errors: string[];
}

export interface EvictionResult {
  scanned_count: number;
  evicted_count: number;
  retained_unverified_count: number;
  freed_bytes: number;
  local_dir_bytes: number;
}

export interface SkillHostDefinition {
  id: string;
  display_name: string;
  anchor_rel_path: string;
  skills_root_rel_path: string;
}

export type SkillSyncAction =
  | 'created'
  | 'updated'
  | 'up_to_date'
  | 'skipped_user_owned'
  | 'removed'
  | 'missing'
  | 'failed';

export interface SkillTargetResult {
  host_id: string;
  display_name: string;
  skill_file_path: string;
  action: SkillSyncAction;
  version?: string;
  reason?: string;
}

export type SkillSymlinkState =
  | 'linked'
  | 'up_to_date'
  | 'removed'
  | 'conflict'
  | 'missing'
  | 'skipped'
  | 'failed';

export interface SkillSyncReport {
  eligible: boolean;
  skip_reason?: string;
  version: string;
  cli_path: string;
  targets: SkillTargetResult[];
  symlink_path: string;
  symlink_state: SkillSymlinkState;
  cli_symlink_conflict: boolean;
}
