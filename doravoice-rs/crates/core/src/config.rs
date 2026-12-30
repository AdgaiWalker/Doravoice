use crate::paths::{write_atomic_private, DoraVoicePaths};
use crate::styles::{PunctuationMode, StyleMode};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use thiserror::Error;

pub const DORAVOICE_CONFIG_SCHEMA: &str = "doravoice-config/v1";

pub const CONFIG_ALLOWED_KEYS: &[&str] = &[
    "github.enabled",
    "github.owner",
    "github.repo",
    "github.branch",
    "github.retention_days",
    "github.api_base_url",
    "github.sync_interval_minutes",
    "asr.mode",
    "asr.dashscope_model",
    "asr.dashscope_ws_url",
    "audio.opus_bitrate",
    "audio.archive_sample_rate",
    "audio.quiet_whisper_mode",
    "llm.base_url",
    "llm.model",
    "llm.refine_mode",
    "styles.default_mode",
    "styles.punctuation_mode",
    "memory.phonetic_enabled",
    "memory.simplified_chinese",
    "memory.auto_learn_suggestions",
    "ui.sound_feedback",
    "ui.auto_stop_silence_secs",
    "ui.overlay_pos",
];

fn secret_key_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(token|secret|password|api_?key|pat|credential|auth)").unwrap()
    })
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("refusing secret-like config key '{0}'; store secrets in OS keychain or environment variables instead of config.json")]
    SecretKeyRejected(String),
    #[error("unknown config key '{0}'")]
    UnknownKey(String),
    #[error("invalid value for '{key}': {reason}")]
    InvalidValue { key: String, reason: String },
    #[error("invalid JSON in config: {0}")]
    InvalidJson(#[from] serde_json::Error),
    #[error("config I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AsrMode {
    Auto,
    Online,
    Sensevoice,
    Mock,
    Qwen3Local,
    #[serde(rename = "dashscope_qwen31")]
    DashscopeQwen31,
}

impl Default for AsrMode {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefineMode {
    LocalOnly,
    CloudWithLocalFallback,
}

impl Default for RefineMode {
    fn default() -> Self {
        Self::LocalOnly
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitHubConfig {
    pub enabled: bool,
    pub owner: String,
    pub repo: String,
    pub branch: String,
    pub retention_days: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_base_url: Option<String>,
    pub sync_interval_minutes: u32,
}

impl Default for GitHubConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            owner: String::new(),
            repo: String::new(),
            branch: "main".to_string(),
            retention_days: 7,
            api_base_url: None,
            sync_interval_minutes: 15,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AsrConfig {
    pub mode: AsrMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dashscope_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dashscope_ws_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    pub opus_bitrate: u32,
    pub archive_sample_rate: u32,
    pub quiet_whisper_mode: bool,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            opus_bitrate: 48_000,
            archive_sample_rate: 48_000,
            quiet_whisper_mode: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LlmConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub refine_mode: RefineMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StylesConfig {
    pub default_mode: StyleMode,
    pub punctuation_mode: PunctuationMode,
    pub app_overrides: BTreeMap<String, StyleMode>,
}

impl Default for StylesConfig {
    fn default() -> Self {
        Self {
            default_mode: StyleMode::AgentCode,
            punctuation_mode: PunctuationMode::Smart,
            app_overrides: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryConfig {
    pub phonetic_enabled: bool,
    pub simplified_chinese: bool,
    pub auto_learn_suggestions: bool,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            phonetic_enabled: true,
            simplified_chinese: true,
            auto_learn_suggestions: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayPosition {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub sound_feedback: bool,
    pub auto_stop_silence_secs: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlay_pos: Option<OverlayPosition>,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            sound_feedback: true,
            auto_stop_silence_secs: 15,
            overlay_pos: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DoraVoiceConfig {
    pub schema: String,
    pub github: GitHubConfig,
    pub asr: AsrConfig,
    pub audio: AudioConfig,
    pub llm: LlmConfig,
    pub styles: StylesConfig,
    pub memory: MemoryConfig,
    pub ui: UiConfig,
}

impl Default for DoraVoiceConfig {
    fn default() -> Self {
        Self {
            schema: DORAVOICE_CONFIG_SCHEMA.to_string(),
            github: GitHubConfig::default(),
            asr: AsrConfig::default(),
            audio: AudioConfig::default(),
            llm: LlmConfig::default(),
            styles: StylesConfig::default(),
            memory: MemoryConfig::default(),
            ui: UiConfig::default(),
        }
    }
}

pub fn check_no_secret_key_name(key: &str) -> Result<(), ConfigError> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(ConfigError::UnknownKey(String::new()));
    }
    if secret_key_regex().is_match(trimmed)
        || trimmed
            .split('.')
            .any(|seg| secret_key_regex().is_match(seg))
    {
        return Err(ConfigError::SecretKeyRejected(trimmed.to_string()));
    }
    Ok(())
}

pub fn validate_no_secret_keys_in_json(value: &Value, prefix: &str) -> Result<(), ConfigError> {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let path = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                if prefix == "styles.app_overrides" {
                    // Keys inside styles.app_overrides are app bundle IDs (e.g. com.apple.AuthenticationServices).
                    // Exempt the bundle ID key itself, while still checking nested values against secret objects.
                    validate_no_secret_keys_in_json(v, &path)?;
                    continue;
                }
                check_no_secret_key_name(k)?;
                check_no_secret_key_name(&path)?;
                validate_no_secret_keys_in_json(v, &path)?;
            }
        }
        Value::Array(arr) => {
            for (idx, v) in arr.iter().enumerate() {
                let path = format!("{prefix}[{idx}]");
                validate_no_secret_keys_in_json(v, &path)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn assert_valid_config_key(dot_key: &str) -> Result<&'static str, ConfigError> {
    let trimmed = dot_key.trim();
    check_no_secret_key_name(trimmed)?;
    CONFIG_ALLOWED_KEYS
        .iter()
        .copied()
        .find(|&k| k == trimmed)
        .ok_or_else(|| ConfigError::UnknownKey(trimmed.to_string()))
}

fn is_valid_http_url(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && raw.len() > 8
        && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn is_valid_ws_url(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    (lower.starts_with("ws://") || lower.starts_with("wss://"))
        && raw.len() > 6
        && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
}

impl DoraVoiceConfig {
    pub fn normalize(mut self) -> Result<Self, ConfigError> {
        self.schema = DORAVOICE_CONFIG_SCHEMA.to_string();
        self.github.owner = self.github.owner.trim().to_string();
        self.github.repo = self.github.repo.trim().to_string();
        self.github.branch = self.github.branch.trim().to_string();
        if self.github.branch.is_empty() {
            self.github.branch = "main".to_string();
        }
        if !(3..=30).contains(&self.github.retention_days) {
            return Err(ConfigError::InvalidValue {
                key: "github.retention_days".to_string(),
                reason: format!("expected 3..=30, got {}", self.github.retention_days),
            });
        }
        if self.github.sync_interval_minutes < 1 {
            return Err(ConfigError::InvalidValue {
                key: "github.sync_interval_minutes".to_string(),
                reason: "expected >= 1".to_string(),
            });
        }
        if let Some(url) = &mut self.github.api_base_url {
            let trimmed = url.trim().to_string();
            if trimmed.is_empty() {
                self.github.api_base_url = None;
            } else if !is_valid_http_url(&trimmed) {
                return Err(ConfigError::InvalidValue {
                    key: "github.api_base_url".to_string(),
                    reason: format!("expected http:// or https:// URL, got '{trimmed}'"),
                });
            } else {
                *url = trimmed;
            }
        }

        if let Some(url) = &mut self.asr.dashscope_ws_url {
            let trimmed = url.trim().to_string();
            if trimmed.is_empty() {
                self.asr.dashscope_ws_url = None;
            } else if !is_valid_ws_url(&trimmed) {
                return Err(ConfigError::InvalidValue {
                    key: "asr.dashscope_ws_url".to_string(),
                    reason: format!("expected ws:// or wss:// URL, got '{trimmed}'"),
                });
            } else {
                *url = trimmed;
            }
        }

        if self.audio.opus_bitrate != crate::audio_archive::CANONICAL_ARCHIVE_BITRATE_BPS {
            return Err(ConfigError::InvalidValue {
                key: "audio.opus_bitrate".to_string(),
                reason: format!(
                    "canonical archive requires {} bps, got {}",
                    crate::audio_archive::CANONICAL_ARCHIVE_BITRATE_BPS,
                    self.audio.opus_bitrate
                ),
            });
        }
        if !matches!(self.audio.archive_sample_rate, 16_000 | 24_000 | 48_000) {
            return Err(ConfigError::InvalidValue {
                key: "audio.archive_sample_rate".to_string(),
                reason: format!(
                    "expected 16000, 24000, or 48000, got {}",
                    self.audio.archive_sample_rate
                ),
            });
        }

        if let Some(url) = &mut self.llm.base_url {
            let trimmed = url.trim().to_string();
            if trimmed.is_empty() {
                self.llm.base_url = None;
            } else if !is_valid_http_url(&trimmed) {
                return Err(ConfigError::InvalidValue {
                    key: "llm.base_url".to_string(),
                    reason: format!("expected http:// or https:// URL, got '{trimmed}'"),
                });
            } else {
                *url = trimmed;
            }
        }

        if self.ui.auto_stop_silence_secs > 120 {
            return Err(ConfigError::InvalidValue {
                key: "ui.auto_stop_silence_secs".to_string(),
                reason: format!("expected 0..=120, got {}", self.ui.auto_stop_silence_secs),
            });
        }
        if let Some(pos) = self.ui.overlay_pos {
            if !(-10_000..=20_000).contains(&pos.x) || !(-10_000..=20_000).contains(&pos.y) {
                return Err(ConfigError::InvalidValue {
                    key: "ui.overlay_pos".to_string(),
                    reason: format!("overlay position out of range: ({}, {})", pos.x, pos.y),
                });
            }
        }

        Ok(self)
    }

    pub fn from_json_str(raw: &str) -> Result<Self, ConfigError> {
        let value: Value = serde_json::from_str(raw)?;
        validate_no_secret_keys_in_json(&value, "")?;
        let parsed: Self = serde_json::from_value(value)?;
        parsed.normalize()
    }

    pub fn load_from_path(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        let value: Value = serde_json::from_str(&raw)?;
        validate_no_secret_keys_in_json(&value, "")?;
        let mut parsed: Self = serde_json::from_value(value)?;
        if (12_000..=128_000).contains(&parsed.audio.opus_bitrate)
            && parsed.audio.opus_bitrate != crate::audio_archive::CANONICAL_ARCHIVE_BITRATE_BPS
        {
            parsed.audio.opus_bitrate = crate::audio_archive::CANONICAL_ARCHIVE_BITRATE_BPS;
        }
        parsed.normalize()
    }

    pub fn load(paths: &DoraVoicePaths) -> Result<Self, ConfigError> {
        Self::load_from_path(&paths.config_path())
    }

    pub fn save_to_path(&self, path: &Path) -> Result<Self, ConfigError> {
        let normalized = self.clone().normalize()?;
        let val = serde_json::to_value(&normalized)?;
        validate_no_secret_keys_in_json(&val, "")?;
        let mut content = serde_json::to_string_pretty(&normalized)?;
        content.push('\n');
        write_atomic_private(path, content.as_bytes())?;
        Ok(normalized)
    }

    pub fn save(&self, paths: &DoraVoicePaths) -> Result<Self, ConfigError> {
        self.save_to_path(&paths.config_path())
    }

    pub fn set_by_key(&mut self, dot_key: &str, value: Value) -> Result<(), ConfigError> {
        let key = assert_valid_config_key(dot_key)?;
        match key {
            "github.enabled" => {
                self.github.enabled = value.as_bool().ok_or_else(|| ConfigError::InvalidValue {
                    key: key.to_string(),
                    reason: "expected boolean".to_string(),
                })?;
            }
            "github.owner" => {
                self.github.owner = value
                    .as_str()
                    .ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "expected string".to_string(),
                    })?
                    .trim()
                    .to_string();
            }
            "github.repo" => {
                self.github.repo = value
                    .as_str()
                    .ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "expected string".to_string(),
                    })?
                    .trim()
                    .to_string();
            }
            "github.branch" => {
                let s = value
                    .as_str()
                    .ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "expected string".to_string(),
                    })?
                    .trim()
                    .to_string();
                if s.is_empty() {
                    return Err(ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "cannot be empty".to_string(),
                    });
                }
                self.github.branch = s;
            }
            "github.retention_days" => {
                let n = value.as_u64().ok_or_else(|| ConfigError::InvalidValue {
                    key: key.to_string(),
                    reason: "expected integer in 3..=30".to_string(),
                })? as u32;
                self.github.retention_days = n;
            }
            "github.api_base_url" => {
                self.github.api_base_url = value.as_str().map(|s| s.trim().to_string());
            }
            "github.sync_interval_minutes" => {
                self.github.sync_interval_minutes =
                    value.as_u64().ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "expected positive integer".to_string(),
                    })? as u32;
            }
            "asr.mode" => {
                self.asr.mode = serde_json::from_value(value).map_err(|_| ConfigError::InvalidValue {
                    key: key.to_string(),
                    reason: "invalid asr.mode".to_string(),
                })?;
            }
            "asr.dashscope_model" => {
                self.asr.dashscope_model = value.as_str().map(|s| s.trim().to_string());
            }
            "asr.dashscope_ws_url" => {
                self.asr.dashscope_ws_url = value.as_str().map(|s| s.trim().to_string());
            }
            "audio.opus_bitrate" => {
                let n = value
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: format!(
                            "expected {} bps",
                            crate::audio_archive::CANONICAL_ARCHIVE_BITRATE_BPS
                        ),
                    })?;
                if n != crate::audio_archive::CANONICAL_ARCHIVE_BITRATE_BPS {
                    return Err(ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: format!(
                            "canonical archive requires {} bps, got {n}",
                            crate::audio_archive::CANONICAL_ARCHIVE_BITRATE_BPS
                        ),
                    });
                }
                self.audio.opus_bitrate = n;
            }
            "audio.archive_sample_rate" => {
                self.audio.archive_sample_rate =
                    value.as_u64().ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "expected 16000, 24000, or 48000".to_string(),
                    })? as u32;
            }
            "audio.quiet_whisper_mode" => {
                self.audio.quiet_whisper_mode =
                    value.as_bool().ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "expected boolean".to_string(),
                    })?;
            }
            "llm.base_url" => {
                self.llm.base_url = value.as_str().map(|s| s.trim().to_string());
            }
            "llm.model" => {
                self.llm.model = value.as_str().map(|s| s.trim().to_string());
            }
            "llm.refine_mode" => {
                self.llm.refine_mode =
                    serde_json::from_value(value).map_err(|_| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "invalid llm.refine_mode".to_string(),
                    })?;
            }
            "styles.default_mode" => {
                self.styles.default_mode =
                    serde_json::from_value(value).map_err(|_| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "invalid styles.default_mode".to_string(),
                    })?;
            }
            "styles.punctuation_mode" => {
                self.styles.punctuation_mode =
                    serde_json::from_value(value).map_err(|_| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "invalid styles.punctuation_mode".to_string(),
                    })?;
            }
            "memory.phonetic_enabled" => {
                self.memory.phonetic_enabled =
                    value.as_bool().ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "expected boolean".to_string(),
                    })?;
            }
            "memory.simplified_chinese" => {
                self.memory.simplified_chinese =
                    value.as_bool().ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "expected boolean".to_string(),
                    })?;
            }
            "memory.auto_learn_suggestions" => {
                self.memory.auto_learn_suggestions =
                    value.as_bool().ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "expected boolean".to_string(),
                    })?;
            }
            "ui.sound_feedback" => {
                self.ui.sound_feedback =
                    value.as_bool().ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: "expected boolean".to_string(),
                    })?;
            }
            "ui.auto_stop_silence_secs" => {
                let n = value.as_u64().ok_or_else(|| ConfigError::InvalidValue {
                    key: key.to_string(),
                    reason: "expected integer in 0..=120".to_string(),
                })?;
                if n > 120 {
                    return Err(ConfigError::InvalidValue {
                        key: key.to_string(),
                        reason: format!("expected 0..=120, got {n}"),
                    });
                }
                self.ui.auto_stop_silence_secs = n as u16;
            }
            "ui.overlay_pos" => {
                if value.is_null() {
                    self.ui.overlay_pos = None;
                } else {
                    self.ui.overlay_pos =
                        Some(serde_json::from_value(value).map_err(|_| {
                            ConfigError::InvalidValue {
                                key: key.to_string(),
                                reason: "expected {x, y} integers".to_string(),
                            }
                        })?);
                }
            }
            _ => return Err(ConfigError::UnknownKey(key.to_string())),
        }
        *self = self.clone().normalize()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn config_rejects_secret_keys_hard() {
        for bad in [
            "github_token",
            "api_key",
            "asr.dashscope_api_key",
            "llm.auth_header",
            "password",
            "client_secret",
            "github.pat",
            "credential",
        ] {
            assert!(
                matches!(
                    assert_valid_config_key(bad),
                    Err(ConfigError::SecretKeyRejected(_))
                ),
                "expected secret key rejection for {bad}"
            );
        }

        let raw_with_secret = r#"{"schema":"doravoice-config/v1","asr":{"mode":"auto","api_key":"sk-123"}}"#;
        assert!(matches!(
            DoraVoiceConfig::from_json_str(raw_with_secret),
            Err(ConfigError::SecretKeyRejected(_))
        ));

        let raw_with_custom_token = r#"{"schema":"doravoice-config/v1","custom_token":"abc"}"#;
        assert!(matches!(
            DoraVoiceConfig::from_json_str(raw_with_custom_token),
            Err(ConfigError::SecretKeyRejected(_))
        ));
    }

    #[test]
    fn config_allows_bundle_ids_with_auth_substring_in_app_overrides() {
        let raw = r#"{
            "schema": "doravoice-config/v1",
            "styles": {
                "default_mode": "agent_code",
                "app_overrides": {
                    "com.apple.AuthenticationServices": "document_formal",
                    "com.tencent.xinWeChat": "chat_casual"
                }
            }
        }"#;
        let cfg = DoraVoiceConfig::from_json_str(raw).unwrap();
        assert_eq!(
            cfg.styles
                .app_overrides
                .get("com.apple.AuthenticationServices"),
            Some(&StyleMode::DocumentFormal)
        );
    }

    #[test]
    fn config_roundtrip_writes_0600_and_supports_v2_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        let mut cfg = DoraVoiceConfig::default();
        cfg.set_by_key("asr.mode", json!("qwen3_local")).unwrap();
        cfg.set_by_key("audio.quiet_whisper_mode", json!(true)).unwrap();
        cfg.set_by_key("ui.sound_feedback", json!(false)).unwrap();
        assert_eq!(cfg.ui.auto_stop_silence_secs, 15);
        cfg.set_by_key("ui.auto_stop_silence_secs", json!(0)).unwrap();
        assert!(cfg.set_by_key("ui.auto_stop_silence_secs", json!(180)).is_err());
        cfg.set_by_key("styles.default_mode", json!("chat_casual")).unwrap();
        cfg.set_by_key("styles.punctuation_mode", json!("ignore_period"))
            .unwrap();
        cfg.set_by_key("ui.overlay_pos", json!({ "x": 640, "y": 780 }))
            .unwrap();
        cfg.styles
            .app_overrides
            .insert("com.tencent.xinWeChat".to_string(), StyleMode::ChatCasual);

        let saved = cfg.save(&paths).unwrap();
        let loaded = DoraVoiceConfig::load(&paths).unwrap();
        assert_eq!(saved, loaded);
        assert_eq!(loaded.schema, DORAVOICE_CONFIG_SCHEMA);
        assert_eq!(loaded.asr.mode, AsrMode::Qwen3Local);
        assert!(loaded.audio.quiet_whisper_mode);
        assert!(!loaded.ui.sound_feedback);
        assert_eq!(loaded.ui.auto_stop_silence_secs, 0);
        assert_eq!(loaded.ui.overlay_pos, Some(OverlayPosition { x: 640, y: 780 }));
        assert_eq!(loaded.styles.default_mode, StyleMode::ChatCasual);
        assert_eq!(loaded.styles.punctuation_mode, PunctuationMode::IgnorePeriod);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(paths.config_path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn legacy_opus_bitrate_normalizes_on_load_but_set_by_key_rejects() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        paths.ensure_layout().unwrap();

        for legacy_bps in [12_000, 24_000, 32_000, 64_000, 128_000] {
            let raw = format!(
                r#"{{"schema":"doravoice-config/v1","audio":{{"opus_bitrate":{legacy_bps}}}}}"#
            );
            fs::write(paths.config_path(), &raw).unwrap();
            let loaded = DoraVoiceConfig::load(&paths).unwrap();
            assert_eq!(
                loaded.audio.opus_bitrate,
                crate::audio_archive::CANONICAL_ARCHIVE_BITRATE_BPS,
                "legacy bitrate {legacy_bps} should normalize to 48000 on load"
            );
        }

        // Out-of-range bitrate on disk still fails startup validation
        fs::write(
            paths.config_path(),
            r#"{"schema":"doravoice-config/v1","audio":{"opus_bitrate":8000}}"#,
        )
        .unwrap();
        assert!(matches!(
            DoraVoiceConfig::load(&paths),
            Err(ConfigError::InvalidValue { key, .. }) if key == "audio.opus_bitrate"
        ));

        // Direct writes via set_by_key / from_json_str still strictly require 48000
        let mut cfg = DoraVoiceConfig::default();
        for bad_bps in [24_000, 32_000, 96_000] {
            assert!(matches!(
                cfg.set_by_key("audio.opus_bitrate", json!(bad_bps)),
                Err(ConfigError::InvalidValue { key, .. }) if key == "audio.opus_bitrate"
            ));
            assert_eq!(
                cfg.audio.opus_bitrate,
                crate::audio_archive::CANONICAL_ARCHIVE_BITRATE_BPS
            );
        }
        assert!(cfg.set_by_key("audio.opus_bitrate", json!(48_000)).is_ok());
        assert!(matches!(
            DoraVoiceConfig::from_json_str(
                r#"{"schema":"doravoice-config/v1","audio":{"opus_bitrate":24000}}"#
            ),
            Err(ConfigError::InvalidValue { key, .. }) if key == "audio.opus_bitrate"
        ));
    }
}
