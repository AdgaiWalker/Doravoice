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
  // FORBIDDEN: tags, summary, title MUST NOT be present (AC-DAT-01)
}
