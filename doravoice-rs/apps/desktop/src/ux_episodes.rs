use chrono::Utc;
use dv_core::events::redact_sensitive_text;
use dv_core::paths::DoraVoicePaths;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

pub const UX_EPISODES_FILENAME: &str = "ux-episodes.jsonl";
pub const UX_EPISODES_MAX_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UxEpisodePayload {
    pub episode: String,
    pub outcome: String,
    #[serde(default)]
    pub default_attempt: String,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub frictions: Vec<String>,
    #[serde(default)]
    pub hesitation_ms: u64,
    #[serde(default)]
    pub infra_code: String,
    #[serde(default)]
    pub surface: String,
}

fn sanitize_string_list(items: &[String]) -> Vec<String> {
    items
        .iter()
        .take(16)
        .map(|s| {
            let clean = redact_sensitive_text(s.trim()).0;
            clean.chars().take(64).collect()
        })
        .filter(|s: &String| !s.is_empty())
        .collect()
}

fn sanitize_token(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let clean = redact_sensitive_text(trimmed).0;
    clean.chars().take(64).collect()
}

fn ensure_private_file_mode(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(path) {
            let mut perms = meta.permissions();
            if perms.mode() & 0o777 != 0o600 {
                perms.set_mode(0o600);
                let _ = fs::set_permissions(path, perms);
            }
        }
    }
    let _ = path;
}

pub fn append_ux_episode(paths: &DoraVoicePaths, payload: &UxEpisodePayload) -> Result<(), String> {
    append_ux_episode_with_limit(paths, payload, UX_EPISODES_MAX_BYTES)
}

pub fn append_ux_episode_with_limit(
    paths: &DoraVoicePaths,
    payload: &UxEpisodePayload,
    max_bytes: u64,
) -> Result<(), String> {
    let logs_dir = paths.home_dir.join("logs");
    fs::create_dir_all(&logs_dir).map_err(|e| format!("create logs dir failed: {e}"))?;
    let log_path = logs_dir.join(UX_EPISODES_FILENAME);

    if let Ok(meta) = fs::metadata(&log_path) {
        if meta.len() >= max_bytes {
            let rotated = logs_dir.join(format!("{UX_EPISODES_FILENAME}.1"));
            let _ = fs::rename(&log_path, &rotated);
            ensure_private_file_mode(&rotated);
        }
    }

    let record = serde_json::json!({
        "ts": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "event": "ux_episode_recorded",
        "detail": {
            "episode": sanitize_token(&payload.episode, "unknown"),
            "outcome": sanitize_token(&payload.outcome, "completed"),
            "default_attempt": sanitize_token(&payload.default_attempt, "none"),
            "triggers": sanitize_string_list(&payload.triggers),
            "frictions": sanitize_string_list(&payload.frictions),
            "hesitation_ms": payload.hesitation_ms.min(600_000),
            "infra_code": sanitize_token(&payload.infra_code, "none"),
            "surface": sanitize_token(&payload.surface, "desktop"),
        }
    });

    let mut line = serde_json::to_string(&record).map_err(|e| e.to_string())?;
    line.push('\n');

    let mut open_opts = OpenOptions::new();
    open_opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(0o600);
    }
    let mut file = open_opts
        .open(&log_path)
        .map_err(|e| format!("open ux episode log failed: {e}"))?;
    file.write_all(line.as_bytes())
        .map_err(|e| format!("write ux episode log failed: {e}"))?;
    ensure_private_file_mode(&log_path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ux_episode_redacts_secrets_enforces_0600_and_rotates() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        let bailian_key = format!("sk-ws.{}.{}", "a".repeat(52), "b".repeat(58));
        let ep = UxEpisodePayload {
            episode: "preferences_save".to_string(),
            outcome: "recovered".to_string(),
            default_attempt: "none".to_string(),
            triggers: vec![format!("err:{bailian_key}")],
            frictions: vec!["hesitation_3s".to_string()],
            hesitation_ms: 3200,
            infra_code: "none".to_string(),
            surface: "desktop".to_string(),
        };

        append_ux_episode_with_limit(&paths, &ep, 4096).unwrap();
        let log_path = paths.home_dir.join("logs").join(UX_EPISODES_FILENAME);
        let raw = fs::read_to_string(&log_path).unwrap();
        assert!(!raw.contains(&bailian_key));
        assert!(raw.contains("[REDACTED:"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&log_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Trigger rotation with small limit
        append_ux_episode_with_limit(&paths, &ep, 64).unwrap();
        let rotated = paths.home_dir.join("logs").join(format!("{UX_EPISODES_FILENAME}.1"));
        assert!(rotated.exists());
    }
}
