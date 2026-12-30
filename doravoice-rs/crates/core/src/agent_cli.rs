use crate::config::DoraVoiceConfig;
use crate::events::{
    align_within_window, read_events, redact_sensitive_text, redact_utterance_for_output,
    utterance_to_redacted_json, PersonalContextEvent,
};
use crate::memory::MemoryStore;
use crate::paths::{append_atomic_line, DoraVoicePaths};
use crate::skill_registrar::{
    SkillSelfRegistrar, SkillSyncOptions, SkillSyncReport, SKILL_SENTINEL_LINE,
};
use crate::storage::{
    ExportFormat, ExportOptions, SearchOptions, SqliteStorageEngine, StorageEngine, WindowOptions,
};
use crate::utterance::{AudioTier, DoraVoiceUtterance, StatsLedger, UtteranceDeviceKind};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

pub const DORAVOICE_CLI_VERSION: &str = "0.1.0";

const DISPATCH_COMMANDS: &[&str] = &[
    "skill",
    "latest",
    "window",
    "search",
    "timeline",
    "stats",
    "audio-dataset",
    "export",
    "skills",
    "status",
    "paths",
    "version",
    "--version",
    "help",
    "--help",
];

/// Returns true only when `args` explicitly invokes a known headless Agent CLI subcommand.
/// Safe for macOS `.app` GUI launches (returns false for empty args or `-psn_*`).
pub fn should_dispatch_cli(args: &[String]) -> bool {
    let mut i = 1usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--home" {
            i += 2;
            continue;
        }
        if arg.starts_with("--home=") {
            i += 1;
            continue;
        }
        return DISPATCH_COMMANDS.contains(&arg);
    }
    false
}

pub fn format_duration_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}h {mins}m {secs}s")
    } else if mins > 0 {
        format!("{mins}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

fn parse_global_args(raw_args: &[String]) -> Result<(Option<PathBuf>, Vec<String>), String> {
    let mut home_dir: Option<PathBuf> = None;
    let mut rest = Vec::new();
    let mut i = 1usize;

    while i < raw_args.len() {
        let arg = &raw_args[i];
        if arg == "--home" {
            let Some(val) = raw_args.get(i + 1) else {
                return Err("missing value for --home".to_string());
            };
            if val.trim().is_empty() {
                return Err("empty value for --home".to_string());
            }
            home_dir = Some(PathBuf::from(val));
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--home=") {
            if val.trim().is_empty() {
                return Err("empty value for --home".to_string());
            }
            home_dir = Some(PathBuf::from(val));
            i += 1;
        } else {
            rest.push(arg.clone());
            i += 1;
        }
    }
    Ok((home_dir, rest))
}

fn resolve_paths(home_dir: Option<&Path>) -> Result<DoraVoicePaths, String> {
    match home_dir {
        Some(root) => {
            let paths = DoraVoicePaths::for_isolated_dir(root);
            paths
                .assert_not_live_home()
                .map_err(|e| format!("invalid --home path: {e}"))?;
            Ok(paths)
        }
        None => DoraVoicePaths::from_env().map_err(|e| format!("failed to resolve paths: {e}")),
    }
}

fn resolve_self_cli_path() -> String {
    match std::env::current_exe() {
        Ok(p) => fs::canonicalize(&p).unwrap_or(p).display().to_string(),
        Err(_) => "doravoice".to_string(),
    }
}

fn append_read_audit(paths: &DoraVoicePaths, command: &str, result_count: usize, detail: &str) {
    let entry = json!({
        "ts": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "actor": "agent_cli",
        "command": command,
        "result_count": result_count,
        "detail": redact_sensitive_text(detail).0,
    });
    if let Ok(line) = serde_json::to_string(&entry) {
        let _ = append_atomic_line(&paths.audit_jsonl_path(), &line);
    }
}

fn parse_device_kind(raw: &str) -> Result<UtteranceDeviceKind, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "desktop_mac" => Ok(UtteranceDeviceKind::DesktopMac),
        "desktop_win" => Ok(UtteranceDeviceKind::DesktopWin),
        "desktop_linux" => Ok(UtteranceDeviceKind::DesktopLinux),
        "desktop_web" => Ok(UtteranceDeviceKind::DesktopWeb),
        "mobile_web" => Ok(UtteranceDeviceKind::MobileWeb),
        "external_ingest" => Ok(UtteranceDeviceKind::ExternalIngest),
        other => Err(format!("unknown device kind '{other}'")),
    }
}

fn parse_radius_secs(raw: &str) -> Result<i64, String> {
    let s = raw.trim().to_ascii_lowercase();
    let num_str = s.strip_suffix('s').unwrap_or(&s);
    num_str
        .parse::<i64>()
        .ok()
        .filter(|&v| v > 0)
        .ok_or_else(|| format!("invalid --radius '{raw}'"))
}

fn utterance_to_agent_json(
    paths: &DoraVoicePaths,
    u: DoraVoiceUtterance,
    include_verbatim: bool,
) -> Value {
    let audio_abs_path = u
        .audio
        .local_rel_path
        .as_deref()
        .map(|rel| paths.home_dir.join(rel))
        .filter(|p| p.exists())
        .map(|p| p.display().to_string());
    utterance_to_redacted_json(u, include_verbatim, audio_abs_path)
}

fn print_help(bin_name: &str) {
    println!(
        "{bin_name} {DORAVOICE_CLI_VERSION}\n\
\n\
Usage:\n\
  {bin_name} [--home <dir>] skill\n\
  {bin_name} [--home <dir>] stats [--json]\n\
  {bin_name} [--home <dir>] latest [--count N] [--verbatim] [--json]\n\
  {bin_name} [--home <dir>] window [--around <ISO> --radius <Ns>] [--from <ISO> --to <ISO>] [--limit N] [--verbatim] [--json]\n\
  {bin_name} [--home <dir>] search <query> [--since 24h|7d|30d|all] [--device <kind>] [--app <id>] [--limit N] [--verbatim] [--json]\n\
  {bin_name} [--home <dir>] timeline [--minutes N] [--with-visual] [--json]\n\
  {bin_name} [--home <dir>] audio-dataset [--since 7d|30d|all] [--from <ISO> --to <ISO>] [--format jsonl|manifest] [--out <path>]\n\
  {bin_name} [--home <dir>] export --format md|jsonl|csv [--since 7d|30d|all] [--from <ISO> --to <ISO>] [--query <q>] [--out <path>]\n\
  {bin_name} skills <sync|status|uninstall> [--skill-home <dir>] [--cli-path <path>] [--json]\n\
  {bin_name} [--home <dir>] status | paths | version"
    );
}

fn run_paths(paths: &DoraVoicePaths) {
    println!("home: {}", paths.home_dir.display());
    println!("personal_context: {}", paths.personal_context_dir.display());
    println!("index_sqlite: {}", paths.index_sqlite_path().display());
    println!("config_json: {}", paths.config_path().display());
    println!("memory_md: {}", paths.memory_path().display());
    println!("stats_json: {}", paths.stats_path().display());
    println!("handoff_latest: {}", paths.handoff_latest_path().display());
    println!("events_jsonl: {}", paths.events_jsonl_path().display());
    println!("audit_jsonl: {}", paths.audit_jsonl_path().display());
}

fn read_stats_readonly(paths: &DoraVoicePaths) -> Option<StatsLedger> {
    let raw = fs::read_to_string(paths.stats_path()).ok()?;
    serde_json::from_str::<StatsLedger>(&raw).ok()
}

fn run_skill(paths: &DoraVoicePaths) -> i32 {
    let cli_path = resolve_self_cli_path();
    let stats_line = match read_stats_readonly(paths) {
        Some(s) => format!(
            "today={} utterances / {} / {} clean chars, lifetime={} utterances / {} / {} clean chars",
            s.today.utterances,
            format_duration_ms(s.today.duration_ms),
            s.today.clean_chars,
            s.lifetime.utterances,
            format_duration_ms(s.lifetime.duration_ms),
            s.lifetime.clean_chars
        ),
        None => "empty (0 utterances)".to_string(),
    };

    let latest_line = if paths.index_sqlite_path().exists() {
        SqliteStorageEngine::open(paths.clone())
            .ok()
            .and_then(|st| st.get_latest(1).ok())
            .and_then(|mut v| v.pop())
            .map(|u| {
                format!(
                    "id={}, at={}..{}, duration={}, app={}, chars={}",
                    u.id,
                    u.t_start,
                    u.t_end,
                    format_duration_ms(u.duration_ms),
                    redact_sensitive_text(&u.scene.app_name).0,
                    u.counts.clean_chars
                )
            })
            .unwrap_or_else(|| "empty".to_string())
    } else {
        "empty".to_string()
    };

    let asr_mode = if paths.config_path().exists() {
        DoraVoiceConfig::load(paths)
            .map(|c| format!("{:?}", c.asr.mode))
            .unwrap_or_else(|_| "unknown".to_string())
    } else {
        "default (Auto)".to_string()
    };

    println!(
        "# DoraVoice Agent Guide\n\n\
DoraVoice captures raw 48 kHz voice audio, transcribes via dual-track ASR, and persists timestamped records locally. All analysis, summarization, review, and voice model training belong in the calling AI Agent Harness.\n\n\
## Live Status\n\
- Version: `{DORAVOICE_CLI_VERSION}`\n\
- CLI: `{cli_path}`\n\
- Home: `{}` · Context: `{}`\n\
- ASR Mode: `{asr_mode}`\n\
- Ledger: {stats_line}\n\
- Latest utterance: {latest_line}\n\n\
## Commands (Read-Only for Harness)\n\
- `doravoice stats [--json]` — Today & lifetime speaking duration (`duration_ms`), utterance count, clean/verbatim char counts.\n\
- `doravoice latest [--count N] [--verbatim] [--json]` — Most recent voice utterances with resolved `audio_abs_path`.\n\
- `doravoice window [--around <ISO> --radius 30s] [--from <ISO> --to <ISO>] [--limit N] [--verbatim] [--json]` — UTC physical time-window query (aligns with DoraZoom screenshots).\n\
- `doravoice search <query> [--since 24h|7d|30d|all] [--device <kind>] [--app <id>] [--limit N] [--verbatim] [--json]` — FTS5 trigram + short-CJK search.\n\
- `doravoice timeline [--minutes 60] [--with-visual] [--json]` — Recent speech events from `~/.personal-context/events.jsonl` with ±15s DoraZoom visual alignment.\n\
- `doravoice audio-dataset [--since 7d|30d|all] [--from <ISO> --to <ISO>] [--format jsonl|manifest] [--out <path>]` — Raw 48 kHz `.opus` audio + `verbatim_raw` training corpus manifest for TTS/ASR model training.\n\
- `doravoice export --format md|jsonl|csv [--since 7d|30d|all] [--from <ISO> --to <ISO>] [--query <q>] [--out <path>]` — Timestamped transcript export for review/summarization.\n\
- `doravoice skills status|sync|uninstall [--json]` — Manage Harness SKILL.md registration.\n\n\
## Privacy Boundaries\n\
- Credentials & PII are redacted as `[REDACTED:*]` before indexing and CLI output.\n\
- Password managers and secure inputs are never recorded.\n\
- Read queries append an audit line to `~/.personal-context/audit.jsonl` (`0600`).\n\n\
{SKILL_SENTINEL_LINE}",
        paths.home_dir.display(),
        paths.personal_context_dir.display()
    );
    0
}

fn run_status(paths: &DoraVoicePaths) -> i32 {
    println!("home: {}", paths.home_dir.display());

    let cfg_path = paths.config_path();
    if cfg_path.exists() {
        match DoraVoiceConfig::load(paths) {
            Ok(cfg) => println!(
                "config_json: present (asr={:?}, style={:?}, sound_feedback={}, quiet_whisper={})",
                cfg.asr.mode,
                cfg.styles.default_mode,
                cfg.ui.sound_feedback,
                cfg.audio.quiet_whisper_mode
            ),
            Err(e) => println!("config_json: error ({e})"),
        }
    } else {
        let cfg = DoraVoiceConfig::default();
        println!(
            "config_json: absent (defaults: asr={:?}, style={:?}, sound_feedback={}, quiet_whisper={})",
            cfg.asr.mode,
            cfg.styles.default_mode,
            cfg.ui.sound_feedback,
            cfg.audio.quiet_whisper_mode
        );
    }

    let stats_path = paths.stats_path();
    if stats_path.exists() {
        match read_stats_readonly(paths) {
            Some(stats) => println!(
                "stats_json: present (today={} utterances / {} / {} clean_chars, lifetime={} utterances / {} / {} clean_chars)",
                stats.today.utterances,
                format_duration_ms(stats.today.duration_ms),
                stats.today.clean_chars,
                stats.lifetime.utterances,
                format_duration_ms(stats.lifetime.duration_ms),
                stats.lifetime.clean_chars
            ),
            None => println!("stats_json: error (unreadable or invalid JSON)"),
        }
    } else {
        println!("stats_json: absent (0 utterances)");
    }

    let memory_path = paths.memory_path();
    if memory_path.exists() {
        match fs::read_to_string(&memory_path) {
            Ok(raw) => {
                let mem = MemoryStore::parse_markdown(&raw);
                println!(
                    "memory_md: present (hotwords={}, exact_rules={}, pending_suggestions={})",
                    mem.hotwords.len(),
                    mem.exact_rules.len(),
                    mem.pending_suggestions.len()
                );
            }
            Err(e) => println!("memory_md: error ({e})"),
        }
    } else {
        println!("memory_md: absent (hotwords=0, exact_rules=0, pending_suggestions=0)");
    }

    println!(
        "index_sqlite: {}",
        if paths.index_sqlite_path().exists() {
            "present"
        } else {
            "absent"
        }
    );
    println!(
        "handoff_latest: {}",
        if paths.handoff_latest_path().exists() {
            "present"
        } else {
            "absent"
        }
    );
    0
}

fn run_stats(paths: &DoraVoicePaths, args: &[String]) -> Result<(), String> {
    let as_json = args.iter().any(|a| a == "--json");
    let stats = if paths.index_sqlite_path().exists() {
        SqliteStorageEngine::open(paths.clone())
            .map_err(|e| format!("failed to open index.sqlite: {e}"))?
            .get_stats()
            .map_err(|e| format!("failed to read stats: {e}"))?
    } else if let Some(s) = read_stats_readonly(paths) {
        s
    } else {
        StatsLedger {
            schema: crate::utterance::DORAVOICE_STATS_SCHEMA.to_string(),
            updated_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            last_utterance: None,
            today: crate::utterance::StatsTodayBucket {
                date_utc: Utc::now().format("%Y-%m-%d").to_string(),
                ..Default::default()
            },
            lifetime: Default::default(),
        }
    };

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&stats).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "today: {} utterances · {} · {} clean chars ({} verbatim chars)",
            stats.today.utterances,
            format_duration_ms(stats.today.duration_ms),
            stats.today.clean_chars,
            stats.today.verbatim_chars
        );
        println!(
            "lifetime: {} utterances · {} · {} clean chars ({} verbatim chars)",
            stats.lifetime.utterances,
            format_duration_ms(stats.lifetime.duration_ms),
            stats.lifetime.clean_chars,
            stats.lifetime.verbatim_chars
        );
    }
    Ok(())
}

fn run_latest(paths: &DoraVoicePaths, args: &[String]) -> Result<(), String> {
    let mut count = 1usize;
    let mut verbatim = false;
    let mut as_json = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => as_json = true,
            "--verbatim" => verbatim = true,
            "--count" => {
                let Some(v) = args.get(i + 1) else {
                    return Err("missing value for --count".to_string());
                };
                count = v
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("invalid --count '{v}'"))?;
                i += 1;
            }
            s if s.starts_with("--count=") => {
                let v = &s["--count=".len()..];
                count = v
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("invalid --count '{v}'"))?;
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
        i += 1;
    }

    if !paths.index_sqlite_path().exists() {
        append_read_audit(paths, "latest", 0, "index_absent");
        if as_json {
            println!("[]");
        } else {
            println!("results: 0");
        }
        return Ok(());
    }

    let engine = SqliteStorageEngine::open(paths.clone())
        .map_err(|e| format!("failed to open index.sqlite: {e}"))?;
    let hits = engine
        .get_latest(count)
        .map_err(|e| format!("latest failed: {e}"))?;
    append_read_audit(paths, "latest", hits.len(), &format!("count={count}"));

    if as_json {
        let items: Vec<Value> = hits
            .into_iter()
            .map(|u| utterance_to_agent_json(paths, u, verbatim))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&items).map_err(|e| e.to_string())?
        );
    } else {
        println!("results: {}", hits.len());
        for u in hits {
            let clean = redact_sensitive_text(&u.clean_text).0;
            let app_safe = redact_sensitive_text(&u.scene.app_name).0;
            println!(
                "- {} | {} | {} | {} | {}",
                u.id,
                u.t_start,
                format_duration_ms(u.duration_ms),
                app_safe,
                clean
            );
            if verbatim {
                println!("  verbatim: {}", redact_sensitive_text(&u.verbatim_raw).0);
            }
        }
    }
    Ok(())
}

fn run_window(paths: &DoraVoicePaths, args: &[String]) -> Result<(), String> {
    let mut opts = WindowOptions::default();
    let mut verbatim = false;
    let mut as_json = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => as_json = true,
            "--verbatim" => verbatim = true,
            "--around" => {
                opts.around = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --around".to_string())?
                        .clone(),
                );
                i += 1;
            }
            "--radius" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --radius".to_string())?;
                opts.radius_seconds = Some(parse_radius_secs(raw)?);
                i += 1;
            }
            "--from" => {
                opts.from = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --from".to_string())?
                        .clone(),
                );
                i += 1;
            }
            "--to" => {
                opts.to = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --to".to_string())?
                        .clone(),
                );
                i += 1;
            }
            "--limit" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --limit".to_string())?;
                opts.limit = Some(
                    raw.parse::<usize>()
                        .ok()
                        .filter(|&n| n > 0)
                        .ok_or_else(|| format!("invalid --limit '{raw}'"))?,
                );
                i += 1;
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
        i += 1;
    }

    if !paths.index_sqlite_path().exists() {
        append_read_audit(paths, "window", 0, "index_absent");
        if as_json {
            println!("[]");
        } else {
            println!("results: 0");
        }
        return Ok(());
    }

    let engine = SqliteStorageEngine::open(paths.clone())
        .map_err(|e| format!("failed to open index.sqlite: {e}"))?;
    let hits = engine
        .window(&opts)
        .map_err(|e| format!("window failed: {e}"))?;
    append_read_audit(
        paths,
        "window",
        hits.len(),
        &format!(
            "around={:?},from={:?},to={:?}",
            opts.around, opts.from, opts.to
        ),
    );

    if as_json {
        let items: Vec<Value> = hits
            .into_iter()
            .map(|u| utterance_to_agent_json(paths, u, verbatim))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&items).map_err(|e| e.to_string())?
        );
    } else {
        println!("results: {}", hits.len());
        for u in hits {
            let clean = redact_sensitive_text(&u.clean_text).0;
            let app_safe = redact_sensitive_text(&u.scene.app_name).0;
            println!(
                "- {} | {} | {} | {} | {}",
                u.id,
                u.t_start,
                format_duration_ms(u.duration_ms),
                app_safe,
                clean
            );
            if verbatim {
                println!("  verbatim: {}", redact_sensitive_text(&u.verbatim_raw).0);
            }
        }
    }
    Ok(())
}

fn run_search(paths: &DoraVoicePaths, args: &[String]) -> Result<(), String> {
    let mut query_parts = Vec::new();
    let mut opts = SearchOptions {
        limit: Some(20),
        ..Default::default()
    };
    let mut verbatim = false;
    let mut as_json = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--json" => as_json = true,
            "--verbatim" => verbatim = true,
            "--limit" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --limit".to_string())?;
                opts.limit = Some(
                    val.parse::<usize>()
                        .ok()
                        .filter(|&n| n > 0)
                        .ok_or_else(|| format!("invalid --limit '{val}': expected positive integer"))?,
                );
                i += 1;
            }
            s if s.starts_with("--limit=") => {
                let val = &s["--limit=".len()..];
                opts.limit = Some(
                    val.parse::<usize>()
                        .ok()
                        .filter(|&n| n > 0)
                        .ok_or_else(|| format!("invalid --limit '{val}': expected positive integer"))?,
                );
            }
            "--since" => {
                opts.since = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --since".to_string())?
                        .clone(),
                );
                i += 1;
            }
            "--device" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --device".to_string())?;
                opts.device = Some(parse_device_kind(raw)?);
                i += 1;
            }
            "--app" => {
                opts.app_id = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --app".to_string())?
                        .clone(),
                );
                i += 1;
            }
            s if s.starts_with('-') => return Err(format!("unknown search flag '{s}'")),
            other => query_parts.push(other),
        }
        i += 1;
    }

    opts.query = query_parts.join(" ").trim().to_string();
    if opts.query.is_empty() {
        return Err("missing search query".to_string());
    }

    if !paths.index_sqlite_path().exists() {
        append_read_audit(paths, "search", 0, "index_absent");
        if as_json {
            println!("[]");
        } else {
            println!("results: 0 (index_sqlite absent at {})", paths.index_sqlite_path().display());
        }
        return Ok(());
    }

    let engine = SqliteStorageEngine::open(paths.clone())
        .map_err(|e| format!("failed to open index.sqlite: {e}"))?;
    let hits = engine
        .search(&opts)
        .map_err(|e| format!("search failed: {e}"))?;
    append_read_audit(paths, "search", hits.len(), &format!("query={}", opts.query));

    if as_json {
        let items: Vec<Value> = hits
            .into_iter()
            .map(|u| utterance_to_agent_json(paths, u, verbatim))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&items).map_err(|e| e.to_string())?
        );
    } else {
        println!("results: {}", hits.len());
        for u in hits {
            let clean = redact_sensitive_text(&u.clean_text).0;
            let app_safe = redact_sensitive_text(&u.scene.app_name).0;
            println!(
                "- {} | {} | {} | {}",
                u.id, u.t_start, app_safe, clean
            );
            if verbatim {
                println!("  verbatim: {}", redact_sensitive_text(&u.verbatim_raw).0);
            }
        }
    }
    Ok(())
}

fn run_timeline(paths: &DoraVoicePaths, args: &[String]) -> Result<(), String> {
    let mut minutes = 60i64;
    let mut with_visual = false;
    let mut as_json = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => as_json = true,
            "--with-visual" => with_visual = true,
            "--minutes" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --minutes".to_string())?;
                minutes = raw
                    .parse::<i64>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("invalid --minutes '{raw}'"))?;
                i += 1;
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
        i += 1;
    }

    let events = read_events(&paths.events_jsonl_path())
        .map_err(|e| format!("failed to read events.jsonl: {e}"))?;
    let cutoff = Utc::now() - ChronoDuration::minutes(minutes);

    let recent: Vec<&PersonalContextEvent> = events
        .iter()
        .filter(|e| {
            DateTime::parse_from_rfc3339(&e.t_end)
                .or_else(|_| DateTime::parse_from_rfc3339(&e.t_start))
                .map(|dt| dt.with_timezone(&Utc) >= cutoff)
                .unwrap_or(false)
        })
        .collect();

    let speech_events: Vec<&PersonalContextEvent> = recent
        .iter()
        .copied()
        .filter(|e| e.producer == "doravoice" || e.modality == "speech")
        .collect();

    let out_items: Vec<Value> = speech_events
        .iter()
        .map(|ev| {
            let aligned_visual: Vec<Value> = if with_visual {
                align_within_window(&events, &ev.t_start, 15)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|other| other.id != ev.id && other.producer != "doravoice")
                    .map(|other| serde_json::to_value(other).unwrap_or_else(|_| json!({})))
                    .collect()
            } else {
                Vec::new()
            };
            json!({
                "event": ev,
                "aligned_visual": aligned_visual,
            })
        })
        .collect();

    append_read_audit(
        paths,
        "timeline",
        out_items.len(),
        &format!("minutes={minutes},with_visual={with_visual}"),
    );

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&out_items).map_err(|e| e.to_string())?
        );
    } else {
        println!("timeline: {} speech events (last {minutes}m)", out_items.len());
        for (idx, ev) in speech_events.iter().enumerate() {
            let vis_count = out_items[idx]["aligned_visual"]
                .as_array()
                .map(|a| a.len())
                .unwrap_or(0);
            println!(
                "- {} | {} | {} | aligned_visual={} | {}",
                ev.id,
                ev.t_start,
                ev.scene.app_name,
                vis_count,
                ev.focus.emphasized_text.join(" / ")
            );
        }
    }
    Ok(())
}

fn since_to_from_iso(since: Option<&str>) -> Option<String> {
    let raw = since?.trim().to_ascii_lowercase();
    let now = Utc::now();
    let dur = match raw.as_str() {
        "all" | "" => return None,
        "24h" | "1d" => ChronoDuration::hours(24),
        "7d" => ChronoDuration::days(7),
        "30d" => ChronoDuration::days(30),
        other => {
            if let Some(d) = other.strip_suffix('d').and_then(|n| n.parse::<i64>().ok()) {
                ChronoDuration::days(d.max(1))
            } else if let Some(h) = other.strip_suffix('h').and_then(|n| n.parse::<i64>().ok()) {
                ChronoDuration::hours(h.max(1))
            } else {
                return None;
            }
        }
    };
    Some((now - dur).to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

fn run_audio_dataset(paths: &DoraVoicePaths, args: &[String]) -> Result<(), String> {
    let mut since: Option<String> = None;
    let mut from: Option<String> = None;
    let mut to: Option<String> = None;
    let mut format = "jsonl".to_string();
    let mut out_path: Option<PathBuf> = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--since" => {
                since = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --since".to_string())?
                        .clone(),
                );
                i += 1;
            }
            "--from" => {
                from = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --from".to_string())?
                        .clone(),
                );
                i += 1;
            }
            "--to" => {
                to = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --to".to_string())?
                        .clone(),
                );
                i += 1;
            }
            "--format" => {
                format = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --format".to_string())?
                    .to_ascii_lowercase();
                i += 1;
            }
            "--out" => {
                out_path = Some(PathBuf::from(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --out".to_string())?,
                ));
                i += 1;
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
        i += 1;
    }

    let effective_from = from.or_else(|| since_to_from_iso(since.as_deref()));
    let mut items = Vec::new();
    let mut total_duration_ms = 0u64;
    let mut total_bytes = 0u64;

    if paths.index_sqlite_path().exists() {
        let engine = SqliteStorageEngine::open(paths.clone())
            .map_err(|e| format!("failed to open index.sqlite: {e}"))?;
        let all = engine
            .window(&WindowOptions {
                from: effective_from,
                to,
                limit: Some(2000),
                ..Default::default()
            })
            .map_err(|e| format!("audio-dataset query failed: {e}"))?;

        for u in all {
            if u.audio.tier != AudioTier::HotLocal {
                continue;
            }
            let Some(rel) = u.audio.local_rel_path.as_deref() else {
                continue;
            };
            let abs = paths.home_dir.join(rel);
            if !abs.exists() {
                continue;
            }
            total_duration_ms += u.duration_ms;
            total_bytes += u.audio.bytes;
            let safe_u = redact_utterance_for_output(u, true);
            items.push(json!({
                "id": safe_u.id,
                "audio_path": abs.display().to_string(),
                "sha256": safe_u.audio.sha256,
                "bytes": safe_u.audio.bytes,
                "duration_ms": safe_u.duration_ms,
                "sample_rate": safe_u.audio.capture_profile.as_ref().map(|p| p.sample_rate).unwrap_or(48_000),
                "t_start": safe_u.t_start,
                "t_end": safe_u.t_end,
                "verbatim_raw": safe_u.verbatim_raw,
                "clean_text": safe_u.clean_text,
                "scene": safe_u.scene,
                "capture_profile": safe_u.audio.capture_profile,
            }));
        }
    }

    append_read_audit(
        paths,
        "audio-dataset",
        items.len(),
        &format!("format={format},duration_ms={total_duration_ms}"),
    );

    let output = if format == "manifest" {
        serde_json::to_string_pretty(&json!({
            "schema": "doravoice-audio-dataset/v1",
            "generated_at": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "count": items.len(),
            "total_duration_ms": total_duration_ms,
            "total_duration_human": format_duration_ms(total_duration_ms),
            "total_bytes": total_bytes,
            "items": items,
        }))
        .map_err(|e| e.to_string())?
    } else if format == "jsonl" {
        items
            .iter()
            .filter_map(|v| serde_json::to_string(v).ok())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        return Err(format!("unsupported --format '{format}' (expected jsonl|manifest)"));
    };

    if let Some(dest) = out_path {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&dest, format!("{output}\n")).map_err(|e| e.to_string())?;
        println!("wrote {} items to {}", items.len(), dest.display());
    } else if !output.is_empty() {
        println!("{output}");
    }
    Ok(())
}

fn run_export(paths: &DoraVoicePaths, args: &[String]) -> Result<(), String> {
    let mut format = ExportFormat::Md;
    let mut since = None;
    let mut from = None;
    let mut to = None;
    let mut query = None;
    let mut out_path: Option<PathBuf> = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--format" => {
                let raw = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --format".to_string())?
                    .to_ascii_lowercase();
                format = match raw.as_str() {
                    "md" | "markdown" => ExportFormat::Md,
                    "jsonl" => ExportFormat::Jsonl,
                    "csv" => ExportFormat::Csv,
                    other => return Err(format!("invalid --format '{other}'")),
                };
                i += 1;
            }
            "--since" => {
                since = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --since".to_string())?
                        .clone(),
                );
                i += 1;
            }
            "--from" => {
                from = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --from".to_string())?
                        .clone(),
                );
                i += 1;
            }
            "--to" => {
                to = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --to".to_string())?
                        .clone(),
                );
                i += 1;
            }
            "--query" => {
                query = Some(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --query".to_string())?
                        .clone(),
                );
                i += 1;
            }
            "--out" => {
                out_path = Some(PathBuf::from(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --out".to_string())?,
                ));
                i += 1;
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
        i += 1;
    }

    if !paths.index_sqlite_path().exists() {
        append_read_audit(paths, "export", 0, "index_absent");
        return Ok(());
    }

    let engine = SqliteStorageEngine::open(paths.clone())
        .map_err(|e| format!("failed to open index.sqlite: {e}"))?;
    let rendered = engine
        .export_utterances(&ExportOptions {
            format,
            since,
            from,
            to,
            device: None,
            app_id: None,
            query,
            out_path: out_path.clone(),
        })
        .map_err(|e| format!("export failed: {e}"))?;
    append_read_audit(paths, "export", 1, &format!("format={format:?}"));

    if let Some(dest) = out_path {
        println!("exported to {}", dest.display());
    } else {
        print!("{rendered}");
    }
    Ok(())
}

fn run_skills(args: &[String]) -> Result<(), String> {
    let mut sub = "status".to_string();
    let mut skill_home: Option<PathBuf> = None;
    let mut cli_path = resolve_self_cli_path();
    let mut as_json = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "sync" | "status" | "uninstall" => sub = args[i].clone(),
            "--json" => as_json = true,
            "--skill-home" => {
                skill_home = Some(PathBuf::from(
                    args.get(i + 1)
                        .ok_or_else(|| "missing value for --skill-home".to_string())?,
                ));
                i += 1;
            }
            "--cli-path" => {
                cli_path = args
                    .get(i + 1)
                    .ok_or_else(|| "missing value for --cli-path".to_string())?
                    .clone();
                i += 1;
            }
            other => return Err(format!("unknown skills argument '{other}'")),
        }
        i += 1;
    }

    let opts = SkillSyncOptions {
        cli_path,
        version: DORAVOICE_CLI_VERSION.to_string(),
        home_dir: skill_home.clone(),
        skill_dirs: Vec::new(),
    };

    let report: SkillSyncReport = match sub.as_str() {
        "sync" => SkillSelfRegistrar::sync(&opts)?,
        "status" => SkillSelfRegistrar::status(&opts),
        "uninstall" => SkillSelfRegistrar::uninstall(skill_home.as_deref(), &[]),
        other => return Err(format!("unknown skills subcommand '{other}'")),
    };

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "skills {sub}: {} target(s) · symlink={:?}{}",
            report.targets.len(),
            report.symlink_state,
            if report.cli_symlink_conflict {
                " (CONFLICT)"
            } else {
                ""
            }
        );
        for t in &report.targets {
            println!("  - {} ({:?}): {}", t.display_name, t.action, t.skill_file_path);
        }
    }
    Ok(())
}

pub fn run_agent_cli(raw_args: &[String], bin_name: &str) -> i32 {
    let (home_dir, rest) = match parse_global_args(raw_args) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("error: {err}");
            return 2;
        }
    };
    let cmd = rest.first().map(String::as_str).unwrap_or("help");

    let res = match cmd {
        "version" | "--version" => {
            println!("{bin_name} {DORAVOICE_CLI_VERSION}");
            Ok(())
        }
        "help" | "--help" => {
            print_help(bin_name);
            Ok(())
        }
        "skills" => run_skills(&rest[1..]),
        "paths" => resolve_paths(home_dir.as_deref()).map(|p| run_paths(&p)),
        "skill" => resolve_paths(home_dir.as_deref()).map(|p| {
            let _ = run_skill(&p);
        }),
        "status" => resolve_paths(home_dir.as_deref()).map(|p| {
            let _ = run_status(&p);
        }),
        "stats" => resolve_paths(home_dir.as_deref()).and_then(|p| run_stats(&p, &rest[1..])),
        "latest" => resolve_paths(home_dir.as_deref()).and_then(|p| run_latest(&p, &rest[1..])),
        "window" => resolve_paths(home_dir.as_deref()).and_then(|p| run_window(&p, &rest[1..])),
        "search" => resolve_paths(home_dir.as_deref()).and_then(|p| run_search(&p, &rest[1..])),
        "timeline" => resolve_paths(home_dir.as_deref()).and_then(|p| run_timeline(&p, &rest[1..])),
        "audio-dataset" => {
            resolve_paths(home_dir.as_deref()).and_then(|p| run_audio_dataset(&p, &rest[1..]))
        }
        "export" => resolve_paths(home_dir.as_deref()).and_then(|p| run_export(&p, &rest[1..])),
        other => Err(format!("unknown command '{other}'")),
    };

    match res {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("error: {err}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryReplacement, ReplacementKind};
    use crate::utterance::{
        UtteranceAudioMeta, UtteranceCounts, UtteranceCues, UtteranceDevice, UtteranceOutputAction,
        UtteranceScene, UtteranceSceneState, UtteranceSegment, DORAVOICE_UTTERANCE_SCHEMA,
    };

    #[test]
    fn agent_json_redacts_nested_fields_and_strips_raw_without_verbatim_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        let secret = "sk-proj-999988887777666655554444";
        let utt = DoraVoiceUtterance {
            schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
            id: "utt_agentredact1".to_string(),
            t_start: "2026-12-29T07:00:00.000Z".to_string(),
            t_end: "2026-12-29T07:00:01.000Z".to_string(),
            ingested_at: "2026-12-29T07:00:01.000Z".to_string(),
            duration_ms: 1000,
            device: UtteranceDevice {
                kind: UtteranceDeviceKind::DesktopMac,
                model: "Mac".to_string(),
                device_id: None,
            },
            output_action: UtteranceOutputAction::Pasted,
            scene: UtteranceScene {
                state: UtteranceSceneState::ActiveWindow,
                app_id: "com.example.app".to_string(),
                app_name: format!("Mail {secret}"),
                window_title: "alice@example.com".to_string(),
            },
            verbatim_raw: format!("raw {secret}"),
            clean_text: format!("clean {secret}"),
            removed_fillers: vec![secret.to_string()],
            cues: UtteranceCues::default(),
            segments: vec![UtteranceSegment {
                t0_ms: 0,
                t1_ms: 1000,
                t_abs_start: "2026-12-29T07:00:00.000Z".to_string(),
                t_abs_end: "2026-12-29T07:00:01.000Z".to_string(),
                raw: format!("seg raw {secret}"),
                clean: format!("seg clean {secret}"),
            }],
            counts: UtteranceCounts::default(),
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
            memory_replacements: vec![MemoryReplacement {
                from: secret.to_string(),
                to: "alice@example.com".to_string(),
                kind: ReplacementKind::Exact,
            }],
        };

        let compact = utterance_to_agent_json(&paths, utt.clone(), false);
        let compact_str = compact.to_string();
        assert!(!compact_str.contains(secret));
        assert!(!compact_str.contains("alice@example.com"));
        assert!(compact.get("verbatim_raw").is_none());
        assert!(compact.get("removed_fillers").is_none());
        assert!(compact["segments"][0].get("raw").is_none());

        let full = utterance_to_agent_json(&paths, utt, true);
        let full_str = full.to_string();
        assert!(!full_str.contains(secret));
        assert!(!full_str.contains("alice@example.com"));
        assert!(full.get("verbatim_raw").is_some());

        // Round 2: scene.app_id, device.model, device.device_id are also redacted
        let mut meta_utt = DoraVoiceUtterance::from_json_str(&serde_json::to_string(&make_test_utt_for_redaction(secret)).unwrap()).unwrap();
        meta_utt.scene.app_id = format!("com.example.{secret}");
        meta_utt.device.model = format!("Mac {secret}");
        meta_utt.device.device_id = Some(format!("dev-{secret}"));
        let projected = utterance_to_agent_json(&paths, meta_utt, false).to_string();
        assert!(!projected.contains(secret));
    }

    fn make_test_utt_for_redaction(secret: &str) -> DoraVoiceUtterance {
        let now = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        DoraVoiceUtterance {
            schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
            id: "utt_agentmeta001".to_string(),
            t_start: now.clone(),
            t_end: now.clone(),
            ingested_at: now,
            duration_ms: 1000,
            device: UtteranceDevice {
                kind: UtteranceDeviceKind::DesktopMac,
                model: format!("Mac {secret}"),
                device_id: Some(secret.to_string()),
            },
            output_action: UtteranceOutputAction::Pasted,
            scene: UtteranceScene {
                state: UtteranceSceneState::ActiveWindow,
                app_id: format!("com.app.{secret}"),
                app_name: "Test".to_string(),
                window_title: "Win".to_string(),
            },
            verbatim_raw: "ok".to_string(),
            clean_text: "ok".to_string(),
            removed_fillers: vec![],
            cues: UtteranceCues::default(),
            segments: vec![],
            counts: UtteranceCounts {
                verbatim_chars: 2,
                clean_chars: 2,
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
}
