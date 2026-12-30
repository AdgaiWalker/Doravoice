// Standalone DoraVoice TypeScript contracts mirroring @doravoice/core/types
// plus PRD v2.0 settings, style routing, memory store, and Tauri dual-mode bridge types.

export type UtteranceDeviceKind =
  | 'desktop_mac'
  | 'desktop_win'
  | 'desktop_linux'
  | 'desktop_web'
  | 'mobile_web'
  | 'external_ingest';

export interface UtteranceDevice {
  kind: UtteranceDeviceKind;
  model: string;
  device_id?: string;
}

export type UtteranceOutputAction =
  | 'pasted'
  | 'silent_archive'
  | 'fallback_toast'
  | 'archived_web'
  | 'ingested';

export type UtteranceSceneState =
  | 'active_window'
  | 'remote_mobile'
  | 'no_focus'
  | 'headless';

export interface UtteranceScene {
  state: UtteranceSceneState;
  app_id: string;
  app_name: string;
  window_title: string;
}

export interface UtteranceCues {
  self_corrected: boolean;
  max_pause_ms: number;
}

export interface UtteranceSegment {
  t0_ms: number;
  t1_ms: number;
  t_abs_start: string;
  t_abs_end: string;
  raw: string;
  clean: string;
}

export interface UtteranceCounts {
  verbatim_chars: number;
  clean_chars: number;
}

export interface UtteranceCaptureProfile {
  sample_rate: number;
  bitrate: number;
  application: 'voip' | 'audio';
  noise_suppression: boolean;
  auto_gain_control: boolean;
  echo_cancellation: boolean;
}

export interface UtteranceDerivation {
  asr_model: string;
  refine_model: string;
  derived_at: string;
  revision: number;
}

export type AudioTier = 'hot_local' | 'cold_github' | 'none';

export interface UtteranceAudioMeta {
  tier: AudioTier;
  local_rel_path: string | null;
  sha256: string;
  bytes: number;
  github_release_tag: string | null;
  github_asset_id: number | null;
  capture_profile?: UtteranceCaptureProfile;
}

export type StyleMode =
  | 'chat_casual'
  | 'agent_code'
  | 'document_formal'
  | 'raw_verbatim';

export type ReplacementKind = 'exact' | 'alias_contextual' | 'alias_direct';

export interface MemoryReplacement {
  from: string;
  to: string;
  kind: ReplacementKind;
}

export interface DoraVoiceUtterance {
  schema: 'doravoice-utterance/v1';
  id: string; // "utt_<12+ alnum>"
  t_start: string; // ISO-8601 UTC ms
  t_end: string; // ISO-8601 UTC ms
  ingested_at: string; // ISO-8601 UTC ms
  duration_ms: number;
  device: UtteranceDevice;
  output_action: UtteranceOutputAction;
  scene: UtteranceScene;
  verbatim_raw: string;
  clean_text: string;
  removed_fillers: string[];
  cues: UtteranceCues;
  segments: UtteranceSegment[];
  counts: UtteranceCounts;
  audio: UtteranceAudioMeta;
  derivation?: UtteranceDerivation;
  redacted_count: number;
  style_mode?: StyleMode;
  memory_replacements?: MemoryReplacement[];
  // FORBIDDEN: tags, summary, title MUST NOT be present
}

export interface LexiconEntry {
  term: string;
  freq: number;
  sources: Array<'natural' | 'correction' | 'manual'>;
  homophones: string[];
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
    date_utc: string;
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
  client_utterance_id: string;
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
  since?: string;
  device?: UtteranceDeviceKind;
  app_id?: string;
  limit?: number;
}

export interface WindowOptions {
  around?: string;
  radius_seconds?: number;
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
  branch: string;
  retention_days: number;
  api_base_url?: string;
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

export type WsClientFrame =
  | { type: 'auth'; token: string }
  | {
      type: 'start';
      utterance_id?: string;
      t_start?: string;
      sample_rate: 16000;
      channels: 1;
      device: UtteranceDevice;
      scene?: Partial<UtteranceScene>;
      mode?: 'ptt' | 'locked' | 'web';
      refine_mode?: 'local_only' | 'cloud_with_local_fallback';
    }
  | {
      type: 'audio_chunk';
      utterance_id?: string;
      seq: number;
      pcm_base64: string;
      rms_dbfs?: number;
      captured_at_ms?: number;
    }
  | { type: 'stop'; utterance_id?: string; t_end?: string; output_action?: UtteranceOutputAction }
  | { type: 'cancel'; utterance_id?: string; reason?: string }
  | { type: 'ping'; ts_ms: number };

export type WsServerFrame =
  | { type: 'auth_ok'; server_version: string; asr_ready: boolean }
  | { type: 'session_started'; utterance_id: string }
  | {
      type: 'provisional';
      utterance_id: string;
      seq: number;
      provisional_text: string;
      committed_prefix: string;
      emitted_at_ms: number;
    }
  | {
      type: 'committed';
      utterance_id: string;
      seq: number;
      committed_prefix: string;
      segment: UtteranceSegment;
      removed_fillers: string[];
      degraded_to_local: boolean;
      emitted_at_ms: number;
    }
  | {
      type: 'final';
      utterance: DoraVoiceUtterance;
      stats: StatsLedger;
      degraded_to_local: boolean;
      emitted_at_ms: number;
    }
  | { type: 'cancelled'; utterance_id: string }
  | { type: 'stats_update'; stats: StatsLedger }
  | { type: 'pong'; ts_ms: number; server_ts_ms: number }
  | { type: 'error'; code: string; message: string; fatal: boolean; utterance_id?: string };

export interface DeicticCalloutFocus {
  step: number;
  target_text: string;
}

export interface DeicticFocusResult {
  emphasized_text: string[];
  typed_notes: string[];
  callouts: DeicticCalloutFocus[];
  gesture_kinds: string[];
  surrounding_text: string;
}

export interface PersonalContextScene {
  app_id: string;
  app_name: string;
  window_title?: string | null;
}

export interface PersonalContextHabit {
  tool: string;
  color: string;
  overrode_preset: boolean;
}

export interface PersonalContextEvent {
  schema: 'personal-context/v1';
  id: string;
  t_start: string;
  t_end: string;
  modality: 'speech' | 'visual_focus' | string;
  producer: 'doravoice' | string;
  scene: PersonalContextScene;
  intent: 'speech.dictate' | string;
  focus: DeicticFocusResult;
  habit?: PersonalContextHabit;
  redacted_count: number;
  artifact_ref?: string;
}

// --- PRD v2.0 Settings, Styles, Memory & Desktop Bridge Contracts ---

export type AsrEngineMode = 'qwen3_local' | 'dashscope_qwen31' | 'sherpa_onnx';

export interface AsrSettingsResponse {
  active_mode: AsrEngineMode | string;
  dashscope_configured: boolean;
  local_model_ready?: boolean;
  cpu_only?: boolean;
}

export interface StyleAppOverride {
  app_id: string;
  mode: StyleMode;
}

export type PunctuationMode =
  | 'smart'
  | 'whole'
  | 'ignore_period'
  | 'space_replace';

export interface OverlayPosition {
  x: number;
  y: number;
}

export interface StyleSettingsResponse {
  default_mode: StyleMode;
  punctuation_mode?: PunctuationMode;
  app_overrides: Record<string, StyleMode>;
  simplified_chinese: boolean;
  quiet_whisper_mode?: boolean;
}

export interface HotwordEntry {
  term: string;
  pinyin: string[];
  aliases: string[];
  require_ctx: string[];
  abstain_if: string[];
}

export interface ExactRule {
  from: string;
  to: string;
  abstain_if: string[];
}

export interface PendingSuggestion {
  id: string;
  from: string;
  to: string;
  count: number;
  app: string;
}

export interface MemoryStorePayload {
  hotwords: HotwordEntry[];
  exact_rules: ExactRule[];
  pending_suggestions: PendingSuggestion[];
}

export interface MemoryDocumentResponse {
  markdown: string;
  store?: MemoryStorePayload;
  phonetic_enabled?: boolean;
  simplified_chinese?: boolean;
  auto_learn_suggestions?: boolean;
}

export interface GatewayInfo {
  baseUrl: string;
  wsUrl: string;
  token: string;
}

export interface RuntimeStatus {
  asr_mode: string;
  style_mode: StyleMode;
  recording_state: 'idle' | 'recording' | 'settling';
  sound_feedback: boolean;
  secure_input_active: boolean;
  worker_running: boolean;
  cpu_only: boolean;
  frontmost_app_name?: string;
  frontmost_app_id?: string;
}

export interface OverlayStatePayload {
  recording_state: 'idle' | 'recording' | 'settling';
  engine_label: string;
  style_mode: StyleMode;
  recording_mode?: 'hold' | 'locked';
  level_norm?: number;
  auto_stop_countdown_secs?: number;
  rms_dbfs?: number;
  degraded_cpu?: boolean;
  live_text?: string;
  hint?: string;
  off_focus_text?: string;
}

export interface UiSettingsResponse {
  ok?: boolean;
  sound_feedback: boolean;
  auto_stop_silence_secs: number;
  overlay_pos?: OverlayPosition | null;
}
