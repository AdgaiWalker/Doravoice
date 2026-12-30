use crate::audio_archive::CaptureProfile;
use crate::memory::MemoryReplacement;
use crate::styles::StyleMode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub const DORAVOICE_UTTERANCE_SCHEMA: &str = "doravoice-utterance/v1";
pub const DORAVOICE_STATS_SCHEMA: &str = "doravoice-stats/v1";
pub const DORAVOICE_HANDOFF_SCHEMA: &str = "doravoice-handoff/v1";
pub const DORAVOICE_LEXICON_SCHEMA: &str = "doravoice-lexicon/v1";

#[derive(Debug, Error)]
pub enum UtteranceError {
    #[error("invalid utterance schema '{0}', expected '{DORAVOICE_UTTERANCE_SCHEMA}'")]
    InvalidSchema(String),
    #[error("invalid utterance id '{0}', expected 'utt_<12+ alnum>'")]
    InvalidId(String),
    #[error("forbidden utterance field '{0}' (AC-DAT-01)")]
    ForbiddenField(String),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UtteranceDeviceKind {
    DesktopMac,
    DesktopWin,
    DesktopLinux,
    DesktopWeb,
    MobileWeb,
    ExternalIngest,
}

impl UtteranceDeviceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::DesktopMac => "desktop_mac",
            Self::DesktopWin => "desktop_win",
            Self::DesktopLinux => "desktop_linux",
            Self::DesktopWeb => "desktop_web",
            Self::MobileWeb => "mobile_web",
            Self::ExternalIngest => "external_ingest",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UtteranceDevice {
    pub kind: UtteranceDeviceKind,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UtteranceOutputAction {
    Pasted,
    SilentArchive,
    FallbackToast,
    ArchivedWeb,
    Ingested,
}

impl UtteranceOutputAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pasted => "pasted",
            Self::SilentArchive => "silent_archive",
            Self::FallbackToast => "fallback_toast",
            Self::ArchivedWeb => "archived_web",
            Self::Ingested => "ingested",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UtteranceSceneState {
    ActiveWindow,
    RemoteMobile,
    NoFocus,
    Headless,
}

impl UtteranceSceneState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ActiveWindow => "active_window",
            Self::RemoteMobile => "remote_mobile",
            Self::NoFocus => "no_focus",
            Self::Headless => "headless",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UtteranceScene {
    pub state: UtteranceSceneState,
    pub app_id: String,
    pub app_name: String,
    pub window_title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UtteranceCues {
    pub self_corrected: bool,
    pub max_pause_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UtteranceSegment {
    pub t0_ms: u64,
    pub t1_ms: u64,
    pub t_abs_start: String,
    pub t_abs_end: String,
    pub raw: String,
    pub clean: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct UtteranceCounts {
    pub verbatim_chars: usize,
    pub clean_chars: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UtteranceDerivation {
    pub asr_model: String,
    pub refine_model: String,
    pub derived_at: String,
    pub revision: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioTier {
    HotLocal,
    ColdGithub,
    None,
}

impl AudioTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::HotLocal => "hot_local",
            Self::ColdGithub => "cold_github",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UtteranceAudioMeta {
    pub tier: AudioTier,
    pub local_rel_path: Option<String>,
    pub sha256: String,
    pub bytes: u64,
    pub github_release_tag: Option<String>,
    pub github_asset_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture_profile: Option<CaptureProfile>,
    #[serde(default)]
    pub is_preview_audio: bool,
}

/// Single source of truth for utterance IDs across WS, HTTP, web UI, and SQLite storage.
pub fn is_valid_utterance_id(id: &str) -> bool {
    id.starts_with("utt_")
        && id.len() >= 16
        && id[4..].chars().all(|c| c.is_ascii_alphanumeric())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoraVoiceUtterance {
    pub schema: String,
    pub id: String,
    pub t_start: String,
    pub t_end: String,
    pub ingested_at: String,
    pub duration_ms: u64,
    pub device: UtteranceDevice,
    pub output_action: UtteranceOutputAction,
    pub scene: UtteranceScene,
    pub verbatim_raw: String,
    pub clean_text: String,
    pub removed_fillers: Vec<String>,
    pub cues: UtteranceCues,
    pub segments: Vec<UtteranceSegment>,
    pub counts: UtteranceCounts,
    pub audio: UtteranceAudioMeta,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub derivation: Option<UtteranceDerivation>,
    #[serde(default)]
    pub redacted_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_mode: Option<StyleMode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory_replacements: Vec<MemoryReplacement>,
}

impl DoraVoiceUtterance {
    pub fn validate(&self) -> Result<(), UtteranceError> {
        if self.schema != DORAVOICE_UTTERANCE_SCHEMA {
            return Err(UtteranceError::InvalidSchema(self.schema.clone()));
        }
        if !is_valid_utterance_id(&self.id) {
            return Err(UtteranceError::InvalidId(self.id.clone()));
        }
        Ok(())
    }

    pub fn from_json_str(raw: &str) -> Result<Self, UtteranceError> {
        let val: Value = serde_json::from_str(raw)?;
        Self::from_json_value(val)
    }

    pub fn from_json_value(val: Value) -> Result<Self, UtteranceError> {
        if let Some(obj) = val.as_object() {
            for forbidden in ["tags", "summary", "title"] {
                if obj.contains_key(forbidden) {
                    return Err(UtteranceError::ForbiddenField(forbidden.to_string()));
                }
            }
        }
        let utt: Self = serde_json::from_value(val)?;
        utt.validate()?;
        Ok(utt)
    }

    pub fn to_sanitized_json_string(&self) -> Result<String, UtteranceError> {
        self.validate()?;
        let val = serde_json::to_value(self)?;
        if let Some(obj) = val.as_object() {
            for forbidden in ["tags", "summary", "title"] {
                if obj.contains_key(forbidden) {
                    return Err(UtteranceError::ForbiddenField(forbidden.to_string()));
                }
            }
        }
        Ok(serde_json::to_string(&val)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatsLastUtterance {
    pub id: String,
    pub clean_chars: usize,
    pub verbatim_chars: usize,
    pub duration_ms: u64,
    pub t_end: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StatsTodayBucket {
    pub date_utc: String,
    pub utterances: u64,
    pub clean_chars: u64,
    pub verbatim_chars: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StatsLifetimeBucket {
    pub utterances: u64,
    pub clean_chars: u64,
    pub verbatim_chars: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatsLedger {
    pub schema: String,
    pub updated_at: String,
    pub last_utterance: Option<StatsLastUtterance>,
    pub today: StatsTodayBucket,
    pub lifetime: StatsLifetimeBucket,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffSnapshot {
    pub schema: String,
    pub updated_at: String,
    pub utterance: DoraVoiceUtterance,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn utterance_rejects_forbidden_fields_and_roundtrips() {
        let valid_json = json!({
            "schema": "doravoice-utterance/v1",
            "id": "utt_abc123def456",
            "t_start": "2026-12-29T07:00:00.000Z",
            "t_end": "2026-12-29T07:00:05.000Z",
            "ingested_at": "2026-12-29T07:00:05.100Z",
            "duration_ms": 5000,
            "device": { "kind": "desktop_mac", "model": "MacBookPro" },
            "output_action": "pasted",
            "scene": {
                "state": "active_window",
                "app_id": "com.tencent.xinWeChat",
                "app_name": "WeChat",
                "window_title": "Chat"
            },
            "verbatim_raw": "hello world",
            "clean_text": "hello world",
            "removed_fillers": [],
            "cues": { "self_corrected": false, "max_pause_ms": 120 },
            "segments": [],
            "counts": { "verbatim_chars": 11, "clean_chars": 11 },
            "audio": {
                "tier": "none",
                "local_rel_path": null,
                "sha256": "",
                "bytes": 0,
                "github_release_tag": null,
                "github_asset_id": null
            },
            "redacted_count": 0
        });

        let utt = DoraVoiceUtterance::from_json_value(valid_json.clone()).unwrap();
        let serialized = utt.to_sanitized_json_string().unwrap();
        assert!(!serialized.contains("\"tags\""));
        assert!(!serialized.contains("\"summary\""));
        assert!(!serialized.contains("\"title\""));

        for bad_key in ["tags", "summary", "title"] {
            let mut bad = valid_json.clone();
            bad.as_object_mut()
                .unwrap()
                .insert(bad_key.to_string(), json!("bad"));
            assert!(
                matches!(
                    DoraVoiceUtterance::from_json_value(bad),
                    Err(UtteranceError::ForbiddenField(_))
                ),
                "expected ForbiddenField for {bad_key}"
            );
        }
    }
}
