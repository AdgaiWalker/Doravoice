use dv_core::{
    AsrMode, AudioTier, DoraVoiceConfig, DoraVoicePaths, DoraVoiceUtterance, MemoryStore,
    SqliteStorageEngine, StorageEngine, UtteranceAudioMeta, UtteranceCounts, UtteranceCues,
    UtteranceDevice, UtteranceDeviceKind, UtteranceOutputAction, UtteranceScene,
    UtteranceSceneState, DORAVOICE_UTTERANCE_SCHEMA,
};
use std::fs;
use std::path::Path;
use std::process::Command;

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_doravoice-rs")
}

fn make_utterance(id: &str, t_start: &str, t_end: &str, app_name: &str, text: &str) -> DoraVoiceUtterance {
    let char_count = text.chars().count();
    DoraVoiceUtterance {
        schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
        id: id.to_string(),
        t_start: t_start.to_string(),
        t_end: t_end.to_string(),
        ingested_at: t_end.to_string(),
        duration_ms: 2500,
        device: UtteranceDevice {
            kind: UtteranceDeviceKind::DesktopMac,
            model: "MacBookPro".to_string(),
            device_id: None,
        },
        output_action: UtteranceOutputAction::Pasted,
        scene: UtteranceScene {
            state: UtteranceSceneState::ActiveWindow,
            app_id: "com.example.app".to_string(),
            app_name: app_name.to_string(),
            window_title: "Main".to_string(),
        },
        verbatim_raw: text.to_string(),
        clean_text: text.to_string(),
        removed_fillers: Vec::new(),
        cues: UtteranceCues::default(),
        segments: Vec::new(),
        counts: UtteranceCounts {
            verbatim_chars: char_count,
            clean_chars: char_count,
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
        memory_replacements: Vec::new(),
    }
}

fn assert_isolated_output(stdout: &str, root: &Path) {
    let root_str = root.to_string_lossy();
    assert!(
        stdout.contains(root_str.as_ref()),
        "expected stdout to contain isolated root '{root_str}', got:\n{stdout}"
    );
    assert!(
        !stdout.contains("/.doravoice"),
        "stdout must never reference real ~/.doravoice:\n{stdout}"
    );
    assert!(
        !stdout.contains("\\.doravoice"),
        "stdout must never reference real ~/.doravoice:\n{stdout}"
    );
}

#[test]
fn cli_version_subcommand_works() {
    let out = Command::new(cli_bin())
        .arg("version")
        .output()
        .expect("run version");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.trim(), "doravoice-rs 0.1.0");
}

#[test]
fn cli_paths_isolated_before_and_after_subcommand_never_creates_files() {
    let tmp = tempfile::tempdir().unwrap();
    let expected = DoraVoicePaths::for_isolated_dir(tmp.path());

    for args in [
        vec!["--home", tmp.path().to_str().unwrap(), "paths"],
        vec!["paths", "--home", tmp.path().to_str().unwrap()],
    ] {
        let out = Command::new(cli_bin())
            .args(&args)
            .output()
            .expect("run paths");
        assert!(
            out.status.success(),
            "paths failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_isolated_output(&stdout, tmp.path());

        for key in [
            "home:",
            "index_sqlite:",
            "config_json:",
            "memory_md:",
            "stats_json:",
            "handoff_latest:",
            "events_jsonl:",
        ] {
            assert!(stdout.contains(key), "missing key {key} in:\n{stdout}");
        }
        assert!(stdout.contains(&expected.index_sqlite_path().display().to_string()));
        assert!(stdout.contains(&expected.config_path().display().to_string()));
        assert!(stdout.contains(&expected.memory_path().display().to_string()));
        assert!(stdout.contains(&expected.stats_path().display().to_string()));
        assert!(stdout.contains(&expected.handoff_latest_path().display().to_string()));
        assert!(stdout.contains(&expected.events_jsonl_path().display().to_string()));
    }

    assert!(
        !expected.home_dir.exists(),
        "paths subcommand must not create isolated doravoice directory"
    );
    assert!(
        !expected.index_sqlite_path().exists(),
        "paths subcommand must not create index.sqlite"
    );
}

#[test]
fn cli_status_handles_empty_and_populated_isolated_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DoraVoicePaths::for_isolated_dir(tmp.path());

    // 1. Fresh empty isolated dir
    let out_empty = Command::new(cli_bin())
        .args(["--home", tmp.path().to_str().unwrap(), "status"])
        .output()
        .expect("run status on empty dir");
    assert!(
        out_empty.status.success(),
        "status failed on empty dir: {}",
        String::from_utf8_lossy(&out_empty.stderr)
    );
    let stdout_empty = String::from_utf8_lossy(&out_empty.stdout);
    assert_isolated_output(&stdout_empty, tmp.path());
    assert!(stdout_empty.contains("config_json: absent"));
    assert!(stdout_empty.contains("stats_json: absent"));
    assert!(stdout_empty.contains("memory_md: absent"));
    assert!(!paths.index_sqlite_path().exists());

    // 2. Populated isolated dir
    paths.ensure_layout().unwrap();
    let mut cfg = DoraVoiceConfig::default();
    cfg.asr.mode = AsrMode::Qwen3Local;
    cfg.save(&paths).unwrap();

    let mem = MemoryStore::default_demo_memory();
    fs::write(paths.memory_path(), mem.to_markdown()).unwrap();

    let engine = SqliteStorageEngine::open(paths.clone()).unwrap();
    engine
        .insert_utterance(
            make_utterance(
                "utt_status000001",
                "2026-12-29T07:00:00.000Z",
                "2026-12-29T07:00:02.500Z",
                "WeChat",
                "状态检查测试文本",
            ),
            None,
            None,
        )
        .unwrap();

    let out_pop = Command::new(cli_bin())
        .args(["status", "--home", tmp.path().to_str().unwrap()])
        .output()
        .expect("run status on populated dir");
    assert!(out_pop.status.success());
    let stdout_pop = String::from_utf8_lossy(&out_pop.stdout);
    assert_isolated_output(&stdout_pop, tmp.path());
    assert!(stdout_pop.contains("config_json: present (asr=Qwen3Local"));
    assert!(stdout_pop.contains("stats_json: present"));
    assert!(stdout_pop.contains("lifetime=1 utterances"));
    assert!(stdout_pop.contains("memory_md: present (hotwords=4"));
    assert!(stdout_pop.contains("index_sqlite: present"));
}

#[test]
fn cli_search_handles_missing_index_and_seeded_short_and_fts_queries() {
    // 1. Empty dir: reports 0 results cleanly without creating index.sqlite
    let empty_tmp = tempfile::tempdir().unwrap();
    let empty_paths = DoraVoicePaths::for_isolated_dir(empty_tmp.path());
    let out_missing = Command::new(cli_bin())
        .args(["--home", empty_tmp.path().to_str().unwrap(), "search", "微信"])
        .output()
        .expect("run search on empty dir");
    assert!(out_missing.status.success());
    let stdout_missing = String::from_utf8_lossy(&out_missing.stdout);
    assert!(stdout_missing.contains("results: 0"));
    assert!(!empty_paths.index_sqlite_path().exists());

    // 2. Seeded dir: test <3-char Chinese LIKE fallback + >=3-char FTS5 trigram + --limit
    let seeded_tmp = tempfile::tempdir().unwrap();
    let seeded_paths = DoraVoicePaths::for_isolated_dir(seeded_tmp.path());
    let engine = SqliteStorageEngine::open(seeded_paths).unwrap();

    engine
        .insert_utterance(
            make_utterance(
                "utt_search000001",
                "2026-12-29T07:10:00.000Z",
                "2026-12-29T07:10:02.500Z",
                "WeChat",
                "打开微信给小晚发个消息",
            ),
            None,
            None,
        )
        .unwrap();
    engine
        .insert_utterance(
            make_utterance(
                "utt_search000002",
                "2026-12-29T07:11:00.000Z",
                "2026-12-29T07:11:02.500Z",
                "Terminal",
                "微信通知来了，测试Qwen3本地语音识别引擎",
            ),
            None,
            None,
        )
        .unwrap();

    // <3-char Chinese query ("微信" -> LIKE fallback matches both)
    let out_short = Command::new(cli_bin())
        .args(["--home", seeded_tmp.path().to_str().unwrap(), "search", "微信"])
        .output()
        .expect("run short query search");
    assert!(out_short.status.success());
    let stdout_short = String::from_utf8_lossy(&out_short.stdout);
    assert!(stdout_short.contains("results: 2"), "got:\n{stdout_short}");
    assert!(stdout_short.contains("utt_search000001"));
    assert!(stdout_short.contains("utt_search000002"));

    // --limit 1 with --home after subcommand
    let out_limit = Command::new(cli_bin())
        .args([
            "search",
            "微信",
            "--limit",
            "1",
            "--home",
            seeded_tmp.path().to_str().unwrap(),
        ])
        .output()
        .expect("run limited search");
    assert!(out_limit.status.success());
    let stdout_limit = String::from_utf8_lossy(&out_limit.stdout);
    assert!(stdout_limit.contains("results: 1"), "got:\n{stdout_limit}");

    // >=3-char FTS5 trigram query ("本地语音")
    let out_fts = Command::new(cli_bin())
        .args([
            "--home",
            seeded_tmp.path().to_str().unwrap(),
            "search",
            "本地语音",
        ])
        .output()
        .expect("run FTS5 trigram search");
    assert!(out_fts.status.success());
    let stdout_fts = String::from_utf8_lossy(&out_fts.stdout);
    assert!(stdout_fts.contains("results: 1"), "got:\n{stdout_fts}");
    assert!(stdout_fts.contains("utt_search000002"));
    assert!(!stdout_fts.contains("utt_search000001"));
}
