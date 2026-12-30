use chrono::{Duration as ChronoDuration, SecondsFormat, Utc};
use dv_core::audio_archive::encode_pcm_f32_to_ogg_opus;
use dv_core::events::{
    append_event, append_speech_event, DeicticFocusResult, PersonalContextEvent,
    PersonalContextScene, PERSONAL_CONTEXT_SCHEMA,
};
use dv_core::skill_registrar::{SKILL_SENTINEL_LINE, SKILL_SHELL_MAX_BYTES};
use dv_core::{
    AudioTier, CaptureProfile, DoraVoicePaths, DoraVoiceUtterance, SqliteStorageEngine,
    StorageEngine, UtteranceAudioMeta, UtteranceCounts, UtteranceCues, UtteranceDevice,
    UtteranceDeviceKind, UtteranceOutputAction, UtteranceScene, UtteranceSceneState,
    DORAVOICE_UTTERANCE_SCHEMA,
};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn extract_skill_command(skill_md: &str) -> String {
    let mut in_fence = false;
    for line in skill_md.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence && !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    panic!("no fenced shell command found in SKILL.md:\n{skill_md}");
}

fn make_real_opus(freq_hz: f32) -> Vec<u8> {
    let pcm: Vec<f32> = (0..24_000)
        .map(|i| 0.25 * (2.0 * std::f32::consts::PI * freq_hz * (i as f32) / 48_000.0).sin())
        .collect();
    encode_pcm_f32_to_ogg_opus(&pcm, 48_000, 48_000).expect("encode real 48kHz OggOpus")
}

#[test]
fn downloaded_app_bundle_auto_registers_skill_and_serves_full_harness_contract() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Place the desktop binary inside a realistic downloaded macOS .app bundle path WITH SPACES
    let bundle_cli: PathBuf = tmp
        .path()
        .join("My Apps")
        .join("DoraVoice.app")
        .join("Contents")
        .join("MacOS")
        .join("doravoice");
    fs::create_dir_all(bundle_cli.parent().unwrap()).unwrap();
    let src_bin = env!("CARGO_BIN_EXE_doravoice");
    fs::hard_link(src_bin, &bundle_cli)
        .or_else(|_| fs::copy(src_bin, &bundle_cli).map(|_| ()))
        .expect("stage bundle binary");

    // 2. Prepare isolated skill_home with 8 managed harnesses + 1 user-owned Windsurf SKILL.md
    let skill_home = tmp.path().join("skill_home");
    for rel in [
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
        fs::create_dir_all(skill_home.join(rel)).unwrap();
    }
    let user_windsurf_skill = skill_home.join(".windsurf/skills/doravoice/SKILL.md");
    fs::write(&user_windsurf_skill, "# User owned custom skill\n").unwrap();

    // 3. Seed isolated DORAVOICE_HOME & PERSONAL_CONTEXT_DIR with real .opus audio + DoraZoom visual event
    let data_root = tmp.path().join("dv_data");
    let paths = DoraVoicePaths::for_isolated_dir(&data_root);
    paths.ensure_layout().unwrap();
    let storage = SqliteStorageEngine::open(paths.clone()).unwrap();

    let now = Utc::now();
    let t1_start = (now - ChronoDuration::seconds(90)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let t1_end = (now - ChronoDuration::seconds(85)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let t2_start = (now - ChronoDuration::seconds(30)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let t2_end = (now - ChronoDuration::seconds(24)).to_rfc3339_opts(SecondsFormat::Millis, true);

    let ogg1 = make_real_opus(440.0);
    let ogg2 = make_real_opus(523.25);

    let utt1 = DoraVoiceUtterance {
        schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
        id: "utt_harness00001".to_string(),
        t_start: t1_start.clone(),
        t_end: t1_end.clone(),
        ingested_at: t1_end.clone(),
        duration_ms: 5_000,
        device: UtteranceDevice {
            kind: UtteranceDeviceKind::DesktopMac,
            model: "MacBookPro".to_string(),
            device_id: None,
        },
        output_action: UtteranceOutputAction::Pasted,
        scene: UtteranceScene {
            state: UtteranceSceneState::ActiveWindow,
            app_id: "com.tencent.xinWeChat".to_string(),
            app_name: "微信".to_string(),
            window_title: "Chat".to_string(),
        },
        verbatim_raw: "嗯今天想整理语音数据集训练本地模型".to_string(),
        clean_text: "今天想整理语音数据集训练本地模型".to_string(),
        removed_fillers: vec!["嗯".to_string()],
        cues: UtteranceCues::default(),
        segments: Vec::new(),
        counts: UtteranceCounts {
            verbatim_chars: "嗯今天想整理语音数据集训练本地模型".chars().count(),
            clean_chars: "今天想整理语音数据集训练本地模型".chars().count(),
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
        memory_replacements: Vec::new(),
    };
    let utt2 = DoraVoiceUtterance {
        id: "utt_harness00002".to_string(),
        t_start: t2_start.clone(),
        t_end: t2_end.clone(),
        ingested_at: t2_end.clone(),
        duration_ms: 6_000,
        scene: UtteranceScene {
            state: UtteranceSceneState::ActiveWindow,
            app_id: "com.google.antigravity".to_string(),
            app_name: "Antigravity".to_string(),
            window_title: "Workspace".to_string(),
        },
        verbatim_raw: "啊结合刚才圈选的界面做个复盘".to_string(),
        clean_text: "结合刚才圈选的界面做个复盘".to_string(),
        counts: UtteranceCounts {
            verbatim_chars: "啊结合刚才圈选的界面做个复盘".chars().count(),
            clean_chars: "结合刚才圈选的界面做个复盘".chars().count(),
        },
        ..utt1.clone()
    };

    let ins1 = storage.insert_utterance(utt1, Some(&ogg1), None).unwrap();
    let ins2 = storage.insert_utterance(utt2, Some(&ogg2), None).unwrap();
    append_speech_event(&paths, &ins1.utterance).unwrap();
    append_speech_event(&paths, &ins2.utterance).unwrap();

    // Seed a DoraZoom visual event within 10 seconds of utt2
    let vis_t = (now - ChronoDuration::seconds(26)).to_rfc3339_opts(SecondsFormat::Millis, true);
    append_event(
        &paths.events_jsonl_path(),
        &PersonalContextEvent {
            schema: PERSONAL_CONTEXT_SCHEMA.to_string(),
            id: "dz_visual00001".to_string(),
            t_start: vis_t.clone(),
            t_end: vis_t,
            modality: "visual".to_string(),
            producer: "dorazoom".to_string(),
            scene: PersonalContextScene {
                app_id: "com.google.antigravity".to_string(),
                app_name: "Antigravity".to_string(),
                window_title: Some("Workspace".to_string()),
            },
            intent: "screenshot_callout".to_string(),
            focus: DeicticFocusResult {
                emphasized_text: vec!["红圈标注按钮".to_string()],
                ..Default::default()
            },
            habit: None,
            redacted_count: 0,
            artifact_ref: None,
        },
    )
    .unwrap();

    // 4. First launch sync via bundle binary
    let sync_out = Command::new(&bundle_cli)
        .args([
            "skills",
            "sync",
            "--skill-home",
            skill_home.to_str().unwrap(),
            "--json",
        ])
        .env("DORAVOICE_HOME", &paths.home_dir)
        .env("PERSONAL_CONTEXT_DIR", &paths.personal_context_dir)
        .output()
        .expect("run skills sync");
    assert!(
        sync_out.status.success(),
        "skills sync failed: {}",
        String::from_utf8_lossy(&sync_out.stderr)
    );
    let sync_json: Value = serde_json::from_slice(&sync_out.stdout).unwrap();
    let targets = sync_json["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 9);
    let created_count = targets.iter().filter(|t| t["action"] == "created").count();
    assert_eq!(created_count, 8, "expected 8 created, got: {sync_json}");
    let ws = targets.iter().find(|t| t["host_id"] == "windsurf").unwrap();
    assert_eq!(ws["action"], "skipped_user_owned");
    assert_eq!(
        fs::read_to_string(&user_windsurf_skill).unwrap(),
        "# User owned custom skill\n"
    );
    if cfg!(unix) {
        assert_eq!(sync_json["symlink_state"], "linked");
    }

    // Re-run sync -> idempotent up_to_date
    let sync2_out = Command::new(&bundle_cli)
        .args([
            "skills",
            "sync",
            "--skill-home",
            skill_home.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run second skills sync");
    assert!(sync2_out.status.success());
    let sync2_json: Value = serde_json::from_slice(&sync2_out.stdout).unwrap();
    assert_eq!(
        sync2_json["targets"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["action"] == "up_to_date")
            .count(),
        8
    );

    // 5. Real Harness invocation proof: strip PATH so `doravoice` is NOT on PATH,
    //    and execute the EXACT shell command from generated SKILL.md!
    let ag_skill_path = skill_home.join(".gemini/config/skills/doravoice/SKILL.md");
    let ag_skill_md = fs::read_to_string(&ag_skill_path).unwrap();
    assert!(ag_skill_md.len() < SKILL_SHELL_MAX_BYTES);
    let cmd_from_skill = extract_skill_command(&ag_skill_md);

    let skill_exec = Command::new("sh")
        .args(["-c", &cmd_from_skill])
        .env("PATH", "/usr/bin:/bin")
        .env("DORAVOICE_HOME", &paths.home_dir)
        .env("PERSONAL_CONTEXT_DIR", &paths.personal_context_dir)
        .output()
        .expect("execute SKILL.md command");
    assert!(
        skill_exec.status.success(),
        "SKILL.md command failed: {}\nstderr: {}",
        cmd_from_skill,
        String::from_utf8_lossy(&skill_exec.stderr)
    );
    let guide_stdout = String::from_utf8_lossy(&skill_exec.stdout);
    assert!(guide_stdout.contains(SKILL_SENTINEL_LINE));
    assert!(guide_stdout.contains("11s"));
    for cmd_name in [
        "doravoice stats",
        "doravoice latest",
        "doravoice window",
        "doravoice search",
        "doravoice timeline",
        "doravoice audio-dataset",
        "doravoice export",
    ] {
        assert!(
            guide_stdout.contains(cmd_name),
            "guide missing {cmd_name}:\n{guide_stdout}"
        );
    }

    // 6. Verify every Harness consumer command
    let run_bundle = |args: &[&str]| -> String {
        let o = Command::new(&bundle_cli)
            .args(args)
            .env("DORAVOICE_HOME", &paths.home_dir)
            .env("PERSONAL_CONTEXT_DIR", &paths.personal_context_dir)
            .output()
            .expect("run bundle cmd");
        assert!(
            o.status.success(),
            "cmd {:?} failed: {}",
            args,
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    };

    // stats --json
    let stats_val: Value = serde_json::from_str(&run_bundle(&["stats", "--json"])).unwrap();
    assert_eq!(stats_val["today"]["duration_ms"], 11_000);
    assert_eq!(stats_val["lifetime"]["duration_ms"], 11_000);
    assert_eq!(stats_val["lifetime"]["utterances"], 2);

    // latest --count 2 --verbatim --json
    let latest_val: Value =
        serde_json::from_str(&run_bundle(&["latest", "--count", "2", "--verbatim", "--json"]))
            .unwrap();
    let arr = latest_val.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["id"], "utt_harness00002");
    assert_eq!(arr[0]["verbatim_raw"], "啊结合刚才圈选的界面做个复盘");
    assert!(PathBuf::from(arr[0]["audio_abs_path"].as_str().unwrap()).exists());

    // search & window
    let search_val: Value =
        serde_json::from_str(&run_bundle(&["search", "语音数据", "--json"])).unwrap();
    assert_eq!(search_val.as_array().unwrap().len(), 1);
    let win_val: Value = serde_json::from_str(&run_bundle(&[
        "window",
        "--around",
        &t2_start,
        "--radius",
        "10s",
        "--json",
    ]))
    .unwrap();
    assert_eq!(win_val.as_array().unwrap().len(), 1);

    // timeline --minutes 120 --with-visual --json (aligned DoraZoom visual event!)
    let tl_val: Value = serde_json::from_str(&run_bundle(&[
        "timeline",
        "--minutes",
        "120",
        "--with-visual",
        "--json",
    ]))
    .unwrap();
    let tl_arr = tl_val.as_array().unwrap();
    assert_eq!(tl_arr.len(), 2);
    let utt2_entry = tl_arr
        .iter()
        .find(|e| e["event"]["scene"]["app_name"] == "Antigravity")
        .expect("find utt2 timeline entry");
    let visuals = utt2_entry["aligned_visual"].as_array().unwrap();
    assert_eq!(visuals.len(), 1, "expected aligned DoraZoom visual event");
    assert_eq!(visuals[0]["producer"], "dorazoom");

    // audio-dataset --format jsonl (training corpus with real .opus files + verbatim_raw)
    let ds_out = run_bundle(&["audio-dataset", "--format", "jsonl"]);
    let ds_lines: Vec<&str> = ds_out.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(ds_lines.len(), 2);
    for line in ds_lines {
        let item: Value = serde_json::from_str(line).unwrap();
        assert_eq!(item["sample_rate"], 48_000);
        assert!(PathBuf::from(item["audio_path"].as_str().unwrap()).exists());
        assert!(!item["sha256"].as_str().unwrap().is_empty());
        assert!(item["duration_ms"].as_u64().unwrap() > 0);
        assert!(!item["verbatim_raw"].as_str().unwrap().is_empty());
    }

    // export --format md
    let md = run_bundle(&["export", "--format", "md"]);
    assert!(md.contains("结合刚才圈选的界面做个复盘"));

    // audit.jsonl exists with 0600 permissions on Unix
    let audit_path = paths.audit_jsonl_path();
    assert!(audit_path.exists());
    let audit_txt = fs::read_to_string(&audit_path).unwrap();
    assert!(audit_txt.lines().count() >= 5);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&audit_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "audit.jsonl must be 0600, got {mode:o}");
    }

    // 7. Uninstall cleans managed files and preserves user-owned Windsurf SKILL.md
    let un_out = Command::new(&bundle_cli)
        .args([
            "skills",
            "uninstall",
            "--skill-home",
            skill_home.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run skills uninstall");
    assert!(un_out.status.success());
    assert!(!ag_skill_path.exists());
    assert!(user_windsurf_skill.exists());
}
