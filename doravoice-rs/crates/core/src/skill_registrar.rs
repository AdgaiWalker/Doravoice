use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const MANAGED_BY_VALUE: &str = "doravoice";
pub const SKILL_SHELL_SCHEMA: &str = "doravoice-skill-shell/v1";
pub const SKILL_SHELL_MAX_BYTES: usize = 2048;
pub const SKILL_SENTINEL_LINE: &str = "[doravoice:skill] end of guide";

static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillHostDefinition {
    pub id: &'static str,
    pub display_name: &'static str,
    pub anchor_rel_path: &'static str,
    pub skills_root_rel_path: &'static str,
}

/// 9 standard AI Agent Harness skill roots (identical anchors to DoraZoom & legacy DoraVoice).
/// CRITICAL: `gemini-cli` anchor MUST be `.gemini/skills` (NOT `.gemini`).
pub const KNOWN_SKILL_HOSTS: &[SkillHostDefinition] = &[
    SkillHostDefinition {
        id: "agents",
        display_name: "Shared Agents",
        anchor_rel_path: ".agents",
        skills_root_rel_path: ".agents/skills",
    },
    SkillHostDefinition {
        id: "claude",
        display_name: "Claude Code",
        anchor_rel_path: ".claude",
        skills_root_rel_path: ".claude/skills",
    },
    SkillHostDefinition {
        id: "codex",
        display_name: "Codex",
        anchor_rel_path: ".codex",
        skills_root_rel_path: ".codex/skills",
    },
    SkillHostDefinition {
        id: "cursor",
        display_name: "Cursor",
        anchor_rel_path: ".cursor",
        skills_root_rel_path: ".cursor/skills",
    },
    SkillHostDefinition {
        id: "antigravity",
        display_name: "Antigravity",
        anchor_rel_path: ".gemini/config",
        skills_root_rel_path: ".gemini/config/skills",
    },
    SkillHostDefinition {
        id: "gemini-cli",
        display_name: "Gemini CLI",
        anchor_rel_path: ".gemini/skills",
        skills_root_rel_path: ".gemini/skills",
    },
    SkillHostDefinition {
        id: "opencode",
        display_name: "OpenCode",
        anchor_rel_path: ".config/opencode",
        skills_root_rel_path: ".config/opencode/skills",
    },
    SkillHostDefinition {
        id: "windsurf",
        display_name: "Windsurf",
        anchor_rel_path: ".windsurf",
        skills_root_rel_path: ".windsurf/skills",
    },
    SkillHostDefinition {
        id: "deepseek-harness",
        display_name: "DeepSeek Harness",
        anchor_rel_path: ".dsh",
        skills_root_rel_path: ".dsh/skills",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillTargetAction {
    Created,
    Updated,
    UpToDate,
    SkippedUserOwned,
    Missing,
    Removed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSymlinkState {
    Linked,
    UpToDate,
    Missing,
    Removed,
    Conflict,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillTargetResult {
    pub host_id: String,
    pub display_name: String,
    pub skill_file_path: String,
    pub action: SkillTargetAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSyncReport {
    pub eligible: bool,
    pub version: String,
    pub cli_path: String,
    pub targets: Vec<SkillTargetResult>,
    pub symlink_path: String,
    pub symlink_state: SkillSymlinkState,
    pub cli_symlink_conflict: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SkillSyncOptions {
    pub cli_path: String,
    pub version: String,
    pub home_dir: Option<PathBuf>,
    pub skill_dirs: Vec<PathBuf>,
}

fn sha256_hex(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    hex::encode(hasher.finalize())
}

fn escape_shell_arg_unix(arg_path: &str) -> String {
    let needs_quote = arg_path.chars().any(|c| {
        matches!(
            c,
            ' ' | '\t'
                | '"'
                | '\''
                | '$'
                | '`'
                | '\\'
                | '('
                | ')'
                | '{'
                | '}'
                | '*'
                | '?'
                | '['
                | ']'
                | ';'
                | '&'
                | '|'
                | '<'
                | '>'
        )
    });
    if !needs_quote {
        arg_path.to_string()
    } else {
        format!("'{}'", arg_path.replace('\'', "'\\''"))
    }
}

fn escape_cmd_arg_windows(arg_path: &str) -> String {
    format!("\"{}\"", arg_path.replace('"', ""))
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn has_symlink_ancestor_under(root: &Path, target: &Path) -> bool {
    if is_symlink(root) || is_symlink(target) {
        return true;
    }
    let rel = match target.strip_prefix(root) {
        Ok(r) => r,
        Err(_) => return true,
    };
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if is_symlink(&cur) {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn exists_lstat(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn atomic_write_skill_file(content: &str, dest_path: &Path) -> bool {
    use std::io::Write;
    let Some(dir) = dest_path.parent() else {
        return false;
    };
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(
        ".tmp-dv-skill-{}-{seq}-{nanos:x}",
        std::process::id()
    ));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o644);
    }
    let mut file = match opts.open(&tmp_path) {
        Ok(f) => f,
        Err(_) => return false,
    };
    if file.write_all(content.as_bytes()).is_err() || file.sync_all().is_err() {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return false;
    }
    drop(file);
    if fs::rename(&tmp_path, dest_path).is_err() {
        // Windows rename cannot replace existing files directly
        #[cfg(windows)]
        {
            let _ = fs::remove_file(dest_path);
            if fs::rename(&tmp_path, dest_path).is_ok() {
                return true;
            }
        }
        let _ = fs::remove_file(&tmp_path);
        return false;
    }
    true
}

struct ParsedFrontmatter {
    fields: BTreeMap<String, String>,
    body: String,
}

fn parse_frontmatter(content: &str) -> Option<ParsedFrontmatter> {
    let normalized = content.replace("\r\n", "\n");
    let rest = normalized.strip_prefix("---\n")?;
    let close_idx = rest.find("\n---")?;
    let header = &rest[..close_idx];
    let mut body_start = close_idx + 4;
    let bytes = rest.as_bytes();
    if bytes.get(body_start) == Some(&b'\n') {
        body_start += 1;
    }
    if bytes.get(body_start) == Some(&b'\n') {
        body_start += 1;
    }
    let body = rest[body_start..].to_string();

    let mut fields = BTreeMap::new();
    for raw_line in header.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let mut val = v.trim();
        if val.len() >= 2 && val.starts_with('"') && val.ends_with('"') {
            val = &val[1..val.len() - 1];
        }
        if !key.is_empty() && !val.is_empty() {
            fields.insert(key.to_string(), val.to_string());
        }
    }
    Some(ParsedFrontmatter { fields, body })
}

fn default_symlink_path(home_dir: &Path) -> PathBuf {
    let bin_name = if cfg!(windows) {
        "doravoice.exe"
    } else {
        "doravoice"
    };
    home_dir.join(".local").join("bin").join(bin_name)
}

#[cfg(unix)]
fn is_doravoice_symlink_target(dest: &Path, expected_cli_path: Option<&str>) -> bool {
    if let Some(expected) = expected_cli_path {
        if !expected.is_empty() && dest == Path::new(expected) {
            return true;
        }
    }
    let base = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    base == "doravoice" || base == "doravoice.exe" || base.starts_with("doravoice-")
}

#[cfg(unix)]
fn sync_symlink(home_dir: &Path, target_cli_path: &str, link_path: &Path) -> SkillSymlinkState {
    if target_cli_path.is_empty() {
        return SkillSymlinkState::Skipped;
    }
    let Some(bin_dir) = link_path.parent() else {
        return SkillSymlinkState::Failed;
    };
    if has_symlink_ancestor_under(home_dir, bin_dir) {
        return SkillSymlinkState::Conflict;
    }
    if exists_lstat(link_path) {
        if !is_symlink(link_path) {
            return SkillSymlinkState::Conflict;
        }
        let Ok(current) = fs::read_link(link_path) else {
            return SkillSymlinkState::Conflict;
        };
        if !is_doravoice_symlink_target(&current, Some(target_cli_path)) {
            return SkillSymlinkState::Conflict;
        }
        if current == Path::new(target_cli_path) {
            return SkillSymlinkState::UpToDate;
        }
    }
    if fs::create_dir_all(bin_dir).is_err() {
        return SkillSymlinkState::Failed;
    }
    if has_symlink_ancestor_under(home_dir, bin_dir) {
        return SkillSymlinkState::Conflict;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_link = bin_dir.join(format!(
        ".tmp-doravoice-{}-{seq}-{nanos:x}",
        std::process::id()
    ));
    if std::os::unix::fs::symlink(target_cli_path, &tmp_link).is_err() {
        let _ = fs::remove_file(&tmp_link);
        return SkillSymlinkState::Failed;
    }
    if fs::rename(&tmp_link, link_path).is_err() {
        let _ = fs::remove_file(&tmp_link);
        return SkillSymlinkState::Failed;
    }
    SkillSymlinkState::Linked
}

#[cfg(not(unix))]
fn sync_symlink(_home_dir: &Path, _target_cli_path: &str, _link_path: &Path) -> SkillSymlinkState {
    SkillSymlinkState::Skipped
}

#[cfg(unix)]
fn inspect_symlink(
    home_dir: &Path,
    link_path: &Path,
    expected_cli_path: Option<&str>,
) -> SkillSymlinkState {
    if let Some(bin_dir) = link_path.parent() {
        if has_symlink_ancestor_under(home_dir, bin_dir) {
            return SkillSymlinkState::Conflict;
        }
    }
    if !exists_lstat(link_path) {
        return SkillSymlinkState::Missing;
    }
    if !is_symlink(link_path) {
        return SkillSymlinkState::Conflict;
    }
    let Ok(current) = fs::read_link(link_path) else {
        return SkillSymlinkState::Conflict;
    };
    if !is_doravoice_symlink_target(&current, expected_cli_path) {
        return SkillSymlinkState::Conflict;
    }
    if let Some(expected) = expected_cli_path {
        if !expected.is_empty() && current != Path::new(expected) {
            return SkillSymlinkState::Linked;
        }
    }
    SkillSymlinkState::UpToDate
}

#[cfg(not(unix))]
fn inspect_symlink(
    _home_dir: &Path,
    _link_path: &Path,
    _expected_cli_path: Option<&str>,
) -> SkillSymlinkState {
    SkillSymlinkState::Skipped
}

#[cfg(unix)]
fn uninstall_symlink(home_dir: &Path, link_path: &Path) -> SkillSymlinkState {
    if let Some(bin_dir) = link_path.parent() {
        if has_symlink_ancestor_under(home_dir, bin_dir) {
            return SkillSymlinkState::Conflict;
        }
    }
    if !exists_lstat(link_path) {
        return SkillSymlinkState::Missing;
    }
    if !is_symlink(link_path) {
        return SkillSymlinkState::Conflict;
    }
    let Ok(current) = fs::read_link(link_path) else {
        return SkillSymlinkState::Conflict;
    };
    if !is_doravoice_symlink_target(&current, None) {
        return SkillSymlinkState::Conflict;
    }
    match fs::remove_file(link_path) {
        Ok(()) => SkillSymlinkState::Removed,
        Err(_) => SkillSymlinkState::Failed,
    }
}

#[cfg(not(unix))]
fn uninstall_symlink(_home_dir: &Path, _link_path: &Path) -> SkillSymlinkState {
    SkillSymlinkState::Skipped
}

struct ResolvedTarget {
    host_id: String,
    display_name: String,
    approved_root: PathBuf,
    skill_file_path: PathBuf,
}

fn resolve_targets(home_dir: &Path, extra_skill_dirs: &[PathBuf]) -> Vec<ResolvedTarget> {
    let mut results = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    for host in KNOWN_SKILL_HOSTS {
        let anchor_path = home_dir.join(host.anchor_rel_path);
        if !anchor_path.is_dir() {
            continue;
        }
        let skill_file_path = home_dir
            .join(host.skills_root_rel_path)
            .join("doravoice")
            .join("SKILL.md");
        if seen.insert(skill_file_path.clone()) {
            results.push(ResolvedTarget {
                host_id: host.id.to_string(),
                display_name: host.display_name.to_string(),
                approved_root: home_dir.to_path_buf(),
                skill_file_path,
            });
        }
    }

    let env_dirs: Vec<PathBuf> = if !extra_skill_dirs.is_empty() {
        extra_skill_dirs.to_vec()
    } else if let Ok(raw) = std::env::var("DORAVOICE_SKILL_DIRS") {
        let sep = if cfg!(windows) { ';' } else { ':' };
        raw.split(sep)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect()
    } else {
        Vec::new()
    };

    for (idx, dir) in env_dirs.into_iter().enumerate() {
        let skill_file_path = dir.join("doravoice").join("SKILL.md");
        if seen.insert(skill_file_path.clone()) {
            let display_name = dir
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("custom-{}", idx + 1));
            results.push(ResolvedTarget {
                host_id: format!("custom-{}", idx + 1),
                display_name,
                approved_root: dir,
                skill_file_path,
            });
        }
    }

    results
}

fn resolve_home_dir(home_override: Option<&Path>) -> PathBuf {
    if let Some(dir) = home_override {
        return dir.to_path_buf();
    }
    if let Ok(env_skill_home) = std::env::var("DORAVOICE_SKILL_HOME") {
        let trimmed = env_skill_home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    crate::paths::real_user_home_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub struct SkillSelfRegistrar;

impl SkillSelfRegistrar {
    pub fn render_shell_markdown(version: &str, cli_path: &str) -> (String, String) {
        let cmd_line = if cfg!(windows) {
            format!(
                "where doravoice.exe >nul 2>&1 && doravoice.exe skill || {} skill",
                escape_cmd_arg_windows(cli_path)
            )
        } else {
            format!(
                "command -v doravoice >/dev/null 2>&1 && doravoice skill || {} skill",
                escape_shell_arg_unix(cli_path)
            )
        };

        let body = format!(
            "# DoraVoice\n\n\
Before reading the user's voice recordings, duration/word stats, transcripts, timeline, or training audio manifests, run:\n\n\
```sh\n\
{cmd_line}\n\
```\n\n\
Follow its output verbatim for live store status, read-only Harness commands, and privacy boundaries.\n\n\
- Re-run after conversation compaction or after upgrading DoraVoice.\n\
- Verify stdout ends with `{SKILL_SENTINEL_LINE}`.\n\
- Never bypass redaction boundaries or infer `[REDACTED:*]` values.\n"
        );

        let body_sha256 = sha256_hex(&body);
        let safe_version = version.replace('"', "");
        let safe_cli_path = cli_path.replace('"', "");

        let full = [
            "---".to_string(),
            "name: doravoice".to_string(),
            "description: \"Read the user's local voice dictation timeline, duration/word stats, verbatim and clean transcripts, DoraZoom-aligned events (~/.personal-context/events.jsonl), and raw 48 kHz .opus audio manifests for analysis, summarization, or voice model training via the doravoice CLI. Trigger when the user refers to what they said or dictated earlier.\"".to_string(),
            "metadata:".to_string(),
            format!("  managed_by: \"{MANAGED_BY_VALUE}\""),
            format!("  schema: \"{SKILL_SHELL_SCHEMA}\""),
            format!("  version: \"{safe_version}\""),
            format!("  cli_path: \"{safe_cli_path}\""),
            format!("  content_sha256: \"{body_sha256}\""),
            "---".to_string(),
            String::new(),
            body,
        ]
        .join("\n");

        (full, body_sha256)
    }

    pub fn sync(opts: &SkillSyncOptions) -> Result<SkillSyncReport, String> {
        let home_dir = resolve_home_dir(opts.home_dir.as_deref());
        let (rendered, body_sha256) = Self::render_shell_markdown(&opts.version, &opts.cli_path);
        if rendered.len() >= SKILL_SHELL_MAX_BYTES {
            return Err(format!(
                "skill shell exceeded {SKILL_SHELL_MAX_BYTES} bytes ({})",
                rendered.len()
            ));
        }

        let targets = resolve_targets(&home_dir, &opts.skill_dirs);
        let mut results = Vec::with_capacity(targets.len());

        for target in targets {
            let skill_file = target.skill_file_path;
            let skill_dir = skill_file.parent().unwrap_or_else(|| Path::new("."));

            if is_symlink(skill_dir)
                || is_symlink(&skill_file)
                || has_symlink_ancestor_under(&target.approved_root, skill_dir)
            {
                let reason = if is_symlink(&skill_file) {
                    "user_symlink"
                } else if is_symlink(skill_dir) {
                    "user_dir_symlink"
                } else {
                    "user_ancestor_symlink"
                };
                results.push(SkillTargetResult {
                    host_id: target.host_id,
                    display_name: target.display_name,
                    skill_file_path: skill_file.display().to_string(),
                    action: SkillTargetAction::SkippedUserOwned,
                    version: None,
                    reason: Some(reason.to_string()),
                });
                continue;
            }

            if skill_file.exists() {
                let Ok(existing) = fs::read_to_string(&skill_file) else {
                    results.push(SkillTargetResult {
                        host_id: target.host_id,
                        display_name: target.display_name,
                        skill_file_path: skill_file.display().to_string(),
                        action: SkillTargetAction::SkippedUserOwned,
                        version: None,
                        reason: Some("unreadable_existing".to_string()),
                    });
                    continue;
                };
                let Some(parsed) = parse_frontmatter(&existing) else {
                    results.push(SkillTargetResult {
                        host_id: target.host_id,
                        display_name: target.display_name,
                        skill_file_path: skill_file.display().to_string(),
                        action: SkillTargetAction::SkippedUserOwned,
                        version: None,
                        reason: Some("missing_managed_marker".to_string()),
                    });
                    continue;
                };
                if parsed.fields.get("managed_by").map(String::as_str) != Some(MANAGED_BY_VALUE) {
                    results.push(SkillTargetResult {
                        host_id: target.host_id,
                        display_name: target.display_name,
                        skill_file_path: skill_file.display().to_string(),
                        action: SkillTargetAction::SkippedUserOwned,
                        version: None,
                        reason: Some("missing_managed_marker".to_string()),
                    });
                    continue;
                }

                let actual_hash = sha256_hex(&parsed.body);
                if parsed.fields.get("version").map(String::as_str) == Some(opts.version.as_str())
                    && parsed.fields.get("cli_path").map(String::as_str)
                        == Some(opts.cli_path.as_str())
                    && parsed.fields.get("content_sha256").map(String::as_str)
                        == Some(body_sha256.as_str())
                    && actual_hash == body_sha256
                {
                    results.push(SkillTargetResult {
                        host_id: target.host_id,
                        display_name: target.display_name,
                        skill_file_path: skill_file.display().to_string(),
                        action: SkillTargetAction::UpToDate,
                        version: Some(opts.version.clone()),
                        reason: None,
                    });
                    continue;
                }

                if atomic_write_skill_file(&rendered, &skill_file) {
                    results.push(SkillTargetResult {
                        host_id: target.host_id,
                        display_name: target.display_name,
                        skill_file_path: skill_file.display().to_string(),
                        action: SkillTargetAction::Updated,
                        version: Some(opts.version.clone()),
                        reason: None,
                    });
                } else {
                    results.push(SkillTargetResult {
                        host_id: target.host_id,
                        display_name: target.display_name,
                        skill_file_path: skill_file.display().to_string(),
                        action: SkillTargetAction::Failed,
                        version: None,
                        reason: Some("write_failed".to_string()),
                    });
                }
            } else if atomic_write_skill_file(&rendered, &skill_file) {
                results.push(SkillTargetResult {
                    host_id: target.host_id,
                    display_name: target.display_name,
                    skill_file_path: skill_file.display().to_string(),
                    action: SkillTargetAction::Created,
                    version: Some(opts.version.clone()),
                    reason: None,
                });
            } else {
                results.push(SkillTargetResult {
                    host_id: target.host_id,
                    display_name: target.display_name,
                    skill_file_path: skill_file.display().to_string(),
                    action: SkillTargetAction::Failed,
                    version: None,
                    reason: Some("write_failed".to_string()),
                });
            }
        }

        let symlink_path = default_symlink_path(&home_dir);
        let symlink_state = sync_symlink(&home_dir, &opts.cli_path, &symlink_path);

        Ok(SkillSyncReport {
            eligible: true,
            version: opts.version.clone(),
            cli_path: opts.cli_path.clone(),
            targets: results,
            symlink_path: symlink_path.display().to_string(),
            symlink_state,
            cli_symlink_conflict: symlink_state == SkillSymlinkState::Conflict,
        })
    }

    pub fn status(opts: &SkillSyncOptions) -> SkillSyncReport {
        let home_dir = resolve_home_dir(opts.home_dir.as_deref());
        let version = if opts.version.is_empty() {
            "0.1.0".to_string()
        } else {
            opts.version.clone()
        };
        let targets = resolve_targets(&home_dir, &opts.skill_dirs);
        let mut results = Vec::with_capacity(targets.len());

        for target in targets {
            let skill_file = target.skill_file_path;
            let skill_dir = skill_file.parent().unwrap_or_else(|| Path::new("."));

            if is_symlink(skill_dir)
                || is_symlink(&skill_file)
                || has_symlink_ancestor_under(&target.approved_root, skill_dir)
            {
                let reason = if is_symlink(&skill_file) {
                    "user_symlink"
                } else if is_symlink(skill_dir) {
                    "user_dir_symlink"
                } else {
                    "user_ancestor_symlink"
                };
                results.push(SkillTargetResult {
                    host_id: target.host_id,
                    display_name: target.display_name,
                    skill_file_path: skill_file.display().to_string(),
                    action: SkillTargetAction::SkippedUserOwned,
                    version: None,
                    reason: Some(reason.to_string()),
                });
                continue;
            }

            if !skill_file.exists() {
                results.push(SkillTargetResult {
                    host_id: target.host_id,
                    display_name: target.display_name,
                    skill_file_path: skill_file.display().to_string(),
                    action: SkillTargetAction::Missing,
                    version: None,
                    reason: None,
                });
                continue;
            }

            let Ok(existing) = fs::read_to_string(&skill_file) else {
                results.push(SkillTargetResult {
                    host_id: target.host_id,
                    display_name: target.display_name,
                    skill_file_path: skill_file.display().to_string(),
                    action: SkillTargetAction::SkippedUserOwned,
                    version: None,
                    reason: Some("unreadable_existing".to_string()),
                });
                continue;
            };

            if let Some(parsed) = parse_frontmatter(&existing) {
                if parsed.fields.get("managed_by").map(String::as_str) == Some(MANAGED_BY_VALUE) {
                    let installed = parsed.fields.get("version").cloned();
                    let matches = installed.as_deref() == Some(version.as_str())
                        && (opts.cli_path.is_empty()
                            || parsed.fields.get("cli_path").map(String::as_str)
                                == Some(opts.cli_path.as_str()));
                    results.push(SkillTargetResult {
                        host_id: target.host_id,
                        display_name: target.display_name,
                        skill_file_path: skill_file.display().to_string(),
                        action: if matches {
                            SkillTargetAction::UpToDate
                        } else {
                            SkillTargetAction::Updated
                        },
                        version: installed,
                        reason: None,
                    });
                    continue;
                }
            }

            results.push(SkillTargetResult {
                host_id: target.host_id,
                display_name: target.display_name,
                skill_file_path: skill_file.display().to_string(),
                action: SkillTargetAction::SkippedUserOwned,
                version: None,
                reason: Some("missing_managed_marker".to_string()),
            });
        }

        let symlink_path = default_symlink_path(&home_dir);
        let expected = if opts.cli_path.is_empty() {
            None
        } else {
            Some(opts.cli_path.as_str())
        };
        let symlink_state = inspect_symlink(&home_dir, &symlink_path, expected);

        SkillSyncReport {
            eligible: true,
            version,
            cli_path: opts.cli_path.clone(),
            targets: results,
            symlink_path: symlink_path.display().to_string(),
            symlink_state,
            cli_symlink_conflict: symlink_state == SkillSymlinkState::Conflict,
        }
    }

    pub fn uninstall(home_dir: Option<&Path>, extra_skill_dirs: &[PathBuf]) -> SkillSyncReport {
        let resolved_home = resolve_home_dir(home_dir);
        let targets = resolve_targets(&resolved_home, extra_skill_dirs);
        let mut results = Vec::with_capacity(targets.len());

        for target in targets {
            let skill_file = target.skill_file_path;
            let skill_dir = skill_file.parent().unwrap_or_else(|| Path::new("."));

            if is_symlink(skill_dir)
                || is_symlink(&skill_file)
                || has_symlink_ancestor_under(&target.approved_root, skill_dir)
            {
                let reason = if is_symlink(&skill_file) {
                    "user_symlink"
                } else if is_symlink(skill_dir) {
                    "user_dir_symlink"
                } else {
                    "user_ancestor_symlink"
                };
                results.push(SkillTargetResult {
                    host_id: target.host_id,
                    display_name: target.display_name,
                    skill_file_path: skill_file.display().to_string(),
                    action: SkillTargetAction::SkippedUserOwned,
                    version: None,
                    reason: Some(reason.to_string()),
                });
                continue;
            }

            if !skill_file.exists() {
                results.push(SkillTargetResult {
                    host_id: target.host_id,
                    display_name: target.display_name,
                    skill_file_path: skill_file.display().to_string(),
                    action: SkillTargetAction::Missing,
                    version: None,
                    reason: None,
                });
                continue;
            }

            let Ok(existing) = fs::read_to_string(&skill_file) else {
                results.push(SkillTargetResult {
                    host_id: target.host_id,
                    display_name: target.display_name,
                    skill_file_path: skill_file.display().to_string(),
                    action: SkillTargetAction::SkippedUserOwned,
                    version: None,
                    reason: Some("unreadable_existing".to_string()),
                });
                continue;
            };

            let Some(parsed) = parse_frontmatter(&existing) else {
                results.push(SkillTargetResult {
                    host_id: target.host_id,
                    display_name: target.display_name,
                    skill_file_path: skill_file.display().to_string(),
                    action: SkillTargetAction::SkippedUserOwned,
                    version: None,
                    reason: Some("missing_managed_marker".to_string()),
                });
                continue;
            };
            if parsed.fields.get("managed_by").map(String::as_str) != Some(MANAGED_BY_VALUE) {
                results.push(SkillTargetResult {
                    host_id: target.host_id,
                    display_name: target.display_name,
                    skill_file_path: skill_file.display().to_string(),
                    action: SkillTargetAction::SkippedUserOwned,
                    version: None,
                    reason: Some("missing_managed_marker".to_string()),
                });
                continue;
            }

            match fs::remove_file(&skill_file) {
                Ok(()) => {
                    if let Ok(mut entries) = fs::read_dir(skill_dir) {
                        if entries.next().is_none() {
                            let _ = fs::remove_dir(skill_dir);
                        }
                    }
                    results.push(SkillTargetResult {
                        host_id: target.host_id,
                        display_name: target.display_name,
                        skill_file_path: skill_file.display().to_string(),
                        action: SkillTargetAction::Removed,
                        version: parsed.fields.get("version").cloned(),
                        reason: None,
                    });
                }
                Err(_) => {
                    results.push(SkillTargetResult {
                        host_id: target.host_id,
                        display_name: target.display_name,
                        skill_file_path: skill_file.display().to_string(),
                        action: SkillTargetAction::Failed,
                        version: None,
                        reason: Some("remove_failed".to_string()),
                    });
                }
            }
        }

        let symlink_path = default_symlink_path(&resolved_home);
        let symlink_state = uninstall_symlink(&resolved_home, &symlink_path);

        SkillSyncReport {
            eligible: true,
            version: "0.1.0".to_string(),
            cli_path: String::new(),
            targets: results,
            symlink_path: symlink_path.display().to_string(),
            symlink_state,
            cli_symlink_conflict: symlink_state == SkillSymlinkState::Conflict,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_cli_anchor_is_skills_dir_not_gemini_root() {
        let tmp = tempfile::tempdir().unwrap();
        // Creating only `.gemini` must NOT trigger `gemini-cli` or `antigravity`
        fs::create_dir_all(tmp.path().join(".gemini")).unwrap();
        let rep = SkillSelfRegistrar::sync(&SkillSyncOptions {
            cli_path: "/Applications/DoraVoice.app/Contents/MacOS/doravoice".to_string(),
            version: "0.1.0".to_string(),
            home_dir: Some(tmp.path().to_path_buf()),
            skill_dirs: Vec::new(),
        })
        .unwrap();
        assert!(
            rep.targets.is_empty(),
            "expected no targets when only ~/.gemini exists, got {:?}",
            rep.targets
        );

        // Creating `.gemini/skills` triggers ONLY `gemini-cli`
        fs::create_dir_all(tmp.path().join(".gemini/skills")).unwrap();
        let rep2 = SkillSelfRegistrar::sync(&SkillSyncOptions {
            cli_path: "/Applications/DoraVoice.app/Contents/MacOS/doravoice".to_string(),
            version: "0.1.0".to_string(),
            home_dir: Some(tmp.path().to_path_buf()),
            skill_dirs: Vec::new(),
        })
        .unwrap();
        assert_eq!(rep2.targets.len(), 1);
        assert_eq!(rep2.targets[0].host_id, "gemini-cli");
        assert_eq!(rep2.targets[0].action, SkillTargetAction::Created);
    }

    #[test]
    fn multi_host_sync_escapes_spaces_protects_user_owned_is_idempotent_and_uninstalls() {
        let tmp = tempfile::tempdir().unwrap();
        for dir in [
            ".agents",
            ".claude",
            ".codex",
            ".cursor",
            ".gemini/config",
            ".gemini/skills",
            ".config/opencode",
            ".dsh",
            ".windsurf/skills/doravoice",
        ] {
            fs::create_dir_all(tmp.path().join(dir)).unwrap();
        }
        let user_skill = tmp.path().join(".windsurf/skills/doravoice/SKILL.md");
        fs::write(&user_skill, "# Custom user skill\n").unwrap();

        let bundle_cli = "/tmp/My Apps/DoraVoice.app/Contents/MacOS/doravoice";
        let opts = SkillSyncOptions {
            cli_path: bundle_cli.to_string(),
            version: "0.1.0".to_string(),
            home_dir: Some(tmp.path().to_path_buf()),
            skill_dirs: Vec::new(),
        };

        let first = SkillSelfRegistrar::sync(&opts).unwrap();
        assert_eq!(first.targets.len(), 9);
        assert_eq!(
            first
                .targets
                .iter()
                .filter(|t| t.action == SkillTargetAction::Created)
                .count(),
            8
        );
        let ws = first
            .targets
            .iter()
            .find(|t| t.host_id == "windsurf")
            .unwrap();
        assert_eq!(ws.action, SkillTargetAction::SkippedUserOwned);
        assert_eq!(
            fs::read_to_string(&user_skill).unwrap(),
            "# Custom user skill\n"
        );

        let ag_skill_path = tmp
            .path()
            .join(".gemini/config/skills/doravoice/SKILL.md");
        let ag_content = fs::read_to_string(&ag_skill_path).unwrap();
        assert!(ag_content.len() < SKILL_SHELL_MAX_BYTES);
        assert!(ag_content.contains("\n  managed_by: \"doravoice\"\n"));
        assert!(ag_content.contains(SKILL_SENTINEL_LINE));
        if cfg!(unix) {
            assert!(ag_content.contains("'/tmp/My Apps/DoraVoice.app/Contents/MacOS/doravoice' skill"));
        }

        // Second sync is idempotent
        let second = SkillSelfRegistrar::sync(&opts).unwrap();
        assert_eq!(
            second
                .targets
                .iter()
                .filter(|t| t.action == SkillTargetAction::UpToDate)
                .count(),
            8
        );

        // Uninstall removes managed files, preserves user-owned
        let removed = SkillSelfRegistrar::uninstall(Some(tmp.path()), &[]);
        assert_eq!(
            removed
                .targets
                .iter()
                .filter(|t| t.action == SkillTargetAction::Removed)
                .count(),
            8
        );
        assert!(!ag_skill_path.exists());
        assert!(user_skill.exists());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_ancestor_skills_directory_on_sync_status_and_uninstall() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside_skills = outside.path().join("real_skills");
        fs::create_dir_all(&outside_skills).unwrap();

        let claude_root = tmp.path().join(".claude");
        fs::create_dir_all(&claude_root).unwrap();
        std::os::unix::fs::symlink(&outside_skills, claude_root.join("skills")).unwrap();

        let opts = SkillSyncOptions {
            cli_path: "/Applications/DoraVoice.app/Contents/MacOS/doravoice".to_string(),
            version: "0.1.0".to_string(),
            home_dir: Some(tmp.path().to_path_buf()),
            skill_dirs: Vec::new(),
        };
        let sync_rep = SkillSelfRegistrar::sync(&opts).unwrap();
        let claude_sync = sync_rep.targets.iter().find(|t| t.host_id == "claude").unwrap();
        assert_eq!(claude_sync.action, SkillTargetAction::SkippedUserOwned);
        assert!(!outside_skills.join("doravoice").exists());

        let status_rep = SkillSelfRegistrar::status(&opts);
        let claude_status = status_rep.targets.iter().find(|t| t.host_id == "claude").unwrap();
        assert_eq!(claude_status.action, SkillTargetAction::SkippedUserOwned);

        let rm_rep = SkillSelfRegistrar::uninstall(Some(tmp.path()), &[]);
        let claude_rm = rm_rep.targets.iter().find(|t| t.host_id == "claude").unwrap();
        assert_eq!(claude_rm.action, SkillTargetAction::SkippedUserOwned);
    }
}
