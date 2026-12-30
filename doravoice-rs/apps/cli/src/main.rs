use dv_core::{
    analyze_wav_bytes, AdaptiveVadConfig, DoraVoiceConfig, DoraVoicePaths, MemoryStore,
    SearchOptions, SqliteStorageEngine, StatsLedger, StorageEngine,
};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use dv_os::{AppAndVault, AudioInput};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::time::Duration;

const USAGE: &str = "usage: doravoice-rs [--home <dir>] <version|paths|status|search <query> [--limit N]|spike-audio|spike-vad <dir>>";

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

fn run_paths(paths: &DoraVoicePaths) {
    println!("home: {}", paths.home_dir.display());
    println!("personal_context: {}", paths.personal_context_dir.display());
    println!("index_sqlite: {}", paths.index_sqlite_path().display());
    println!("config_json: {}", paths.config_path().display());
    println!("memory_md: {}", paths.memory_path().display());
    println!("stats_json: {}", paths.stats_path().display());
    println!("handoff_latest: {}", paths.handoff_latest_path().display());
    println!("events_jsonl: {}", paths.events_jsonl_path().display());
}

fn run_status(paths: &DoraVoicePaths) {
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
        match fs::read_to_string(&stats_path)
            .map_err(|e| e.to_string())
            .and_then(|raw| serde_json::from_str::<StatsLedger>(&raw).map_err(|e| e.to_string()))
        {
            Ok(stats) => println!(
                "stats_json: present (today={} utterances / {} clean_chars, lifetime={} utterances / {} clean_chars)",
                stats.today.utterances,
                stats.today.clean_chars,
                stats.lifetime.utterances,
                stats.lifetime.clean_chars
            ),
            Err(e) => println!("stats_json: error ({e})"),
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

    #[cfg(target_os = "macos")]
    {
        let audio = dv_os::MacAudioInput;
        match audio.preferred_device() {
            Ok(Some(dev)) => println!(
                "audio: {} ({:?}, {}Hz, ch={})",
                dev.name, dev.transport, dev.sample_rate, dev.channels
            ),
            Ok(None) => println!("audio: none"),
            Err(e) => println!("audio: error ({e})"),
        }
        let os = dv_os::MacOsPlatform;
        match os.frontmost_app() {
            Some(app) => println!(
                "frontmost_app: {} ({}) | ax_readable={}",
                app.app_name, app.app_id, app.ax_readable
            ),
            None => println!("frontmost_app: none"),
        }
    }

    #[cfg(target_os = "windows")]
    {
        let audio = dv_os::WinAudioInput;
        match audio.preferred_device() {
            Ok(Some(dev)) => println!(
                "audio: {} ({:?}, {}Hz, ch={})",
                dev.name, dev.transport, dev.sample_rate, dev.channels
            ),
            Ok(None) => println!("audio: none"),
            Err(e) => println!("audio: unavailable ({e})"),
        }
        let os = dv_os::WinOsPlatform;
        match os.frontmost_app() {
            Some(app) => println!(
                "frontmost_app: {} ({}) | ax_readable={}",
                app.app_name, app.app_id, app.ax_readable
            ),
            None => println!("frontmost_app: none"),
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        println!("audio: unavailable");
        println!("frontmost_app: unavailable");
    }
}

fn parse_search_args(args: &[String]) -> Result<(String, usize), String> {
    let mut query_parts = Vec::new();
    let mut limit: usize = 20;
    let mut i = 0usize;

    while i < args.len() {
        let arg = &args[i];
        if arg == "--limit" {
            let Some(val) = args.get(i + 1) else {
                return Err("missing value for --limit".to_string());
            };
            limit = val
                .parse::<usize>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| format!("invalid --limit '{val}': expected positive integer"))?;
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--limit=") {
            limit = val
                .parse::<usize>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| format!("invalid --limit '{val}': expected positive integer"))?;
            i += 1;
        } else if arg.starts_with('-') {
            return Err(format!("unknown search flag '{arg}'"));
        } else {
            query_parts.push(arg.as_str());
            i += 1;
        }
    }

    let query = query_parts.join(" ").trim().to_string();
    if query.is_empty() {
        return Err("missing search query".to_string());
    }
    Ok((query, limit))
}

fn run_search(paths: &DoraVoicePaths, args: &[String]) -> Result<(), String> {
    let (query, limit) = parse_search_args(args)?;
    let db_path = paths.index_sqlite_path();
    if !db_path.exists() {
        println!("results: 0 (index_sqlite absent at {})", db_path.display());
        return Ok(());
    }

    let engine = SqliteStorageEngine::open(paths.clone())
        .map_err(|e| format!("failed to open index.sqlite: {e}"))?;
    let hits = engine
        .search(&SearchOptions {
            query,
            limit: Some(limit),
            ..Default::default()
        })
        .map_err(|e| format!("search failed: {e}"))?;

    println!("results: {}", hits.len());
    for u in hits {
        println!(
            "- {} | {} | {} | {}",
            u.id, u.t_start, u.scene.app_name, u.clean_text
        );
    }
    Ok(())
}

fn main() {
    let raw_args: Vec<String> = env::args().collect();
    if dv_core::agent_cli::should_dispatch_cli(&raw_args) {
        let code = dv_core::agent_cli::run_agent_cli(&raw_args, "doravoice-rs");
        std::process::exit(code);
    }

    let (home_dir, rest) = match parse_global_args(&raw_args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("error: {err}\n{USAGE}");
            std::process::exit(2);
        }
    };

    let cmd = rest.first().map(|s| s.as_str()).unwrap_or("version");

    match cmd {
        "version" | "--version" => {
            println!("doravoice-rs 0.1.0");
        }
        "paths" => {
            let paths = match resolve_paths(home_dir.as_deref()) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(2);
                }
            };
            run_paths(&paths);
        }
        "status" => {
            let paths = match resolve_paths(home_dir.as_deref()) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(2);
                }
            };
            run_status(&paths);
        }
        "search" => {
            let paths = match resolve_paths(home_dir.as_deref()) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(2);
                }
            };
            if let Err(e) = run_search(&paths, &rest[1..]) {
                eprintln!("error: {e}");
                std::process::exit(2);
            }
        }
        "spike-audio" => {
            #[cfg(target_os = "macos")]
            {
                let audio = dv_os::MacAudioInput;
                match audio.list_input_devices() {
                    Ok(devs) => {
                        println!("=== COREAUDIO INPUT DEVICES ({}) ===", devs.len());
                        for d in &devs {
                            println!(
                                "  - {} | sr={}Hz | ch={} | transport={:?} | default={} | recommended={}",
                                d.name, d.sample_rate, d.channels, d.transport, d.is_system_default, d.recommended
                            );
                        }
                    }
                    Err(e) => eprintln!("ERR list_input_devices: {e}"),
                }
                match audio.preferred_device() {
                    Ok(Some(p)) => println!("SELECTED_PHYSICAL_MIC: {} ({:?}, {}Hz)", p.name, p.transport, p.sample_rate),
                    Ok(None) => println!("SELECTED_PHYSICAL_MIC: NONE"),
                    Err(e) => eprintln!("ERR preferred_device: {e}"),
                }
                match audio.run_lockfree_probe(Duration::from_millis(1500)) {
                    Ok(r) => {
                        println!(
                            "LOCKFREE_RTRB_PROBE: dev={} sr={}Hz ch={} elapsed={:.1}ms written={} read={} overflows={} peak={:.1}dBFS",
                            r.device_name, r.sample_rate, r.channels, r.elapsed_ms, r.frames_written, r.frames_read, r.ring_overflows, r.peak_db
                        );
                    }
                    Err(e) => eprintln!("ERR run_lockfree_probe: {e}"),
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                println!("spike-audio only runs live capture on macOS");
            }
        }
        "spike-vad" => {
            let dir = rest.get(1).map(|s| s.as_str()).unwrap_or(".");
            let cfg = AdaptiveVadConfig::default();
            println!("=== ADAPTIVE VAD REPORT (snr_margin=+{}dB, floor_min={}dBFS) ===", cfg.snr_margin_db, cfg.min_threshold_db);
            if let Ok(entries) = fs::read_dir(Path::new(dir)) {
                let mut paths: Vec<_> = entries
                    .filter_map(|e| e.ok().map(|x| x.path()))
                    .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with("_native.wav")))
                    .collect();
                paths.sort();
                for p in paths {
                    let bytes = fs::read(&p).expect("read wav");
                    match analyze_wav_bytes(&bytes, &cfg) {
                        Ok(rep) => println!(
                            "  {} | sr={}Hz dur={:.2}s | rms={:.1}dB peak={:.1}dB | floor={:.1}dB thr={:.1}dB | active={}/{} ({:.1}%) | has_speech={} ({})",
                            p.file_name().unwrap().to_string_lossy(),
                            rep.sample_rate, rep.duration_s,
                            rep.global_rms_db, rep.peak_db,
                            rep.noise_floor_db, rep.adaptive_threshold_db,
                            rep.active_frames, rep.total_frames, rep.active_ratio * 100.0,
                            rep.has_speech, rep.reason
                        ),
                        Err(e) => eprintln!("  ERR {}: {e}", p.display()),
                    }
                }
            }
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}
