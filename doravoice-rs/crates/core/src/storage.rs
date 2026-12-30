#[cfg(feature = "sqlite")]
use crate::audio_archive::validate_playable_ogg_opus;
use crate::audio_archive::{AudioArchiveError, CaptureProfile};
#[cfg(feature = "sqlite")]
use crate::events::redact_sensitive_text;
#[cfg(feature = "sqlite")]
use crate::paths::{set_private_file_permissions, write_atomic_private, DoraVoicePaths};
use crate::paths::PathError;
use crate::utterance::{
    DoraVoiceUtterance, StatsLedger, UtteranceCues, UtteranceDerivation, UtteranceDeviceKind,
    UtteranceError, UtteranceSegment, DORAVOICE_LEXICON_SCHEMA,
};
#[cfg(feature = "sqlite")]
use crate::utterance::{
    AudioTier, HandoffSnapshot, StatsLastUtterance, StatsLifetimeBucket, StatsTodayBucket,
    UtteranceAudioMeta, UtteranceCounts, DORAVOICE_HANDOFF_SCHEMA, DORAVOICE_STATS_SCHEMA,
};
use chrono::{DateTime, Utc};
#[cfg(feature = "sqlite")]
use chrono::{NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
#[cfg(feature = "sqlite")]
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
#[cfg(feature = "sqlite")]
use std::collections::HashMap;
#[cfg(feature = "sqlite")]
use std::fs;
#[cfg(feature = "sqlite")]
use std::path::Path;
use std::path::PathBuf;
use thiserror::Error;

#[cfg(feature = "sqlite")]
use crate::schema::{SQLITE_DDL, SQLITE_PRAGMAS};
#[cfg(feature = "sqlite")]
use rusqlite::{params, params_from_iter, types::Value as SqlValue, Connection};
#[cfg(feature = "sqlite")]
use std::sync::Mutex;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("path error: {0}")]
    Path(#[from] PathError),
    #[error("utterance validation error: {0}")]
    Utterance(#[from] UtteranceError),
    #[error("audio validation error: {0}")]
    Audio(#[from] AudioArchiveError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid storage data: {0}")]
    InvalidData(String),
    #[cfg(feature = "sqlite")]
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LexiconEntry {
    pub term: String,
    pub freq: u32,
    pub sources: Vec<String>,
    pub homophones: Vec<String>,
    pub last_seen: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LexiconFile {
    pub schema: String,
    pub updated_at: String,
    pub entries: BTreeMap<String, LexiconEntry>,
}

impl Default for LexiconFile {
    fn default() -> Self {
        Self {
            schema: DORAVOICE_LEXICON_SCHEMA.to_string(),
            updated_at: "1970-01-01T00:00:00.000Z".to_string(),
            entries: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchOptions {
    pub query: String,
    pub since: Option<String>,
    pub device: Option<UtteranceDeviceKind>,
    pub app_id: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WindowOptions {
    pub around: Option<String>,
    pub radius_seconds: Option<i64>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Md,
    Jsonl,
    Csv,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub since: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub device: Option<UtteranceDeviceKind>,
    pub app_id: Option<String>,
    pub query: Option<String>,
    pub out_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InsertOutcome {
    pub inserted: bool,
    pub utterance: DoraVoiceUtterance,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DerivedTranscriptPatch {
    pub verbatim_raw: String,
    pub clean_text: String,
    pub removed_fillers: Vec<String>,
    pub cues: UtteranceCues,
    pub segments: Vec<UtteranceSegment>,
    pub derivation: UtteranceDerivation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebuildResult {
    pub rebuilt_count: usize,
    pub duration_ms: u64,
}

pub trait StorageEngine: Send + Sync {
    fn insert_utterance(
        &self,
        utterance: DoraVoiceUtterance,
        audio_ogg_opus: Option<&[u8]>,
        client_utterance_id: Option<&str>,
    ) -> Result<InsertOutcome, StorageError>;

    fn get_latest(&self, count: usize) -> Result<Vec<DoraVoiceUtterance>, StorageError>;
    fn search(&self, opts: &SearchOptions) -> Result<Vec<DoraVoiceUtterance>, StorageError>;
    fn window(&self, opts: &WindowOptions) -> Result<Vec<DoraVoiceUtterance>, StorageError>;
    fn get_by_id(&self, id: &str) -> Result<Option<DoraVoiceUtterance>, StorageError>;
    fn get_stats(&self) -> Result<StatsLedger, StorageError>;
    fn get_lexicon(&self) -> Result<LexiconFile, StorageError>;
    fn record_lexicon_terms(&self, clean_text: &str) -> Result<LexiconFile, StorageError>;
    fn record_lexicon_correction(
        &self,
        before_text: &str,
        after_text: &str,
    ) -> Result<LexiconFile, StorageError>;
    fn list_pending_cold_audio(&self) -> Result<Vec<DoraVoiceUtterance>, StorageError>;
    fn list_evictable_hot_audio(
        &self,
        older_than_ms: i64,
    ) -> Result<Vec<DoraVoiceUtterance>, StorageError>;
    fn list_utterances_by_date(
        &self,
        date_utc: &str,
    ) -> Result<Vec<DoraVoiceUtterance>, StorageError>;
    fn list_dates_needing_sync(&self) -> Result<Vec<String>, StorageError>;
    fn mark_audio_cold_archived(
        &self,
        id: &str,
        release_tag: &str,
        asset_id: i64,
    ) -> Result<(), StorageError>;
    fn mark_audio_evicted(&self, id: &str) -> Result<(), StorageError>;
    fn update_derived_transcript(
        &self,
        id: &str,
        patch: DerivedTranscriptPatch,
    ) -> Result<Option<DoraVoiceUtterance>, StorageError>;
    fn replace_hot_audio(
        &self,
        id: &str,
        audio_ogg_opus: &[u8],
        capture_profile: Option<CaptureProfile>,
    ) -> Result<Option<DoraVoiceUtterance>, StorageError>;
    fn rebuild_index_from_disk(&self) -> Result<RebuildResult, StorageError>;
    fn export_utterances(&self, opts: &ExportOptions) -> Result<String, StorageError>;
}

pub fn iso_to_utc_date(iso: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(iso) {
        return dt.with_timezone(&Utc).format("%Y-%m-%d").to_string();
    }
    Utc::now().format("%Y-%m-%d").to_string()
}

#[cfg(feature = "sqlite")]
fn strict_utc_date_from_rfc3339(iso: &str) -> Result<String, StorageError> {
    let dt = DateTime::parse_from_rfc3339(iso.trim()).map_err(|_| {
        StorageError::InvalidData(format!("invalid RFC3339 t_start timestamp: '{iso}'"))
    })?;
    Ok(dt.with_timezone(&Utc).format("%Y-%m-%d").to_string())
}

#[cfg(feature = "sqlite")]
fn assert_path_within_home(home: &Path, candidate: &Path) -> Result<(), StorageError> {
    let norm_home = home
        .canonicalize()
        .unwrap_or_else(|_| home.to_path_buf());
    let mut probe = candidate;
    let mut tail = Vec::new();
    while !probe.exists() {
        let Some(name) = probe.file_name() else {
            break;
        };
        if name == ".." || name == "." {
            return Err(StorageError::InvalidData(
                "path traversal component rejected".to_string(),
            ));
        }
        tail.push(name.to_os_string());
        match probe.parent() {
            Some(p) => probe = p,
            None => break,
        }
    }
    let mut resolved = probe
        .canonicalize()
        .unwrap_or_else(|_| probe.to_path_buf());
    for comp in tail.into_iter().rev() {
        resolved.push(comp);
    }
    if !resolved.starts_with(&norm_home) {
        return Err(StorageError::InvalidData(
            "archive path escapes DoraVoice home directory".to_string(),
        ));
    }
    Ok(())
}

pub fn iso_to_ms(iso: &str, fallback_ms: i64) -> i64 {
    DateTime::parse_from_rfc3339(iso)
        .map(|dt| dt.with_timezone(&Utc).timestamp_millis())
        .unwrap_or(fallback_ms)
}

pub fn parse_since_to_ms(since: Option<&str>, now_ms: i64) -> Option<i64> {
    let s = since?.trim().to_ascii_lowercase();
    if s.is_empty() || s == "all" {
        return None;
    }
    if let Some(unit) = s.chars().last() {
        if unit.is_ascii() {
            if let Some(num_str) = s.strip_suffix(unit) {
                if let Ok(val) = num_str.trim().parse::<i64>() {
                    let mult = match unit {
                        's' => 1_000,
                        'm' => 60_000,
                        'h' => 3_600_000,
                        'd' => 86_400_000,
                        'w' => 7 * 86_400_000,
                        _ => 0,
                    };
                    if mult > 0 {
                        return Some(now_ms - val * mult);
                    }
                }
            }
        }
    }
    DateTime::parse_from_rfc3339(&s)
        .ok()
        .map(|dt| dt.with_timezone(&Utc).timestamp_millis())
}

#[cfg(feature = "sqlite")]
fn escape_like_pattern(q: &str) -> String {
    let mut out = String::with_capacity(q.len() + 4);
    for ch in q.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    format!("%{out}%")
}

#[cfg(feature = "sqlite")]
fn csv_escape(s: &str) -> String {
    if s.contains('"') || s.contains(',') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

#[cfg(feature = "sqlite")]
fn collect_jsonl_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), std::io::Error> {
    if !dir.exists() {
        return Ok(());
    }
    let mut entries = Vec::new();
    for ent_res in fs::read_dir(dir)? {
        entries.push(ent_res?);
    }
    entries.sort_by_key(|e| e.file_name());
    for ent in entries {
        let ft = ent.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let p = ent.path();
        if ft.is_dir() {
            collect_jsonl_files(&p, out)?;
        } else if ft.is_file() && p.extension().and_then(|s| s.to_str()) == Some("jsonl") {
            out.push(p);
        }
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
fn tokenize_lexicon_terms(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            cur.push(ch);
        } else if !cur.is_empty() {
            if cur.chars().count() >= 2 && cur.chars().any(|c| c.is_alphabetic()) {
                terms.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
    }
    if !cur.is_empty() && cur.chars().count() >= 2 && cur.chars().any(|c| c.is_alphabetic()) {
        terms.push(cur);
    }
    terms
}

#[cfg(feature = "sqlite")]
pub struct SqliteStorageEngine {
    paths: DoraVoicePaths,
    conn: Mutex<Connection>,
    lexicon_lock: Mutex<()>,
}

#[cfg(feature = "sqlite")]
impl SqliteStorageEngine {
    pub fn open(paths: DoraVoicePaths) -> Result<Self, StorageError> {
        paths.ensure_layout()?;
        let db_path = paths.index_sqlite_path();
        let conn = Connection::open(&db_path)?;
        for pragma in SQLITE_PRAGMAS {
            conn.execute_batch(pragma)?;
        }
        conn.execute_batch(SQLITE_DDL)?;
        set_private_file_permissions(&db_path)?;
        let engine = Self {
            paths,
            conn: Mutex::new(conn),
            lexicon_lock: Mutex::new(()),
        };
        {
            let mut guard = engine.conn.lock().unwrap_or_else(|e| e.into_inner());
            engine.flush_pending_jsonl_locked(&mut guard)?;
        }
        Ok(engine)
    }

    /// Idempotent upsert-by-id flush of `jsonl_pending` grouped by UTC date.
    /// Guarantees atomic day-file replacement and zero duplicate lines on retry/crash recovery.
    fn flush_pending_jsonl_locked(&self, conn: &mut Connection) -> Result<usize, StorageError> {
        let pending: Vec<(String, String, String)> = {
            let mut stmt =
                conn.prepare("SELECT id, date_utc, raw_json FROM jsonl_pending ORDER BY rowid ASC")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };
        if pending.is_empty() {
            return Ok(0);
        }

        let mut by_date: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for (id, date_utc, raw_json) in pending {
            by_date.entry(date_utc).or_default().push((id, raw_json));
        }

        let mut flushed = 0usize;
        for (date_utc, items) in by_date {
            let jsonl_path = self.paths.utterances_jsonl_path(&date_utc);
            assert_path_within_home(&self.paths.home_dir, &jsonl_path)?;

            let mut updates: HashMap<String, String> = HashMap::new();
            let mut ordered_ids: Vec<String> = Vec::new();
            for (id, raw) in &items {
                if !updates.contains_key(id) {
                    ordered_ids.push(id.clone());
                }
                updates.insert(id.clone(), raw.clone());
            }

            let mut out_lines: Vec<String> = Vec::new();
            let mut replaced_ids: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            if jsonl_path.exists() {
                let existing = fs::read_to_string(&jsonl_path)?;
                for line in existing.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(parsed) = DoraVoiceUtterance::from_json_str(trimmed) {
                        if let Some(new_raw) = updates.get(&parsed.id) {
                            if replaced_ids.insert(parsed.id) {
                                out_lines.push(new_raw.clone());
                            }
                            continue;
                        }
                    }
                    out_lines.push(trimmed.to_string());
                }
            }
            for id in &ordered_ids {
                if !replaced_ids.contains(id) {
                    if let Some(new_raw) = updates.get(id) {
                        out_lines.push(new_raw.clone());
                    }
                }
            }

            let mut body = out_lines.join("\n");
            if !body.is_empty() {
                body.push('\n');
            }
            write_atomic_private(&jsonl_path, body.as_bytes())?;

            for id in &ordered_ids {
                conn.execute("DELETE FROM jsonl_pending WHERE id = ?1", params![id])?;
                flushed += 1;
            }
        }
        Ok(flushed)
    }

    pub fn paths(&self) -> &DoraVoicePaths {
        &self.paths
    }

    pub fn read_handoff_latest(&self) -> Result<Option<HandoffSnapshot>, StorageError> {
        let path = self.paths.handoff_latest_path();
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(path)?;
        Ok(Some(serde_json::from_str(&raw)?))
    }

    fn insert_row_tx(
        tx: &rusqlite::Transaction<'_>,
        stored: &DoraVoiceUtterance,
        client_utterance_id: Option<&str>,
    ) -> Result<(), StorageError> {
        let raw_json = stored.to_sanitized_json_string()?;
        let now_ms = Utc::now().timestamp_millis();
        let t_start_ms = iso_to_ms(&stored.t_start, now_ms);
        let t_end_ms = iso_to_ms(&stored.t_end, t_start_ms);

        let (fts_clean, _) = redact_sensitive_text(&stored.clean_text);
        let (fts_raw, _) = redact_sensitive_text(&stored.verbatim_raw);
        let (fts_app_name, _) = redact_sensitive_text(&stored.scene.app_name);
        let (fts_title, _) = redact_sensitive_text(&stored.scene.window_title);

        let removed_fillers_json = serde_json::to_string(&stored.removed_fillers)?;
        let segments_json = serde_json::to_string(&stored.segments)?;

        tx.execute(
            "INSERT INTO utterances (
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
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8,
                ?9, ?10, ?11,
                ?12, ?13, ?14, ?15,
                ?16, ?17, ?18,
                ?19, ?20, ?21,
                ?22, ?23,
                ?24, ?25, ?26, ?27,
                ?28, ?29,
                ?30, ?31, ?32
            )",
            params![
                stored.id,
                stored.schema,
                stored.t_start,
                stored.t_end,
                stored.ingested_at,
                t_start_ms,
                t_end_ms,
                stored.duration_ms as i64,
                stored.device.kind.as_str(),
                stored.device.model,
                stored.output_action.as_str(),
                stored.scene.state.as_str(),
                stored.scene.app_id,
                stored.scene.app_name,
                stored.scene.window_title,
                stored.verbatim_raw,
                stored.clean_text,
                removed_fillers_json,
                if stored.cues.self_corrected { 1i64 } else { 0i64 },
                stored.cues.max_pause_ms as i64,
                segments_json,
                stored.counts.verbatim_chars as i64,
                stored.counts.clean_chars as i64,
                stored.audio.tier.as_str(),
                stored.audio.local_rel_path,
                stored.audio.sha256,
                stored.audio.bytes as i64,
                stored.audio.github_release_tag,
                stored.audio.github_asset_id,
                stored.redacted_count as i64,
                client_utterance_id,
                raw_json,
            ],
        )?;

        tx.execute(
            "INSERT INTO utterances_fts (id, clean_text, verbatim_raw, app_name, window_title)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![stored.id, fts_clean, fts_raw, fts_app_name, fts_title],
        )?;

        Ok(())
    }

    fn compute_stats_locked(&self, conn: &Connection) -> Result<StatsLedger, StorageError> {
        let now = Utc::now();
        let today_utc = now.format("%Y-%m-%d").to_string();
        let today_date =
            NaiveDate::parse_from_str(&today_utc, "%Y-%m-%d").unwrap_or_else(|_| now.date_naive());
        let today_start_ms = Utc
            .from_utc_datetime(&today_date.and_hms_opt(0, 0, 0).unwrap())
            .timestamp_millis();
        let today_end_ms = today_start_ms + 86_400_000;

        let mut last_stmt = conn.prepare(
            "SELECT id, clean_chars, verbatim_chars, duration_ms, t_end
             FROM utterances
             ORDER BY t_end_ms DESC, t_start_ms DESC, rowid DESC
             LIMIT 1",
        )?;
        let last_utterance = last_stmt
            .query_row([], |row| {
                Ok(StatsLastUtterance {
                    id: row.get(0)?,
                    clean_chars: row.get::<_, i64>(1)?.max(0) as usize,
                    verbatim_chars: row.get::<_, i64>(2)?.max(0) as usize,
                    duration_ms: row.get::<_, i64>(3)?.max(0) as u64,
                    t_end: row.get(4)?,
                })
            })
            .ok();

        let today = conn.query_row(
            "SELECT
                COUNT(*),
                COALESCE(SUM(clean_chars), 0),
                COALESCE(SUM(verbatim_chars), 0),
                COALESCE(SUM(duration_ms), 0)
             FROM utterances
             WHERE t_start_ms >= ?1 AND t_start_ms < ?2",
            params![today_start_ms, today_end_ms],
            |row| {
                Ok(StatsTodayBucket {
                    date_utc: today_utc.clone(),
                    utterances: row.get::<_, i64>(0)?.max(0) as u64,
                    clean_chars: row.get::<_, i64>(1)?.max(0) as u64,
                    verbatim_chars: row.get::<_, i64>(2)?.max(0) as u64,
                    duration_ms: row.get::<_, i64>(3)?.max(0) as u64,
                })
            },
        )?;

        let lifetime = conn.query_row(
            "SELECT
                COUNT(*),
                COALESCE(SUM(clean_chars), 0),
                COALESCE(SUM(verbatim_chars), 0),
                COALESCE(SUM(duration_ms), 0)
             FROM utterances",
            [],
            |row| {
                Ok(StatsLifetimeBucket {
                    utterances: row.get::<_, i64>(0)?.max(0) as u64,
                    clean_chars: row.get::<_, i64>(1)?.max(0) as u64,
                    verbatim_chars: row.get::<_, i64>(2)?.max(0) as u64,
                    duration_ms: row.get::<_, i64>(3)?.max(0) as u64,
                })
            },
        )?;

        Ok(StatsLedger {
            schema: DORAVOICE_STATS_SCHEMA.to_string(),
            updated_at: now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            last_utterance,
            today,
            lifetime,
        })
    }

    fn write_stats_locked(&self, conn: &Connection) -> Result<StatsLedger, StorageError> {
        let ledger = self.compute_stats_locked(conn)?;
        let json = serde_json::to_string_pretty(&ledger)?;
        write_atomic_private(&self.paths.stats_path(), json.as_bytes())?;
        Ok(ledger)
    }

    fn latest_non_empty_utterance_locked(
        &self,
        conn: &Connection,
    ) -> Result<Option<DoraVoiceUtterance>, StorageError> {
        let mut stmt = conn.prepare(
            "SELECT raw_json FROM utterances
             WHERE clean_text != ''
             ORDER BY t_end_ms DESC, t_start_ms DESC, rowid DESC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let raw: String = row.get(0)?;
            if let Ok(utt) = DoraVoiceUtterance::from_json_str(&raw) {
                if !utt.clean_text.trim().is_empty() {
                    return Ok(Some(utt));
                }
            }
        }
        Ok(None)
    }

    fn repair_sidecars_on_idempotent_hit_locked(
        &self,
        conn: &Connection,
        existing: &DoraVoiceUtterance,
    ) -> Result<(), StorageError> {
        self.write_stats_locked(conn)?;
        if !existing.clean_text.trim().is_empty() {
            let latest = self.latest_non_empty_utterance_locked(conn)?;
            let is_latest = latest.as_ref().map(|u| u.id.as_str()) == Some(existing.id.as_str());
            match self.read_handoff_latest() {
                Ok(Some(snap)) => {
                    if is_latest
                        && (snap.utterance.id != existing.id
                            || snap.utterance.clean_text != existing.clean_text)
                    {
                        self.write_handoff_locked(existing)?;
                    }
                }
                Ok(None) | Err(_) => {
                    if let Some(target) = latest.as_ref() {
                        self.write_handoff_locked(target)?;
                    } else {
                        self.write_handoff_locked(existing)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn write_handoff_locked(&self, stored: &DoraVoiceUtterance) -> Result<(), StorageError> {
        if stored.clean_text.trim().is_empty() {
            return Ok(());
        }
        let snap = HandoffSnapshot {
            schema: DORAVOICE_HANDOFF_SCHEMA.to_string(),
            updated_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            utterance: stored.clone(),
        };
        let json = serde_json::to_string_pretty(&snap)?;
        write_atomic_private(&self.paths.handoff_latest_path(), json.as_bytes())?;
        Ok(())
    }

    fn update_audio_state<F>(&self, id: &str, updater: F) -> Result<(), StorageError>
    where
        F: FnOnce(&mut DoraVoiceUtterance),
    {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let raw_opt: Option<String> = conn
            .query_row(
                "SELECT raw_json FROM utterances WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .ok();
        let Some(raw) = raw_opt else {
            return Ok(());
        };
        let mut utt = DoraVoiceUtterance::from_json_str(&raw)?;
        updater(&mut utt);
        let updated_json = utt.to_sanitized_json_string()?;

        let date_utc = strict_utc_date_from_rfc3339(&utt.t_start)?;
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE utterances
             SET audio_tier = ?1,
                 audio_local_rel_path = ?2,
                 audio_github_release_tag = ?3,
                 audio_github_asset_id = ?4,
                 raw_json = ?5
             WHERE id = ?6",
            params![
                utt.audio.tier.as_str(),
                utt.audio.local_rel_path,
                utt.audio.github_release_tag,
                utt.audio.github_asset_id,
                updated_json,
                id,
            ],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO jsonl_pending (id, date_utc, raw_json) VALUES (?1, ?2, ?3)",
            params![id, date_utc, updated_json],
        )?;
        tx.commit()?;

        self.flush_pending_jsonl_locked(&mut conn)?;
        Ok(())
    }

    fn read_lexicon_unlocked(&self) -> LexiconFile {
        let path = self.paths.lexicon_path();
        if path.exists() {
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(parsed) = serde_json::from_str::<LexiconFile>(&raw) {
                    if parsed.schema == DORAVOICE_LEXICON_SCHEMA {
                        return parsed;
                    }
                }
            }
        }
        LexiconFile::default()
    }

    fn upsert_lexicon_entry(
        entries: &mut BTreeMap<String, LexiconEntry>,
        term: &str,
        source: &str,
        now_iso: &str,
        homophone: Option<&str>,
    ) {
        if let Some(existing) = entries.get_mut(term) {
            existing.freq += 1;
            existing.last_seen = now_iso.to_string();
            if !existing.sources.iter().any(|s| s == source) {
                existing.sources.push(source.to_string());
            }
            if let Some(h) = homophone {
                if h != term && !existing.homophones.iter().any(|x| x == h) {
                    existing.homophones.push(h.to_string());
                }
            }
        } else {
            let mut homophones = Vec::new();
            if let Some(h) = homophone {
                if h != term {
                    homophones.push(h.to_string());
                }
            }
            entries.insert(
                term.to_string(),
                LexiconEntry {
                    term: term.to_string(),
                    freq: 1,
                    sources: vec![source.to_string()],
                    homophones,
                    last_seen: now_iso.to_string(),
                },
            );
        }
    }
}

#[cfg(feature = "sqlite")]
impl StorageEngine for SqliteStorageEngine {
    fn insert_utterance(
        &self,
        utterance: DoraVoiceUtterance,
        audio_ogg_opus: Option<&[u8]>,
        client_utterance_id: Option<&str>,
    ) -> Result<InsertOutcome, StorageError> {
        utterance.validate()?;
        if !DoraVoicePaths::is_safe_id_component(&utterance.id) {
            return Err(StorageError::InvalidData(format!(
                "unsafe utterance id: '{}'",
                utterance.id
            )));
        }
        let date_utc = strict_utc_date_from_rfc3339(&utterance.t_start)?;
        let jsonl_path = self.paths.utterances_jsonl_path(&date_utc);
        assert_path_within_home(&self.paths.home_dir, &jsonl_path)?;

        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        self.flush_pending_jsonl_locked(&mut conn)?;

        if let Some(cid) = client_utterance_id {
            if let Ok(raw) = conn.query_row(
                "SELECT raw_json FROM utterances WHERE client_utterance_id = ?1",
                params![cid],
                |r| r.get::<_, String>(0),
            ) {
                let existing = DoraVoiceUtterance::from_json_str(&raw)?;
                self.repair_sidecars_on_idempotent_hit_locked(&conn, &existing)?;
                return Ok(InsertOutcome {
                    inserted: false,
                    utterance: existing,
                });
            }
        }

        if let Ok(raw) = conn.query_row(
            "SELECT raw_json FROM utterances WHERE id = ?1",
            params![utterance.id],
            |r| r.get::<_, String>(0),
        ) {
            let existing = DoraVoiceUtterance::from_json_str(&raw)?;
            self.repair_sidecars_on_idempotent_hit_locked(&conn, &existing)?;
            return Ok(InsertOutcome {
                inserted: false,
                utterance: existing,
            });
        }

        let mut stored = utterance;

        if let Some(bytes) = audio_ogg_opus {
            if !bytes.is_empty() {
                validate_playable_ogg_opus(bytes)?;
                let sha_hex = hex::encode(Sha256::digest(bytes));
                let rel_path = DoraVoicePaths::hot_audio_rel_path(&date_utc, &stored.id);
                let abs_path = self.paths.hot_audio_path(&date_utc, &stored.id);
                assert_path_within_home(&self.paths.home_dir, &abs_path)?;
                write_atomic_private(&abs_path, bytes)?;
                stored.audio = UtteranceAudioMeta {
                    tier: AudioTier::HotLocal,
                    local_rel_path: Some(rel_path),
                    sha256: sha_hex,
                    bytes: bytes.len() as u64,
                    github_release_tag: stored.audio.github_release_tag.clone(),
                    github_asset_id: stored.audio.github_asset_id,
                    capture_profile: stored.audio.capture_profile.clone(),
                    is_preview_audio: stored.audio.is_preview_audio,
                };
            }
        }

        let sanitized_line = stored.to_sanitized_json_string()?;
        let tx = conn.transaction()?;
        Self::insert_row_tx(&tx, &stored, client_utterance_id)?;
        tx.execute(
            "INSERT OR REPLACE INTO jsonl_pending (id, date_utc, raw_json) VALUES (?1, ?2, ?3)",
            params![stored.id, date_utc, sanitized_line],
        )?;
        tx.commit()?;
        set_private_file_permissions(&self.paths.index_sqlite_path())?;

        self.flush_pending_jsonl_locked(&mut conn)?;
        self.write_stats_locked(&conn)?;
        self.write_handoff_locked(&stored)?;

        Ok(InsertOutcome {
            inserted: true,
            utterance: stored,
        })
    }

    fn get_latest(&self, count: usize) -> Result<Vec<DoraVoiceUtterance>, StorageError> {
        let limit = count.clamp(1, 1000) as i64;
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT raw_json
             FROM utterances
             ORDER BY t_end_ms DESC, t_start_ms DESC, rowid DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(DoraVoiceUtterance::from_json_str(&row?)?);
        }
        Ok(out)
    }

    fn search(&self, opts: &SearchOptions) -> Result<Vec<DoraVoiceUtterance>, StorageError> {
        let q = opts.query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let limit = opts.limit.unwrap_or(50).clamp(1, 1000) as i64;
        let now_ms = Utc::now().timestamp_millis();
        let since_ms = parse_since_to_ms(opts.since.as_deref(), now_ms);

        let mut conditions: Vec<String> = Vec::new();
        let mut bind_params: Vec<SqlValue> = Vec::new();

        if q.chars().count() >= 3 {
            let escaped = q.replace('"', "\"\"");
            let phrase = format!("\"{escaped}\"");
            conditions.push("utterances_fts MATCH ?".to_string());
            bind_params.push(SqlValue::Text(phrase));
        } else {
            let pat = escape_like_pattern(q);
            conditions.push(
                "(f.clean_text LIKE ? ESCAPE '\\' OR f.verbatim_raw LIKE ? ESCAPE '\\' OR f.app_name LIKE ? ESCAPE '\\' OR f.window_title LIKE ? ESCAPE '\\')"
                    .to_string(),
            );
            bind_params.push(SqlValue::Text(pat.clone()));
            bind_params.push(SqlValue::Text(pat.clone()));
            bind_params.push(SqlValue::Text(pat.clone()));
            bind_params.push(SqlValue::Text(pat));
        }

        if let Some(ms) = since_ms {
            conditions.push("u.t_start_ms >= ?".to_string());
            bind_params.push(SqlValue::Integer(ms));
        }
        if let Some(dev) = opts.device {
            conditions.push("u.device_kind = ?".to_string());
            bind_params.push(SqlValue::Text(dev.as_str().to_string()));
        }
        if let Some(app_id) = &opts.app_id {
            conditions.push("u.app_id = ?".to_string());
            bind_params.push(SqlValue::Text(app_id.clone()));
        }

        bind_params.push(SqlValue::Integer(limit));

        let sql = format!(
            "SELECT u.raw_json
             FROM utterances_fts f
             JOIN utterances u ON u.id = f.id
             WHERE {}
             ORDER BY u.t_start_ms DESC, u.rowid DESC
             LIMIT ?",
            conditions.join(" AND ")
        );

        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind_params), |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(DoraVoiceUtterance::from_json_str(&row?)?);
        }
        Ok(out)
    }

    fn window(&self, opts: &WindowOptions) -> Result<Vec<DoraVoiceUtterance>, StorageError> {
        let limit = opts.limit.unwrap_or(200).clamp(1, 2000) as i64;
        let now_ms = Utc::now().timestamp_millis();
        let (start_bound_ms, end_bound_ms) = if let Some(around) = &opts.around {
            let center_ms = iso_to_ms(around, now_ms);
            let radius_ms = opts.radius_seconds.unwrap_or(30).max(0) * 1000;
            (center_ms - radius_ms, center_ms + radius_ms)
        } else {
            let from_ms = opts.from.as_deref().map(|s| iso_to_ms(s, 0)).unwrap_or(0);
            let to_ms = opts
                .to
                .as_deref()
                .map(|s| iso_to_ms(s, i64::MAX))
                .unwrap_or(i64::MAX);
            (from_ms, to_ms)
        };

        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT raw_json
             FROM utterances
             WHERE t_end_ms >= ?1 AND t_start_ms <= ?2
             ORDER BY t_start_ms ASC, rowid ASC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![start_bound_ms, end_bound_ms, limit], |r| {
            r.get::<_, String>(0)
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(DoraVoiceUtterance::from_json_str(&row?)?);
        }
        Ok(out)
    }

    fn get_by_id(&self, id: &str) -> Result<Option<DoraVoiceUtterance>, StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let raw_opt: Option<String> = conn
            .query_row(
                "SELECT raw_json FROM utterances WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .ok();
        match raw_opt {
            Some(raw) => Ok(Some(DoraVoiceUtterance::from_json_str(&raw)?)),
            None => Ok(None),
        }
    }

    fn get_stats(&self) -> Result<StatsLedger, StorageError> {
        let today_utc = Utc::now().format("%Y-%m-%d").to_string();
        let stats_path = self.paths.stats_path();
        if stats_path.exists() {
            if let Ok(raw) = fs::read_to_string(&stats_path) {
                if let Ok(parsed) = serde_json::from_str::<StatsLedger>(&raw) {
                    if parsed.schema == DORAVOICE_STATS_SCHEMA && parsed.today.date_utc == today_utc
                    {
                        return Ok(parsed);
                    }
                }
            }
        }
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        self.compute_stats_locked(&conn)
    }

    fn get_lexicon(&self) -> Result<LexiconFile, StorageError> {
        Ok(self.read_lexicon_unlocked())
    }

    fn record_lexicon_terms(&self, clean_text: &str) -> Result<LexiconFile, StorageError> {
        let _guard = self.lexicon_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut lex = self.read_lexicon_unlocked();
        let now_iso = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        for term in tokenize_lexicon_terms(clean_text) {
            Self::upsert_lexicon_entry(&mut lex.entries, &term, "natural", &now_iso, None);
        }
        lex.updated_at = now_iso;
        let json = serde_json::to_string_pretty(&lex)?;
        write_atomic_private(&self.paths.lexicon_path(), json.as_bytes())?;
        Ok(lex)
    }

    fn record_lexicon_correction(
        &self,
        before_text: &str,
        after_text: &str,
    ) -> Result<LexiconFile, StorageError> {
        let _guard = self.lexicon_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut lex = self.read_lexicon_unlocked();
        let now_iso = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let before_terms = tokenize_lexicon_terms(before_text);
        let after_terms = tokenize_lexicon_terms(after_text);

        let mut prefix = 0usize;
        let min_len = before_terms.len().min(after_terms.len());
        while prefix < min_len && before_terms[prefix] == after_terms[prefix] {
            prefix += 1;
        }
        let mut b_end = before_terms.len();
        let mut a_end = after_terms.len();
        while b_end > prefix && a_end > prefix && before_terms[b_end - 1] == after_terms[a_end - 1] {
            b_end -= 1;
            a_end -= 1;
        }

        let b_diff = &before_terms[prefix..b_end];
        let a_diff = &after_terms[prefix..a_end];
        if a_diff.len() == 1 {
            let wrong = b_diff.first().map(|s| s.as_str());
            Self::upsert_lexicon_entry(&mut lex.entries, &a_diff[0], "correction", &now_iso, wrong);
        } else {
            for (idx, term) in a_diff.iter().enumerate() {
                let wrong = b_diff.get(idx).map(|s| s.as_str());
                Self::upsert_lexicon_entry(&mut lex.entries, term, "correction", &now_iso, wrong);
            }
        }

        lex.updated_at = now_iso;
        let json = serde_json::to_string_pretty(&lex)?;
        write_atomic_private(&self.paths.lexicon_path(), json.as_bytes())?;
        Ok(lex)
    }

    fn list_pending_cold_audio(&self) -> Result<Vec<DoraVoiceUtterance>, StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT raw_json
             FROM utterances
             WHERE audio_bytes > 0
               AND audio_tier = 'hot_local'
               AND (audio_github_asset_id IS NULL OR audio_github_asset_id <= 0)
             ORDER BY t_start_ms ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(DoraVoiceUtterance::from_json_str(&row?)?);
        }
        Ok(out)
    }

    fn list_evictable_hot_audio(
        &self,
        older_than_ms: i64,
    ) -> Result<Vec<DoraVoiceUtterance>, StorageError> {
        let cutoff_ms = Utc::now().timestamp_millis() - older_than_ms;
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT raw_json
             FROM utterances
             WHERE audio_tier = 'hot_local'
               AND audio_local_rel_path IS NOT NULL
               AND t_start_ms <= ?1
             ORDER BY t_start_ms ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![cutoff_ms], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(DoraVoiceUtterance::from_json_str(&row?)?);
        }
        Ok(out)
    }

    fn list_utterances_by_date(
        &self,
        date_utc: &str,
    ) -> Result<Vec<DoraVoiceUtterance>, StorageError> {
        let Ok(date) = NaiveDate::parse_from_str(date_utc, "%Y-%m-%d") else {
            return Ok(Vec::new());
        };
        let start_ms = Utc
            .from_utc_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
            .timestamp_millis();
        let end_ms = start_ms + 86_400_000;
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT raw_json
             FROM utterances
             WHERE t_start_ms >= ?1 AND t_start_ms < ?2
             ORDER BY t_start_ms ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![start_ms, end_ms], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(DoraVoiceUtterance::from_json_str(&row?)?);
        }
        Ok(out)
    }

    fn list_dates_needing_sync(&self) -> Result<Vec<String>, StorageError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT DISTINCT substr(t_start, 1, 10) AS date_utc
             FROM utterances
             ORDER BY date_utc ASC",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let d = row?;
            if NaiveDate::parse_from_str(&d, "%Y-%m-%d").is_ok() {
                out.push(d);
            }
        }
        Ok(out)
    }

    fn mark_audio_cold_archived(
        &self,
        id: &str,
        release_tag: &str,
        asset_id: i64,
    ) -> Result<(), StorageError> {
        let tag = release_tag.to_string();
        self.update_audio_state(id, |utt| {
            utt.audio.github_release_tag = Some(tag);
            utt.audio.github_asset_id = Some(asset_id);
            if utt.audio.local_rel_path.is_none() {
                utt.audio.tier = AudioTier::ColdGithub;
            }
        })
    }

    fn mark_audio_evicted(&self, id: &str) -> Result<(), StorageError> {
        self.update_audio_state(id, |utt| {
            utt.audio.tier = AudioTier::ColdGithub;
            utt.audio.local_rel_path = None;
        })
    }

    fn update_derived_transcript(
        &self,
        id: &str,
        patch: DerivedTranscriptPatch,
    ) -> Result<Option<DoraVoiceUtterance>, StorageError> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let raw_opt: Option<String> = conn
            .query_row(
                "SELECT raw_json FROM utterances WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .ok();
        let Some(raw) = raw_opt else {
            return Ok(None);
        };
        let existing = DoraVoiceUtterance::from_json_str(&raw)?;
        let next_revision = if patch.derivation.revision > 0 {
            patch.derivation.revision
        } else {
            existing.derivation.as_ref().map(|d| d.revision).unwrap_or(1) + 1
        };

        let mut next = existing;
        // Preserve immutable raw anchors: id, schema, t_start, t_end, ingested_at, duration_ms, device, output_action, scene, audio
        next.verbatim_raw = patch.verbatim_raw;
        next.clean_text = patch.clean_text;
        next.removed_fillers = patch.removed_fillers;
        next.cues = patch.cues;
        next.segments = patch.segments;
        next.counts = UtteranceCounts {
            verbatim_chars: next.verbatim_raw.chars().count(),
            clean_chars: next.clean_text.chars().count(),
        };
        next.derivation = Some(UtteranceDerivation {
            asr_model: patch.derivation.asr_model,
            refine_model: patch.derivation.refine_model,
            derived_at: if patch.derivation.derived_at.is_empty() {
                Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            } else {
                patch.derivation.derived_at
            },
            revision: next_revision,
        });

        let updated_json = next.to_sanitized_json_string()?;
        let (fts_clean, _) = redact_sensitive_text(&next.clean_text);
        let (fts_raw, _) = redact_sensitive_text(&next.verbatim_raw);
        let (fts_app, _) = redact_sensitive_text(&next.scene.app_name);
        let (fts_title, _) = redact_sensitive_text(&next.scene.window_title);

        let date_utc = strict_utc_date_from_rfc3339(&next.t_start)?;
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE utterances
             SET verbatim_raw = ?1,
                 clean_text = ?2,
                 removed_fillers_json = ?3,
                 self_corrected = ?4,
                 max_pause_ms = ?5,
                 segments_json = ?6,
                 verbatim_chars = ?7,
                 clean_chars = ?8,
                 raw_json = ?9
             WHERE id = ?10",
            params![
                next.verbatim_raw,
                next.clean_text,
                serde_json::to_string(&next.removed_fillers)?,
                if next.cues.self_corrected { 1i64 } else { 0i64 },
                next.cues.max_pause_ms as i64,
                serde_json::to_string(&next.segments)?,
                next.counts.verbatim_chars as i64,
                next.counts.clean_chars as i64,
                updated_json,
                id,
            ],
        )?;
        tx.execute("DELETE FROM utterances_fts WHERE id = ?1", params![id])?;
        tx.execute(
            "INSERT INTO utterances_fts (id, clean_text, verbatim_raw, app_name, window_title)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, fts_clean, fts_raw, fts_app, fts_title],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO jsonl_pending (id, date_utc, raw_json) VALUES (?1, ?2, ?3)",
            params![id, date_utc, updated_json],
        )?;
        tx.commit()?;

        self.flush_pending_jsonl_locked(&mut conn)?;
        self.write_stats_locked(&conn)?;

        let handoff_path = self.paths.handoff_latest_path();
        if handoff_path.exists() {
            if let Ok(raw_h) = fs::read_to_string(&handoff_path) {
                if let Ok(snap) = serde_json::from_str::<HandoffSnapshot>(&raw_h) {
                    if snap.utterance.id == id {
                        self.write_handoff_locked(&next)?;
                    }
                }
            }
        }

        Ok(Some(next))
    }

    fn replace_hot_audio(
        &self,
        id: &str,
        audio_ogg_opus: &[u8],
        capture_profile: Option<CaptureProfile>,
    ) -> Result<Option<DoraVoiceUtterance>, StorageError> {
        if audio_ogg_opus.is_empty() {
            return Ok(None);
        }
        if !DoraVoicePaths::is_safe_id_component(id) {
            return Err(StorageError::InvalidData(format!(
                "unsafe utterance id: '{id}'"
            )));
        }
        validate_playable_ogg_opus(audio_ogg_opus)?;
        let sha_hex = hex::encode(Sha256::digest(audio_ogg_opus));

        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        self.flush_pending_jsonl_locked(&mut conn)?;
        let raw_opt: Option<String> = conn
            .query_row(
                "SELECT raw_json FROM utterances WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .ok();
        let Some(raw) = raw_opt else {
            return Ok(None);
        };
        let mut next = DoraVoiceUtterance::from_json_str(&raw)?;

        // Enforce immutability of already-archived canonical or upgraded raw audio.
        let is_already_upgraded = next
            .audio
            .local_rel_path
            .as_deref()
            .map(|p| p.ends_with("_hq.opus"))
            .unwrap_or(false);
        if next.audio.tier != AudioTier::None && !next.audio.sha256.is_empty() {
            if next.audio.sha256 == sha_hex {
                return Ok(Some(next));
            }
            if !next.audio.is_preview_audio || is_already_upgraded {
                return Err(StorageError::InvalidData(
                    "immutable_audio_cannot_be_overwritten".to_string(),
                ));
            }
        }

        let date_utc = strict_utc_date_from_rfc3339(&next.t_start)?;
        let old_rel_path = next.audio.local_rel_path.clone();
        // Write upgraded archive to a fresh path so we never overwrite an existing file before commit.
        let (rel_path, abs_path) = if old_rel_path.is_some() {
            (
                DoraVoicePaths::hot_audio_upgraded_rel_path(&date_utc, &next.id),
                self.paths.hot_audio_upgraded_path(&date_utc, &next.id),
            )
        } else {
            (
                DoraVoicePaths::hot_audio_rel_path(&date_utc, &next.id),
                self.paths.hot_audio_path(&date_utc, &next.id),
            )
        };
        assert_path_within_home(&self.paths.home_dir, &abs_path)?;
        write_atomic_private(&abs_path, audio_ogg_opus)?;

        next.audio = UtteranceAudioMeta {
            tier: AudioTier::HotLocal,
            local_rel_path: Some(rel_path.clone()),
            sha256: sha_hex,
            bytes: audio_ogg_opus.len() as u64,
            github_release_tag: None,
            github_asset_id: None,
            capture_profile: capture_profile.or(next.audio.capture_profile),
            is_preview_audio: false,
        };
        let updated_json = next.to_sanitized_json_string()?;

        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE utterances
             SET audio_tier = ?1,
                 audio_local_rel_path = ?2,
                 audio_sha256 = ?3,
                 audio_bytes = ?4,
                 audio_github_release_tag = NULL,
                 audio_github_asset_id = NULL,
                 raw_json = ?5
             WHERE id = ?6",
            params![
                next.audio.tier.as_str(),
                next.audio.local_rel_path,
                next.audio.sha256,
                next.audio.bytes as i64,
                updated_json,
                id,
            ],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO jsonl_pending (id, date_utc, raw_json) VALUES (?1, ?2, ?3)",
            params![id, date_utc, updated_json],
        )?;
        tx.commit()?;

        self.flush_pending_jsonl_locked(&mut conn)?;
        if let Some(old_rel) = old_rel_path {
            if old_rel != rel_path {
                let old_abs = self.paths.home_dir.join(&old_rel);
                if assert_path_within_home(&self.paths.home_dir, &old_abs).is_ok() {
                    let _ = fs::remove_file(&old_abs);
                }
            }
        }
        Ok(Some(next))
    }

    fn rebuild_index_from_disk(&self) -> Result<RebuildResult, StorageError> {
        let start = std::time::Instant::now();
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        // Flush any committed-but-unflushed JSONL rows before rebuilding from disk.
        self.flush_pending_jsonl_locked(&mut conn)?;

        let existing_cids: HashMap<String, Option<String>> = {
            let mut stmt = conn.prepare("SELECT id, client_utterance_id FROM utterances")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?;
            let mut map = HashMap::new();
            for row in rows {
                let (id, cid) = row?;
                map.insert(id, cid);
            }
            map
        };

        let mut files = Vec::new();
        collect_jsonl_files(&self.paths.utterances_dir(), &mut files)?;

        let mut by_id = HashMap::<String, DoraVoiceUtterance>::new();
        for file in files {
            let content = fs::read_to_string(&file)?;
            for (line_no, line) in content.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let utt = DoraVoiceUtterance::from_json_str(trimmed).map_err(|err| {
                    StorageError::InvalidData(format!(
                        "corrupt jsonl line {} in {}: {err}",
                        line_no + 1,
                        file.display()
                    ))
                })?;
                by_id.insert(utt.id.clone(), utt);
            }
        }

        if existing_cids.keys().any(|id| !by_id.contains_key(id)) {
            return Err(StorageError::InvalidData(
                "disk_jsonl_missing_indexed_rows".to_string(),
            ));
        }

        let tx = conn.transaction()?;
        tx.execute("DELETE FROM utterances_fts", [])?;
        tx.execute("DELETE FROM utterances", [])?;
        for stored in by_id.values() {
            let cid = existing_cids
                .get(&stored.id)
                .and_then(|opt| opt.as_deref());
            Self::insert_row_tx(&tx, stored, cid)?;
        }
        tx.commit()?;
        self.write_stats_locked(&conn)?;

        Ok(RebuildResult {
            rebuilt_count: by_id.len(),
            duration_ms: start.elapsed().as_millis() as u64,
        })
    }

    fn export_utterances(&self, opts: &ExportOptions) -> Result<String, StorageError> {
        let now_ms = Utc::now().timestamp_millis();
        let since_ms = parse_since_to_ms(opts.since.as_deref(), now_ms);
        let from_ms = opts.from.as_deref().map(|s| iso_to_ms(s, 0));
        let to_ms = opts.to.as_deref().map(|s| iso_to_ms(s, i64::MAX));

        let rows: Vec<DoraVoiceUtterance> = if let Some(q) = opts.query.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            self.search(&SearchOptions {
                query: q.to_string(),
                since: opts.since.clone(),
                device: opts.device,
                app_id: opts.app_id.clone(),
                limit: Some(1000),
            })?
            .into_iter()
            .filter(|u| {
                let ms = iso_to_ms(&u.t_start, 0);
                if let Some(f) = from_ms {
                    if ms < f {
                        return false;
                    }
                }
                if let Some(t) = to_ms {
                    if ms > t {
                        return false;
                    }
                }
                true
            })
            .collect()
        } else {
            let mut conds: Vec<&str> = Vec::new();
            let mut params_vec: Vec<SqlValue> = Vec::new();

            if since_ms.is_some() || from_ms.is_some() {
                let lower = since_ms.unwrap_or(0).max(from_ms.unwrap_or(0));
                conds.push("t_start_ms >= ?");
                params_vec.push(SqlValue::Integer(lower));
            }
            if let Some(t) = to_ms {
                conds.push("t_start_ms <= ?");
                params_vec.push(SqlValue::Integer(t));
            }
            if let Some(dev) = opts.device {
                conds.push("device_kind = ?");
                params_vec.push(SqlValue::Text(dev.as_str().to_string()));
            }
            if let Some(app_id) = &opts.app_id {
                conds.push("app_id = ?");
                params_vec.push(SqlValue::Text(app_id.clone()));
            }

            let where_sql = if conds.is_empty() {
                String::new()
            } else {
                format!("WHERE {}", conds.join(" AND "))
            };
            let sql = format!(
                "SELECT raw_json FROM utterances {where_sql} ORDER BY t_start_ms ASC, rowid ASC"
            );
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut stmt = conn.prepare(&sql)?;
            let mapped = stmt.query_map(params_from_iter(params_vec), |r| r.get::<_, String>(0))?;
            let mut out = Vec::new();
            for row in mapped {
                out.push(DoraVoiceUtterance::from_json_str(&row?)?);
            }
            out
        };

        let rows: Vec<DoraVoiceUtterance> = rows
            .into_iter()
            .map(|u| crate::events::redact_utterance_for_output(u, true))
            .collect();

        let output = match opts.format {
            ExportFormat::Jsonl => {
                if rows.is_empty() {
                    String::new()
                } else {
                    let mut lines = Vec::with_capacity(rows.len());
                    for u in &rows {
                        lines.push(u.to_sanitized_json_string()?);
                    }
                    let mut s = lines.join("\n");
                    s.push('\n');
                    s
                }
            }
            ExportFormat::Csv => {
                let mut lines = vec![
                    "id,t_start,t_end,duration_ms,device_kind,device_model,output_action,scene_state,app_id,app_name,window_title,clean_text,verbatim_raw,clean_chars,verbatim_chars,audio_tier".to_string(),
                ];
                for u in &rows {
                    lines.push(
                        [
                            csv_escape(&u.id),
                            csv_escape(&u.t_start),
                            csv_escape(&u.t_end),
                            u.duration_ms.to_string(),
                            csv_escape(u.device.kind.as_str()),
                            csv_escape(&u.device.model),
                            csv_escape(u.output_action.as_str()),
                            csv_escape(u.scene.state.as_str()),
                            csv_escape(&u.scene.app_id),
                            csv_escape(&u.scene.app_name),
                            csv_escape(&u.scene.window_title),
                            csv_escape(&u.clean_text),
                            csv_escape(&u.verbatim_raw),
                            u.counts.clean_chars.to_string(),
                            u.counts.verbatim_chars.to_string(),
                            csv_escape(u.audio.tier.as_str()),
                        ]
                        .join(","),
                    );
                }
                let mut s = lines.join("\n");
                s.push('\n');
                s
            }
            ExportFormat::Md => {
                let mut lines = vec!["# DoraVoice Utterances Export".to_string(), String::new()];
                for u in &rows {
                    let scene_label = if u.scene.app_name.is_empty() {
                        u.scene.state.as_str()
                    } else {
                        u.scene.app_name.as_str()
                    };
                    lines.push(format!(
                        "## {} · {} · {}",
                        u.t_start,
                        u.device.kind.as_str(),
                        scene_label
                    ));
                    lines.push(String::new());
                    lines.push(u.clean_text.clone());
                    lines.push(String::new());
                }
                let mut s = lines.join("\n");
                s.push('\n');
                s
            }
        };

        if let Some(out_path) = &opts.out_path {
            write_atomic_private(out_path, output.as_bytes())?;
        }
        Ok(output)
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::audio_archive::encode_wav_pcm16;
    use crate::utterance::*;

    fn make_utt(id: &str, text: &str, app_name: &str) -> DoraVoiceUtterance {
        let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        DoraVoiceUtterance {
            schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
            id: id.to_string(),
            t_start: now.clone(),
            t_end: now.clone(),
            ingested_at: now,
            duration_ms: 1500,
            device: UtteranceDevice {
                kind: UtteranceDeviceKind::DesktopMac,
                model: "MacBookPro".to_string(),
                device_id: None,
            },
            output_action: UtteranceOutputAction::Pasted,
            scene: UtteranceScene {
                state: UtteranceSceneState::ActiveWindow,
                app_id: "com.tencent.xinWeChat".to_string(),
                app_name: app_name.to_string(),
                window_title: "测试窗口".to_string(),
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
                capture_profile: Some(CaptureProfile::default()),
                is_preview_audio: false,
            },
            derivation: None,
            redacted_count: 0,
            style_mode: None,
            memory_replacements: vec![],
        }
    }

    #[test]
    fn sqlite_storage_supports_fts5_trigram_short_like_fallback_ogg_stats_handoff() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        let engine = SqliteStorageEngine::open(paths.clone()).unwrap();

        let pcm_real: Vec<f32> = (0..16_000).map(|i| 0.25 * (i as f32 * 0.05).sin()).collect();
        let ogg = crate::audio_archive::encode_canonical_48k_ogg_opus(&pcm_real, 48_000).unwrap();

        let u1 = make_utt(
            "utt_111111111111",
            "在微信里测试小晚老师的本地Qwen模型",
            "微信",
        );
        let res1 = engine
            .insert_utterance(u1.clone(), Some(&ogg), Some("client-1"))
            .unwrap();
        assert!(res1.inserted);
        assert_eq!(res1.utterance.audio.tier, AudioTier::HotLocal);
        let rel = res1.utterance.audio.local_rel_path.as_deref().unwrap();
        assert!(rel.starts_with("hot-audio/"));
        assert!(rel.ends_with("/utt_111111111111.opus"));
        assert!(paths.home_dir.join(rel).exists());

        // Idempotency by client_utterance_id
        let dup = engine
            .insert_utterance(u1.clone(), Some(&ogg), Some("client-1"))
            .unwrap();
        assert!(!dup.inserted);

        // Non-OggOpus bytes disguised as .opus MUST be rejected
        let wav = encode_wav_pcm16(&[0, 100, -100], 16_000, 1);
        let u_bad = make_utt("utt_222222222222", "bad audio", "WeChat");
        assert!(matches!(
            engine.insert_utterance(u_bad, Some(&wav), None),
            Err(StorageError::Audio(_))
        ));

        // >= 3-char FTS5 trigram search
        let fts_hits = engine
            .search(&SearchOptions {
                query: "Qwen".to_string(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(fts_hits.len(), 1);

        // < 3-char Chinese LIKE fallback (FTS5 trigram cannot match 2 chars directly)
        let short_hits = engine
            .search(&SearchOptions {
                query: "小晚".to_string(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(short_hits.len(), 1);

        let short_app_hits = engine
            .search(&SearchOptions {
                query: "微信".to_string(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(short_app_hits.len(), 1);

        // stats.json & handoff/latest.json
        let stats = engine.get_stats().unwrap();
        assert_eq!(stats.schema, DORAVOICE_STATS_SCHEMA);
        assert_eq!(stats.today.utterances, 1);
        assert_eq!(stats.lifetime.utterances, 1);

        let handoff = engine.read_handoff_latest().unwrap().unwrap();
        assert_eq!(handoff.schema, DORAVOICE_HANDOFF_SCHEMA);
        assert_eq!(handoff.utterance.id, "utt_111111111111");

        // Update derived transcript preserves immutable anchors & updates handoff/latest.json
        let updated = engine
            .update_derived_transcript(
                "utt_111111111111",
                DerivedTranscriptPatch {
                    verbatim_raw: "在微信里测试小晚老师的本地Qwen3模型".to_string(),
                    clean_text: "在微信里测试小晚老师的本地Qwen3模型".to_string(),
                    removed_fillers: vec![],
                    cues: UtteranceCues::default(),
                    segments: vec![],
                    derivation: UtteranceDerivation {
                        asr_model: "speech-swift-0.6B".to_string(),
                        refine_model: "deterministic".to_string(),
                        derived_at: String::new(),
                        revision: 2,
                    },
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(updated.t_start, res1.utterance.t_start);
        assert_eq!(updated.audio.sha256, res1.utterance.audio.sha256);
        assert_eq!(
            engine.read_handoff_latest().unwrap().unwrap().utterance.clean_text,
            "在微信里测试小晚老师的本地Qwen3模型"
        );

        // 0600 permissions check on Unix
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let db_mode = fs::metadata(paths.index_sqlite_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let stats_mode = fs::metadata(paths.stats_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(db_mode, 0o600);
            assert_eq!(stats_mode, 0o600);
        }
    }

    #[test]
    fn non_ascii_date_and_since_inputs_never_panic() {
        let d = iso_to_utc_date("中文日期字符串测试");
        assert_eq!(d.len(), 10);
        assert_eq!(parse_since_to_ms(Some("中文"), 1_000_000), None);
        assert_eq!(parse_since_to_ms(Some("24小"), 1_000_000), None);
        assert_eq!(parse_since_to_ms(Some("2h"), 10_000_000), Some(2_800_000));
    }

    #[test]
    fn rejects_invalid_rfc3339_path_traversal_and_enforces_immutable_audio_and_safe_rebuild() {
        use crate::audio_archive::{encode_pcm_f32_to_ogg_opus, CaptureProfile};
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        paths.ensure_layout().unwrap();
        let engine = SqliteStorageEngine::open(paths.clone()).unwrap();

        // 1. Path-traversal t_start rejected before any path construction
        let mut bad = make_utt("utt_badts0000001", "hello", "WeChat");
        bad.t_start = "../../etc/passwd".to_string();
        assert!(matches!(
            engine.insert_utterance(bad, None, None),
            Err(StorageError::InvalidData(_))
        ));

        // 2. Preview audio upgrade to _hq.opus preserves original file, same-SHA retries are idempotent,
        //    and overwriting canonical or already-upgraded audio with different bytes is rejected.
        let pcm_a: Vec<f32> = (0..16_000).map(|i| 0.2 * (i as f32 * 0.05).sin()).collect();
        let pcm_b: Vec<f32> = (0..16_000).map(|i| 0.3 * (i as f32 * 0.09).sin()).collect();
        let ogg_a = encode_pcm_f32_to_ogg_opus(&pcm_a, 48_000, 48_000).unwrap();
        let ogg_b = encode_pcm_f32_to_ogg_opus(&pcm_b, 48_000, 48_000).unwrap();

        // Upgrade preview (is_preview_audio == true) writes to _hq.opus and commits pointer before removing old preview
        let mut utt = make_utt("utt_immut0000001", "原始语音测试", "WeChat");
        utt.audio.capture_profile = None;
        utt.audio.is_preview_audio = true;
        let inserted = engine
            .insert_utterance(utt, Some(&ogg_a), None)
            .unwrap()
            .utterance;
        let orig_rel = inserted.audio.local_rel_path.clone().unwrap();
        assert!(paths.home_dir.join(&orig_rel).exists());

        // Same SHA retry succeeds without error
        let retry = engine
            .replace_hot_audio("utt_immut0000001", &ogg_a, None)
            .unwrap()
            .unwrap();
        assert_eq!(retry.audio.sha256, inserted.audio.sha256);

        // Upgrade preview (capture_profile == None) writes to _hq.opus and commits pointer before removing old preview
        let upgraded = engine
            .replace_hot_audio("utt_immut0000001", &ogg_b, Some(CaptureProfile::default()))
            .unwrap()
            .unwrap();
        let hq_rel = upgraded.audio.local_rel_path.clone().unwrap();
        assert!(hq_rel.ends_with("_hq.opus"));
        assert_eq!(fs::read(paths.home_dir.join(&hq_rel)).unwrap(), ogg_b);
        assert!(!paths.home_dir.join(&orig_rel).exists());

        // Attempting to overwrite canonical / already-upgraded audio with different bytes fails
        assert!(matches!(
            engine.replace_hot_audio("utt_immut0000001", &ogg_a, None),
            Err(StorageError::InvalidData(msg)) if msg.contains("immutable_audio_cannot_be_overwritten")
        ));

        // 3. Corrupt JSONL fails rebuild BEFORE wiping SQLite
        let date_utc = strict_utc_date_from_rfc3339(&inserted.t_start).unwrap();
        let jsonl_path = paths.utterances_jsonl_path(&date_utc);
        fs::write(&jsonl_path, "{not-valid-json\n").unwrap();
        assert!(engine.rebuild_index_from_disk().is_err());
        assert!(engine.get_by_id("utt_immut0000001").unwrap().is_some());
    }

    #[test]
    fn jsonl_pending_flushes_missing_row_on_reopen_and_retry() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        paths.ensure_layout().unwrap();
        let utt = make_utt("utt_pend00000001", "待补写记录", "WeChat");
        let date_utc = strict_utc_date_from_rfc3339(&utt.t_start).unwrap();
        let raw_json = utt.to_sanitized_json_string().unwrap();

        {
            let engine = SqliteStorageEngine::open(paths.clone()).unwrap();
            engine.insert_utterance(utt, None, Some("cid_pend_1")).unwrap();
            // Simulate crash before JSONL append by deleting JSONL and reinserting jsonl_pending row
            let _ = fs::remove_file(paths.utterances_jsonl_path(&date_utc));
            let conn = engine.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO jsonl_pending (id, date_utc, raw_json) VALUES (?1, ?2, ?3)",
                params!["utt_pend00000001", date_utc, raw_json],
            )
            .unwrap();
        }

        // Reopen flushes pending rows into JSONL
        let _reopened = SqliteStorageEngine::open(paths.clone()).unwrap();
        let jsonl_content = fs::read_to_string(paths.utterances_jsonl_path(&date_utc)).unwrap();
        assert!(jsonl_content.contains("utt_pend00000001"));
    }

    #[test]
    fn round2_canonical_immutability_same_sha_flush_handoff_and_rebuild_guards() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        paths.ensure_layout().unwrap();
        let engine = SqliteStorageEngine::open(paths.clone()).unwrap();

        let pcm_a: Vec<f32> = (0..16_000)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 16_000.0).sin() * 0.25)
            .collect();
        let pcm_b: Vec<f32> = (0..16_000)
            .map(|i| (i as f32 * 660.0 * std::f32::consts::TAU / 16_000.0).sin() * 0.25)
            .collect();
        let ogg_a = crate::audio_archive::encode_canonical_48k_ogg_opus(&pcm_a, 16_000).unwrap();
        let ogg_b = crate::audio_archive::encode_canonical_48k_ogg_opus(&pcm_b, 16_000).unwrap();

        // 1. Canonical non-48k audio (capture_profile == None, is_preview_audio == false) MUST NOT be overwritten
        let mut canon = make_utt("utt_canon0000001", "正式原声", "WeChat");
        canon.audio.capture_profile = None;
        canon.audio.is_preview_audio = false;
        let inserted = engine
            .insert_utterance(canon, Some(&ogg_a), Some("cid_canon_1"))
            .unwrap()
            .utterance;
        assert!(matches!(
            engine.replace_hot_audio("utt_canon0000001", &ogg_b, None),
            Err(StorageError::InvalidData(msg)) if msg.contains("immutable_audio_cannot_be_overwritten")
        ));

        // 2. Empty-transcript utterance must NOT overwrite handoff_latest.json
        let empty = make_utt("utt_empty0000001", "", "WeChat");
        engine.insert_utterance(empty, Some(&ogg_b), None).unwrap();
        let handoff = engine.read_handoff_latest().unwrap().unwrap();
        assert_eq!(handoff.utterance.id, "utt_canon0000001");

        // 3. Same-SHA retry flushes pending JSONL before returning success
        let date_utc = strict_utc_date_from_rfc3339(&inserted.t_start).unwrap();
        let raw_json = inserted.to_sanitized_json_string().unwrap();
        let empty_json = engine
            .get_by_id("utt_empty0000001")
            .unwrap()
            .unwrap()
            .to_sanitized_json_string()
            .unwrap();
        let _ = fs::remove_file(paths.utterances_jsonl_path(&date_utc));
        {
            let conn = engine.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO jsonl_pending (id, date_utc, raw_json) VALUES (?1, ?2, ?3)",
                params!["utt_canon0000001", date_utc, raw_json],
            )
            .unwrap();
        }
        let _ = engine.replace_hot_audio("utt_canon0000001", &ogg_a, None).unwrap();
        let flushed = fs::read_to_string(paths.utterances_jsonl_path(&date_utc)).unwrap();
        assert!(flushed.contains("utt_canon0000001"));

        // 4a. With utt_empty0000001 still missing from disk JSONL, rebuild MUST fail WITHOUT wiping DB
        assert!(engine.rebuild_index_from_disk().is_err());
        assert!(engine.get_by_id("utt_canon0000001").unwrap().is_some());

        // 4b. Restore utt_empty0000001 to JSONL -> rebuild succeeds AND preserves client_utterance_id
        {
            let conn = engine.conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO jsonl_pending (id, date_utc, raw_json) VALUES (?1, ?2, ?3)",
                params!["utt_empty0000001", date_utc, empty_json],
            )
            .unwrap();
        }
        let rebuilt = engine.rebuild_index_from_disk().unwrap();
        assert!(rebuilt.rebuilt_count >= 2);
        let dedup = engine
            .insert_utterance(
                make_utt("utt_canon0000002", "重复幂等键", "WeChat"),
                None,
                Some("cid_canon_1"),
            )
            .unwrap();
        assert!(!dedup.inserted);
        assert_eq!(dedup.utterance.id, "utt_canon0000001");

        // 4c. Insert a DB-only row missing from JSONL -> rebuild must fail WITHOUT wiping existing DB
        let missing_utt = make_utt("utt_miss00000001", "仅库内记录", "WeChat");
        let saved_jsonl = fs::read_to_string(paths.utterances_jsonl_path(&date_utc)).unwrap();
        engine.insert_utterance(missing_utt, None, None).unwrap();
        fs::write(paths.utterances_jsonl_path(&date_utc), saved_jsonl).unwrap();
        assert!(engine.rebuild_index_from_disk().is_err());
        assert!(engine.get_by_id("utt_canon0000001").unwrap().is_some());
    }

    #[test]
    fn idempotent_retry_repairs_stale_stats_and_handoff() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        let engine = SqliteStorageEngine::open(paths.clone()).unwrap();

        let mut u1 = make_utt("utt_retry0000001", "第一条记录", "WeChat");
        u1.t_start = "2026-12-01T10:00:00.000Z".to_string();
        u1.t_end = "2026-12-01T10:00:01.000Z".to_string();
        u1.ingested_at = u1.t_end.clone();
        engine.insert_utterance(u1.clone(), None, Some("cid-retry-1")).unwrap();
        let stale_stats = fs::read_to_string(paths.stats_path()).unwrap();
        let stale_handoff = fs::read_to_string(paths.handoff_latest_path()).unwrap();

        let mut u2 = make_utt("utt_retry0000002", "第二条最新记录", "WeChat");
        u2.t_start = "2026-12-01T10:05:00.000Z".to_string();
        u2.t_end = "2026-12-01T10:05:02.000Z".to_string();
        u2.ingested_at = u2.t_end.clone();
        engine.insert_utterance(u2.clone(), None, Some("cid-retry-2")).unwrap();

        // Simulate stale sidecars left behind from u1
        fs::write(paths.stats_path(), &stale_stats).unwrap();
        fs::write(paths.handoff_latest_path(), &stale_handoff).unwrap();
        assert_eq!(engine.get_stats().unwrap().lifetime.utterances, 1);
        assert_eq!(
            engine.read_handoff_latest().unwrap().unwrap().utterance.id,
            "utt_retry0000001"
        );

        // 1. Retry u2 via client_utterance_id hit -> repairs both sidecars to u2
        let retry_cid = engine
            .insert_utterance(u2.clone(), None, Some("cid-retry-2"))
            .unwrap();
        assert!(!retry_cid.inserted);
        let stats_after_cid = engine.get_stats().unwrap();
        assert_eq!(stats_after_cid.lifetime.utterances, 2);
        assert_eq!(
            stats_after_cid.last_utterance.as_ref().map(|u| u.id.as_str()),
            Some("utt_retry0000002")
        );
        assert_eq!(
            engine.read_handoff_latest().unwrap().unwrap().utterance.id,
            "utt_retry0000002"
        );

        // 2. Make sidecars stale again, retry u2 via id hit -> repairs both sidecars to u2
        fs::write(paths.stats_path(), &stale_stats).unwrap();
        fs::write(paths.handoff_latest_path(), &stale_handoff).unwrap();
        let retry_id = engine.insert_utterance(u2.clone(), None, None).unwrap();
        assert!(!retry_id.inserted);
        let stats_after_id = engine.get_stats().unwrap();
        assert_eq!(stats_after_id.lifetime.utterances, 2);
        assert_eq!(
            stats_after_id.last_utterance.as_ref().map(|u| u.id.as_str()),
            Some("utt_retry0000002")
        );
        assert_eq!(
            engine.read_handoff_latest().unwrap().unwrap().utterance.id,
            "utt_retry0000002"
        );

        // 3. Retrying older u1 must NOT regress handoff_latest.json away from u2
        let retry_old = engine
            .insert_utterance(u1.clone(), None, Some("cid-retry-1"))
            .unwrap();
        assert!(!retry_old.inserted);
        assert_eq!(
            engine.read_handoff_latest().unwrap().unwrap().utterance.id,
            "utt_retry0000002"
        );

        // 4. Corrupt handoff_latest.json is repaired to latest non-empty row even on older retry
        fs::write(paths.handoff_latest_path(), "{corrupt").unwrap();
        let _ = engine
            .insert_utterance(u1, None, Some("cid-retry-1"))
            .unwrap();
        assert_eq!(
            engine.read_handoff_latest().unwrap().unwrap().utterance.id,
            "utt_retry0000002"
        );
    }
}
