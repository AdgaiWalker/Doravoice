use crate::paths::{append_atomic_line, DoraVoicePaths};
use crate::utterance::DoraVoiceUtterance;
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use thiserror::Error;

pub const PERSONAL_CONTEXT_SCHEMA: &str = "personal-context/v1";
pub const DORAVOICE_EVENT_MAX_BYTES: usize = 3800;

#[derive(Debug, Error)]
pub enum EventsError {
    #[error("failed to encode personal-context event within {DORAVOICE_EVENT_MAX_BYTES} bytes")]
    FrameTooLarge,
    #[error("invalid timestamp '{0}': {1}")]
    InvalidTimestamp(String, String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeicticCalloutFocus {
    pub step: u32,
    pub target_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DeicticFocusResult {
    #[serde(default)]
    pub emphasized_text: Vec<String>,
    #[serde(default)]
    pub typed_notes: Vec<String>,
    #[serde(default)]
    pub callouts: Vec<DeicticCalloutFocus>,
    #[serde(default)]
    pub gesture_kinds: Vec<String>,
    #[serde(default)]
    pub surrounding_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PersonalContextScene {
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalContextHabit {
    pub tool: String,
    pub color: String,
    pub overrode_preset: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalContextEvent {
    #[serde(default = "default_schema")]
    pub schema: String,
    pub id: String,
    pub t_start: String,
    pub t_end: String,
    pub modality: String,
    pub producer: String,
    #[serde(default)]
    pub scene: PersonalContextScene,
    #[serde(default)]
    pub intent: String,
    #[serde(default)]
    pub focus: DeicticFocusResult,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub habit: Option<PersonalContextHabit>,
    #[serde(default)]
    pub redacted_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_ref: Option<String>,
}

fn default_schema() -> String {
    PERSONAL_CONTEXT_SCHEMA.to_string()
}

fn redaction_rules() -> &'static Vec<(&'static str, Regex)> {
    static RULES: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            (
                "privateKey",
                Regex::new(r"-----BEGIN (?:RSA |EC |DSA |OPENSSH |PGP |ENCRYPTED )?PRIVATE KEY-----")
                    .unwrap(),
            ),
            (
                "jwt",
                Regex::new(r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b")
                    .unwrap(),
            ),
            (
                "apiKey",
                // Matches classic sk-... keys AND Alibaba Bailian workspace-scoped dotted keys (e.g. 117-char sk-sp.xxx.yyy)
                Regex::new(r"\bsk-(?:ant-|proj-|live-|test-|svcacct-|sp-)?[A-Za-z0-9._-]{15,}[A-Za-z0-9_-]")
                    .unwrap(),
            ),
            (
                "apiKey",
                Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b")
                    .unwrap(),
            ),
            ("apiKey", Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").unwrap()),
            ("apiKey", Regex::new(r"\bAIza[0-9A-Za-z_-]{30,40}\b").unwrap()),
            ("apiKey", Regex::new(r"\bxox[baprs]-[0-9A-Za-z-]{10,}\b").unwrap()),
            (
                "credentialAssignment",
                Regex::new(r"\bBearer\s+[A-Za-z0-9._~+/=-]{12,}").unwrap(),
            ),
            (
                "credentialAssignment",
                Regex::new(r#"(?i)\b(?:api[_-]?key|access[_-]?token|auth[_-]?token|refresh[_-]?token|client[_-]?secret|token|secret|password|passwd|pwd)\s*[:=]\s*["']?([^\s"',;)}\]]{6,})["']?"#).unwrap(),
            ),
            (
                "email",
                Regex::new(r"\b[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9.-]+\.[A-Za-z]{2,12}\b").unwrap(),
            ),
        ]
    })
}

pub fn redact_sensitive_text(input: &str) -> (String, u32) {
    if input.len() < 6 {
        return (input.to_string(), 0);
    }
    let mut out = input.to_string();
    let mut count = 0u32;
    for (category, re) in redaction_rules() {
        let mut matches = 0u32;
        let replacement = format!("[REDACTED:{category}]");
        let replaced = re.replace_all(&out, |_: &regex::Captures<'_>| {
            matches += 1;
            replacement.as_str()
        });
        if matches > 0 {
            count += matches;
            out = replaced.into_owned();
        }
    }
    (out, count)
}

pub fn is_blacklisted_app(app_id: &str, app_name: &str) -> bool {
    let id = app_id.trim().to_ascii_lowercase();
    let name = app_name.trim().to_ascii_lowercase();
    let patterns = [
        "1password",
        "bitwarden",
        "keychainaccess",
        "com.apple.keychainaccess",
        "lastpass",
        "dashlane",
        "keepass",
        "protonpass",
    ];
    patterns.iter().any(|p| id.contains(p) || name.contains(p))
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn derive_event_id(utterance_id: &str) -> String {
    let hex_only: String = utterance_id
        .trim_start_matches("utt_")
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if hex_only.len() >= 12 {
        return format!("evt_{}", &hex_only[..12]);
    }
    let digest = Sha256::digest(utterance_id.as_bytes());
    let hex_digest = hex::encode(digest);
    format!("evt_{}", &hex_digest[..12])
}

pub fn encode_bounded_event_line(event: &PersonalContextEvent) -> Result<String, EventsError> {
    let serialize = |e: &PersonalContextEvent| -> Result<String, EventsError> {
        let mut s = serde_json::to_string(e)?;
        s.push('\n');
        Ok(s)
    };

    let line = serialize(event)?;
    if line.len() <= DORAVOICE_EVENT_MAX_BYTES {
        return Ok(line);
    }

    let mut clone = event.clone();
    if !clone.focus.surrounding_text.is_empty() {
        clone.focus.surrounding_text = truncate_chars(&clone.focus.surrounding_text, 120);
        let candidate = serialize(&clone)?;
        if candidate.len() <= DORAVOICE_EVENT_MAX_BYTES {
            return Ok(candidate);
        }
        clone.focus.surrounding_text.clear();
    }

    if let Some(title) = &mut clone.scene.window_title {
        *title = truncate_chars(title, 60);
        let candidate = serialize(&clone)?;
        if candidate.len() <= DORAVOICE_EVENT_MAX_BYTES {
            return Ok(candidate);
        }
    }

    let fit_emphasized = |c: &mut PersonalContextEvent| -> Result<Option<String>, EventsError> {
        if c.focus.emphasized_text.is_empty() {
            return Ok(None);
        }
        let chars: Vec<char> = c.focus.emphasized_text[0].chars().collect();
        let mut lo = 0usize;
        let mut hi = chars.len();
        let mut best: Option<String> = None;
        while lo <= hi {
            let mid = (lo + hi) / 2;
            let text = if mid < chars.len() {
                let mut prefix: String = chars[..mid].iter().collect();
                prefix.push('…');
                prefix
            } else {
                chars.iter().collect()
            };
            c.focus.emphasized_text = if text.is_empty() {
                Vec::new()
            } else {
                vec![text]
            };
            let line = serialize(c)?;
            if line.len() <= DORAVOICE_EVENT_MAX_BYTES {
                best = Some(line);
                lo = mid + 1;
            } else if mid == 0 {
                break;
            } else {
                hi = mid - 1;
            }
        }
        Ok(best)
    };

    let orig_emphasized = clone.focus.emphasized_text.clone();
    if let Some(best) = fit_emphasized(&mut clone)? {
        return Ok(best);
    }

    clone.scene.window_title = None;
    clone.scene.app_name = truncate_chars(&clone.scene.app_name, 48);
    clone.focus.typed_notes.clear();
    clone.focus.callouts.clear();
    clone.focus.emphasized_text = orig_emphasized;

    let candidate = serialize(&clone)?;
    if candidate.len() <= DORAVOICE_EVENT_MAX_BYTES {
        return Ok(candidate);
    }

    if let Some(best) = fit_emphasized(&mut clone)? {
        return Ok(best);
    }

    clone.focus.emphasized_text.clear();
    let final_line = serialize(&clone)?;
    if final_line.len() <= DORAVOICE_EVENT_MAX_BYTES {
        Ok(final_line)
    } else {
        Err(EventsError::FrameTooLarge)
    }
}

pub fn redact_utterance_for_output(
    mut utt: DoraVoiceUtterance,
    include_verbatim: bool,
) -> DoraVoiceUtterance {
    let mut redactions = utt.redacted_count;
    let (clean, c1) = redact_sensitive_text(&utt.clean_text);
    let (raw, c2) = redact_sensitive_text(&utt.verbatim_raw);
    let (app_id, c_app_id) = redact_sensitive_text(&utt.scene.app_id);
    let (app_name, c3) = redact_sensitive_text(&utt.scene.app_name);
    let (title, c4) = redact_sensitive_text(&utt.scene.window_title);
    let (dev_model, c_dev_m) = redact_sensitive_text(&utt.device.model);
    let dev_id = utt.device.device_id.map(|s| {
        let (rs, rn) = redact_sensitive_text(&s);
        redactions += rn;
        rs
    });
    redactions += c1 + c2 + c_app_id + c3 + c4 + c_dev_m;

    for seg in &mut utt.segments {
        let (sc, sc_n) = redact_sensitive_text(&seg.clean);
        let (sr, sr_n) = redact_sensitive_text(&seg.raw);
        redactions += sc_n + sr_n;
        seg.clean = sc;
        seg.raw = if include_verbatim { sr } else { String::new() };
    }

    if include_verbatim {
        utt.removed_fillers = utt
            .removed_fillers
            .into_iter()
            .map(|s| {
                let (rs, rn) = redact_sensitive_text(&s);
                redactions += rn;
                rs
            })
            .collect();
    } else {
        utt.removed_fillers.clear();
    }

    for rep in &mut utt.memory_replacements {
        let (rf, rfn) = redact_sensitive_text(&rep.from);
        let (rt, rtn) = redact_sensitive_text(&rep.to);
        redactions += rfn + rtn;
        rep.from = rf;
        rep.to = rt;
    }

    utt.clean_text = clean;
    utt.verbatim_raw = if include_verbatim { raw } else { String::new() };
    utt.scene.app_id = app_id;
    utt.scene.app_name = app_name;
    utt.scene.window_title = title;
    utt.device.model = dev_model;
    utt.device.device_id = dev_id;
    utt.redacted_count = redactions;
    utt
}

/// Allowlist-projected JSON serializer for outbound Agent CLI / Gateway responses.
pub fn utterance_to_redacted_json(
    utt: DoraVoiceUtterance,
    include_verbatim: bool,
    audio_abs_path: Option<String>,
) -> serde_json::Value {
    let u = redact_utterance_for_output(utt, include_verbatim);
    let segments: Vec<serde_json::Value> = u
        .segments
        .into_iter()
        .map(|s| {
            let mut m = serde_json::Map::new();
            m.insert("t0_ms".to_string(), serde_json::json!(s.t0_ms));
            m.insert("t1_ms".to_string(), serde_json::json!(s.t1_ms));
            m.insert("t_abs_start".to_string(), serde_json::json!(s.t_abs_start));
            m.insert("t_abs_end".to_string(), serde_json::json!(s.t_abs_end));
            m.insert("clean".to_string(), serde_json::json!(s.clean));
            if include_verbatim {
                m.insert("raw".to_string(), serde_json::json!(s.raw));
            }
            serde_json::Value::Object(m)
        })
        .collect();

    let mut obj = serde_json::Map::new();
    obj.insert("schema".to_string(), serde_json::json!(u.schema));
    obj.insert("id".to_string(), serde_json::json!(u.id));
    obj.insert("t_start".to_string(), serde_json::json!(u.t_start));
    obj.insert("t_end".to_string(), serde_json::json!(u.t_end));
    obj.insert("ingested_at".to_string(), serde_json::json!(u.ingested_at));
    obj.insert("duration_ms".to_string(), serde_json::json!(u.duration_ms));
    obj.insert("device".to_string(), serde_json::json!(u.device));
    obj.insert("output_action".to_string(), serde_json::json!(u.output_action));
    obj.insert("scene".to_string(), serde_json::json!(u.scene));
    obj.insert("clean_text".to_string(), serde_json::json!(u.clean_text));
    if include_verbatim {
        obj.insert("verbatim_raw".to_string(), serde_json::json!(u.verbatim_raw));
        obj.insert(
            "removed_fillers".to_string(),
            serde_json::json!(u.removed_fillers),
        );
    }
    obj.insert("cues".to_string(), serde_json::json!(u.cues));
    obj.insert("segments".to_string(), serde_json::Value::Array(segments));
    obj.insert("counts".to_string(), serde_json::json!(u.counts));
    obj.insert("audio".to_string(), serde_json::json!(u.audio));
    if let Some(deriv) = u.derivation {
        obj.insert("derivation".to_string(), serde_json::json!(deriv));
    }
    obj.insert(
        "redacted_count".to_string(),
        serde_json::json!(u.redacted_count),
    );
    if let Some(sm) = u.style_mode {
        obj.insert("style_mode".to_string(), serde_json::json!(sm));
    }
    obj.insert(
        "memory_replacements".to_string(),
        serde_json::json!(u.memory_replacements),
    );
    if let Some(abs) = audio_abs_path {
        obj.insert("audio_abs_path".to_string(), serde_json::json!(abs));
    }
    serde_json::Value::Object(obj)
}

pub fn speech_event_from_utterance(utt: &DoraVoiceUtterance) -> Option<PersonalContextEvent> {
    if is_blacklisted_app(&utt.scene.app_id, &utt.scene.app_name) {
        return None;
    }

    let (app_name_safe, c1) = redact_sensitive_text(&utt.scene.app_name);
    let mut redactions = utt.redacted_count + c1;
    let window_title = if utt.scene.window_title.trim().is_empty() {
        None
    } else {
        // Redact full title BEFORE truncating so secrets spanning the boundary cannot leak a prefix.
        let (safe_title, c2) = redact_sensitive_text(utt.scene.window_title.trim());
        redactions += c2;
        let trimmed = truncate_chars(&safe_title, 140);
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    };

    let (clean_safe, c3) = redact_sensitive_text(&utt.clean_text);
    redactions += c3;

    let note = format!(
        "device:{} | chars:{} | utt:{}",
        utt.device.kind.as_str(),
        utt.counts.clean_chars,
        utt.id
    );

    Some(PersonalContextEvent {
        schema: PERSONAL_CONTEXT_SCHEMA.to_string(),
        id: derive_event_id(&utt.id),
        t_start: utt.t_start.clone(),
        t_end: utt.t_end.clone(),
        modality: "speech".to_string(),
        producer: "doravoice".to_string(),
        scene: PersonalContextScene {
            app_id: utt.scene.app_id.clone(),
            app_name: app_name_safe,
            window_title,
        },
        intent: "speech.dictate".to_string(),
        focus: DeicticFocusResult {
            emphasized_text: if clean_safe.is_empty() {
                Vec::new()
            } else {
                vec![clean_safe]
            },
            typed_notes: vec![note],
            callouts: Vec::new(),
            gesture_kinds: vec!["voice_stream".to_string()],
            surrounding_text: String::new(),
        },
        habit: None,
        redacted_count: redactions,
        artifact_ref: None,
    })
}

pub fn append_speech_event(
    paths: &DoraVoicePaths,
    utt: &DoraVoiceUtterance,
) -> Result<Option<PersonalContextEvent>, EventsError> {
    let Some(event) = speech_event_from_utterance(utt) else {
        return Ok(None);
    };
    let line = encode_bounded_event_line(&event)?;
    append_atomic_line(&paths.events_jsonl_path(), &line)?;
    let parsed: PersonalContextEvent = serde_json::from_str(line.trim_end())?;
    Ok(Some(parsed))
}

pub fn append_event(
    events_path: &Path,
    event: &PersonalContextEvent,
) -> Result<PersonalContextEvent, EventsError> {
    let line = encode_bounded_event_line(event)?;
    append_atomic_line(events_path, &line)?;
    Ok(serde_json::from_str(line.trim_end())?)
}

pub fn read_events(events_path: &Path) -> Result<Vec<PersonalContextEvent>, EventsError> {
    if !events_path.exists() {
        return Ok(Vec::new());
    }
    let content = fs::read_to_string(events_path)?;
    let mut out = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(evt) = serde_json::from_str::<PersonalContextEvent>(trimmed) {
            if !is_blacklisted_app(&evt.scene.app_id, &evt.scene.app_name) {
                out.push(evt);
            }
        }
    }
    Ok(out)
}

fn parse_ts_ms(raw: &str) -> Result<i64, EventsError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc).timestamp_millis())
        .map_err(|e| EventsError::InvalidTimestamp(raw.to_string(), e.to_string()))
}

/// Aligns events whose `[t_start, t_end]` interval overlaps `[target_ts - window_secs, target_ts + window_secs]`.
/// Typically invoked with `window_secs = 15` for ±15s DoraZoom cross-modal alignment.
pub fn align_within_window<'a>(
    events: &'a [PersonalContextEvent],
    target_ts: &str,
    window_secs: i64,
) -> Result<Vec<&'a PersonalContextEvent>, EventsError> {
    let target_ms = parse_ts_ms(target_ts)?;
    let win_ms = window_secs.max(0) * 1000;
    let lo = target_ms - win_ms;
    let hi = target_ms + win_ms;

    let mut matched = Vec::new();
    for evt in events {
        let Ok(start_ms) = parse_ts_ms(&evt.t_start) else {
            continue;
        };
        let end_ms = parse_ts_ms(&evt.t_end).unwrap_or(start_ms).max(start_ms);
        if end_ms >= lo && start_ms <= hi {
            matched.push(evt);
        }
    }
    Ok(matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utterance::*;

    fn sample_utterance(text: &str, t_start: &str, t_end: &str) -> DoraVoiceUtterance {
        DoraVoiceUtterance {
            schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
            id: "utt_abcdef123456".to_string(),
            t_start: t_start.to_string(),
            t_end: t_end.to_string(),
            ingested_at: t_end.to_string(),
            duration_ms: 2000,
            device: UtteranceDevice {
                kind: UtteranceDeviceKind::DesktopMac,
                model: "MacBookPro".to_string(),
                device_id: None,
            },
            output_action: UtteranceOutputAction::Pasted,
            scene: UtteranceScene {
                state: UtteranceSceneState::ActiveWindow,
                app_id: "com.google.antigravity".to_string(),
                app_name: "Antigravity".to_string(),
                window_title: "doravoice-rs".to_string(),
            },
            verbatim_raw: text.to_string(),
            clean_text: text.to_string(),
            removed_fillers: vec![],
            cues: UtteranceCues::default(),
            segments: vec![],
            counts: UtteranceCounts {
                verbatim_chars: text.chars().count(),
                clean_chars: text.chars().count(),
            },
            audio: UtteranceAudioMeta {
                tier: AudioTier::None,
                local_rel_path: None,
                sha256: String::new(),
                bytes: 0,
                github_release_tag: None,
                github_asset_id: None,
                capture_profile: None,
                is_preview_audio: false,
            },
            derivation: None,
            redacted_count: 0,
            style_mode: None,
            memory_replacements: vec![],
        }
    }

    #[test]
    fn events_truncate_valid_utf8_within_3800_bytes_and_align_within_15s() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());

        let long_zh = "中文语音测试内容，包含边界字符🎉".repeat(300);
        let utt = sample_utterance(
            &long_zh,
            "2026-12-29T07:00:00.000Z",
            "2026-12-29T07:00:02.000Z",
        );
        let written = append_speech_event(&paths, &utt).unwrap().unwrap();
        assert_eq!(written.schema, PERSONAL_CONTEXT_SCHEMA);
        assert!(written.id.starts_with("evt_"));
        assert_eq!(written.modality, "speech");
        assert_eq!(written.producer, "doravoice");
        assert_eq!(written.intent, "speech.dictate");

        let raw_file = fs::read_to_string(paths.events_jsonl_path()).unwrap();
        let first_line = raw_file.lines().next().unwrap();
        assert!(first_line.len() + 1 <= DORAVOICE_EVENT_MAX_BYTES);

        // Append a visual_focus event +10s away and one +30s away
        let visual_near = PersonalContextEvent {
            schema: PERSONAL_CONTEXT_SCHEMA.to_string(),
            id: "evt_000000000002".to_string(),
            t_start: "2026-12-29T07:00:12.000Z".to_string(),
            t_end: "2026-12-29T07:00:14.000Z".to_string(),
            modality: "visual_focus".to_string(),
            producer: "dorazoom".to_string(),
            scene: PersonalContextScene {
                app_id: "com.google.antigravity".to_string(),
                app_name: "Antigravity".to_string(),
                window_title: None,
            },
            intent: "visual.snip".to_string(),
            focus: DeicticFocusResult::default(),
            habit: None,
            redacted_count: 0,
            artifact_ref: None,
        };
        let visual_far = PersonalContextEvent {
            id: "evt_000000000003".to_string(),
            t_start: "2026-12-29T07:00:35.000Z".to_string(),
            t_end: "2026-12-29T07:00:36.000Z".to_string(),
            ..visual_near.clone()
        };
        append_event(&paths.events_jsonl_path(), &visual_near).unwrap();
        append_event(&paths.events_jsonl_path(), &visual_far).unwrap();

        let all = read_events(&paths.events_jsonl_path()).unwrap();
        assert_eq!(all.len(), 3);

        let aligned = align_within_window(&all, "2026-12-29T07:00:00.000Z", 15).unwrap();
        assert_eq!(aligned.len(), 2);
        assert_eq!(aligned[0].id, written.id);
        assert_eq!(aligned[1].id, "evt_000000000002");
    }

    #[test]
    fn events_redact_secrets_and_skip_blacklisted_apps() {
        let mut utt = sample_utterance(
            "my key is sk-proj-1234567890abcdefghijklmnop",
            "2026-12-29T07:00:00.000Z",
            "2026-12-29T07:00:01.000Z",
        );
        let evt = speech_event_from_utterance(&utt).unwrap();
        assert!(!evt.focus.emphasized_text[0].contains("sk-proj-"));
        assert!(evt.redacted_count >= 1);

        // 117-char dotted Bailian workspace key must be completely redacted
        let bailian_key = format!("sk-sp.{}", "A".repeat(40) + "." + &"b1_2".repeat(17) + "XYZ");
        assert!(bailian_key.len() >= 110);
        let (masked, cnt) = redact_sensitive_text(&format!("leak {bailian_key} here."));
        assert!(cnt >= 1);
        assert!(!masked.contains("b1_2"));
        assert!(!masked.contains("XYZ"));
        assert!(masked.ends_with("here."));

        utt.scene.app_id = "com.agilebits.onepassword7".to_string();
        utt.scene.app_name = "1Password".to_string();
        assert!(speech_event_from_utterance(&utt).is_none());
    }

    #[test]
    fn events_preserve_emphasized_text_when_typed_notes_overflow_3800b() {
        let evt = PersonalContextEvent {
            schema: PERSONAL_CONTEXT_SCHEMA.to_string(),
            id: "evt_deadbeef1234".to_string(),
            t_start: "2026-12-29T07:00:00.000Z".to_string(),
            t_end: "2026-12-29T07:00:02.000Z".to_string(),
            modality: "speech".to_string(),
            producer: "doravoice".to_string(),
            scene: PersonalContextScene {
                app_id: "com.google.antigravity".to_string(),
                app_name: "Antigravity".to_string(),
                window_title: Some("doravoice-rs".to_string()),
            },
            intent: "speech.dictate".to_string(),
            focus: DeicticFocusResult {
                emphasized_text: vec!["保留这段重要中文内容".to_string()],
                typed_notes: vec!["x".repeat(4000)],
                callouts: vec![],
                gesture_kinds: vec!["voice_stream".to_string()],
                surrounding_text: String::new(),
            },
            habit: None,
            redacted_count: 0,
            artifact_ref: None,
        };

        let encoded = encode_bounded_event_line(&evt).unwrap();
        assert!(encoded.len() <= DORAVOICE_EVENT_MAX_BYTES);
        let decoded: PersonalContextEvent = serde_json::from_str(encoded.trim_end()).unwrap();
        assert_eq!(
            decoded.focus.emphasized_text,
            vec!["保留这段重要中文内容".to_string()]
        );
    }

    #[test]
    fn speech_event_redacts_secret_crossing_140_char_window_title_boundary() {
        let mut utt = sample_utterance(
            "正常文本",
            "2026-12-29T07:00:00.000Z",
            "2026-12-29T07:00:01.000Z",
        );
        // Place sk-proj-... after a space so it starts at char 132 and extends past char 140
        utt.scene.window_title = format!("{} sk-proj-1234567890abcdefghijklmnop", "a".repeat(131));
        let evt = speech_event_from_utterance(&utt).unwrap();
        let title = evt.scene.window_title.unwrap_or_default();
        assert!(!title.contains("sk-proj-"), "secret prefix leaked past 140-char truncation: {title}");
        assert!(evt.redacted_count >= 1);
    }
}
