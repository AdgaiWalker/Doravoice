use doravoice_desktop::audio_cues::AudioCuePlayer;
use doravoice_desktop::dictation::{settle_captured_audio, DictationController};
use doravoice_desktop::engine_supervisor::{EngineSupervisor, SupervisorConfig};
use doravoice_desktop::gateway::{GatewayInfo, GatewayState};
use doravoice_desktop::ipc::{AppState, DesktopPlatform};
use dv_core::config::{AsrMode, DoraVoiceConfig};
use dv_core::memory::MemoryStore;
use dv_core::paths::DoraVoicePaths;
use dv_core::protocol::WorkerEngineKind;
use dv_core::storage::{SqliteStorageEngine, StorageEngine};
use dv_core::utterance::{AudioTier, UtteranceScene, UtteranceSceneState};
use dv_os::{ActiveAppContext, AppAndVault, CaretBounds, InputAndPasteTx, PasteResult};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

struct FakePlatform {
    pasted: Mutex<Vec<String>>,
    clipboard_kept: Mutex<Vec<String>>,
    focused_text: Mutex<Option<String>>,
    sticky_focused: AtomicBool,
    return_unverified: AtomicBool,
}

impl InputAndPasteTx for FakePlatform {
    fn is_secure_input_active(&self) -> bool {
        false
    }
    fn paste_with_receipt(&self, text: &str, _timeout: Duration) -> Result<PasteResult, String> {
        self.pasted.lock().unwrap().push(text.to_string());
        if !self.sticky_focused.load(Ordering::Acquire) {
            let mut f = self.focused_text.lock().unwrap();
            if let Some(cur) = f.as_mut() {
                cur.push_str(text);
            }
        }
        if self.return_unverified.load(Ordering::Acquire) {
            Ok(PasteResult::PostedUnverified { elapsed_ms: 1.5 })
        } else {
            Ok(PasteResult::ReceiptConfirmed { receipt_ms: 1.2 })
        }
    }
    fn keep_text_on_clipboard(&self, text: &str) -> Result<(), String> {
        self.clipboard_kept.lock().unwrap().push(text.to_string());
        Ok(())
    }
}

impl AppAndVault for FakePlatform {
    fn frontmost_app(&self) -> Option<ActiveAppContext> {
        Some(ActiveAppContext {
            app_id: "com.tencent.xinWeChat".to_string(),
            app_name: "微信".to_string(),
            window_title: "Chat".to_string(),
            ax_readable: true,
            ax_error: 0,
            probe_ms: 0.2,
        })
    }
    fn caret_bounds(&self) -> Option<CaretBounds> {
        None
    }
    fn read_focused_text_value(&self) -> Option<String> {
        self.focused_text.lock().unwrap().clone()
    }
    fn write_secret(&self, _k: &str, _v: &str) -> Result<(), String> {
        Ok(())
    }
    fn read_secret(&self, _k: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
}

fn make_harness(tmp: &tempfile::TempDir) -> (DoraVoicePaths, Arc<FakePlatform>, AppState, GatewayState, Arc<SqliteStorageEngine>) {
    let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
    paths.ensure_layout().unwrap();
    let storage = Arc::new(SqliteStorageEngine::open(paths.clone()).unwrap());
    let mut cfg = DoraVoiceConfig::default();
    cfg.asr.mode = AsrMode::Mock;
    let cfg_lock = Arc::new(RwLock::new(cfg));
    let mem_lock = Arc::new(RwLock::new(MemoryStore::default_demo_memory()));
    let cpu_lock = Arc::new(RwLock::new(false));
    let sup = Arc::new(EngineSupervisor::new(SupervisorConfig {
        worker_exe: PathBuf::from(env!("CARGO_BIN_EXE_doravoice")),
        ..Default::default()
    }));
    let plat = Arc::new(FakePlatform {
        pasted: Mutex::new(Vec::new()),
        clipboard_kept: Mutex::new(Vec::new()),
        focused_text: Mutex::new(None),
        sticky_focused: AtomicBool::new(false),
        return_unverified: AtomicBool::new(false),
    });
    let desktop_plat: Arc<dyn DesktopPlatform> = Arc::clone(&plat) as Arc<dyn DesktopPlatform>;

    let config_write_lock = Arc::new(Mutex::new(()));
    let dashscope_circuit = Arc::new(RwLock::new(
        doravoice_desktop::asr_router::DashScopeCircuitState::default(),
    ));
    let app_state = AppState {
        paths: paths.clone(),
        storage: Arc::clone(&storage),
        config: Arc::clone(&cfg_lock),
        config_write_lock: Arc::clone(&config_write_lock),
        memory: Arc::clone(&mem_lock),
        supervisor: Arc::clone(&sup),
        platform: desktop_plat,
        audio_cues: Arc::new(AudioCuePlayer::new(false)),
        gateway_info: RwLock::new(GatewayInfo {
            base_url: "http://127.0.0.1:47821".to_string(),
            ws_url: "ws://127.0.0.1:47821/ws".to_string(),
            token: "tok".to_string(),
        }),
        recording_state: RwLock::new("idle".to_string()),
        recording_mode: RwLock::new(None),
        level_norm: RwLock::new(None),
        auto_stop_countdown_secs: RwLock::new(None),
        live_preview_text: RwLock::new(None),
        overlay_hint: RwLock::new(None),
        off_focus_text: RwLock::new(None),
        active_engine_label: RwLock::new(None),
        active_style_mode: RwLock::new(dv_core::styles::StyleMode::AgentCode),
        paste_ledger: Arc::new(dv_os::PasteCommitLedger::new()),
        tray_sound_sync: RwLock::new(None),
        dashscope_circuit: Arc::clone(&dashscope_circuit),
        local_asr_ready: false,
        cpu_only: Arc::clone(&cpu_lock),
        dictation: Arc::new(DictationController::new()),
    };
    let gw_state = GatewayState {
        paths: paths.clone(),
        storage: Arc::clone(&storage),
        config: cfg_lock,
        config_write_lock,
        memory: mem_lock,
        memory_write_lock: Arc::new(Mutex::new(())),
        supervisor: sup,
        platform: Arc::clone(&plat) as Arc<dyn AppAndVault>,
        token: "tok".to_string(),
        web_dist_dir: None,
        default_worker_engine: WorkerEngineKind::Stub,
        local_model_dir: None,
        local_binary_ready: false,
        local_asr_ready: false,
        allow_loopback_ws: true,
        dashscope_circuit,
        cpu_only: cpu_lock,
        overlay_notifier: None,
        utterance_settled_notifier: None,
        audio_cues: None,
        tray_sound_sync: None,
        skill_report: Arc::new(RwLock::new(None)),
        ws_semaphore: Arc::new(tokio::sync::Semaphore::new(4)),
    };
    (paths, plat, app_state, gw_state, storage)
}

#[tokio::test]
async fn dictation_pipeline_gates_silence_and_settles_48k_speech_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let (paths, plat, app_state, gw_state, storage) = make_harness(&tmp);

    let scene = UtteranceScene {
        state: UtteranceSceneState::ActiveWindow,
        app_id: "com.tencent.xinWeChat".to_string(),
        app_name: "微信".to_string(),
        window_title: "Chat".to_string(),
    };

    // 1. Silent 48kHz audio -> gated by adaptive VAD, zero paste, zero DB row
    let silence = vec![0.0005f32; 48_000];
    let silent_res = settle_captured_audio(
        &app_state,
        &gw_state,
        "2026-12-29T08:00:00.000Z".to_string(),
        scene.clone(),
        &silence,
        48_000,
    )
    .await;
    assert!(silent_res.empty_vad);
    assert!(!silent_res.pasted);
    assert!(plat.pasted.lock().unwrap().is_empty());

    // 2. Audible 48kHz speech-like audio (quiet lead-in + loud syllable burst + quiet tail)
    //    -> resampled, transcribed, pasted, persisted, event logged
    let mut speech: Vec<f32> = vec![0.0005f32; 7_200];
    speech.extend((0..16_800).map(|i| 0.25 * (i as f32 * 0.05).sin()));
    speech.extend(vec![0.0005f32; 7_200]);
    let res = settle_captured_audio(
        &app_state,
        &gw_state,
        "2026-12-29T08:00:05.000Z".to_string(),
        scene,
        &speech,
        48_000,
    )
    .await;
    assert!(
        res.ok && res.pasted && !res.empty_vad,
        "unexpected outcome: {res:?}"
    );
    assert_eq!(res.action, "pasted");
    assert_eq!(plat.pasted.lock().unwrap().len(), 1);
    let handoff = storage.read_handoff_latest().unwrap().unwrap();
    assert_eq!(handoff.utterance.audio.tier, AudioTier::HotLocal);
    assert!(handoff.utterance.audio.bytes > 0);
    let rel_path = handoff
        .utterance
        .audio
        .local_rel_path
        .as_deref()
        .expect("expected local_rel_path for archived .opus");
    let opus_file = paths.home_dir.join(rel_path);
    assert!(
        opus_file.exists(),
        "expected archived .opus file at {}",
        opus_file.display()
    );
    assert!(paths.events_jsonl_path().exists());
}

#[tokio::test]
async fn blacklisted_app_hard_blocks_paste_archive_and_events() {
    let tmp = tempfile::tempdir().unwrap();
    let (paths, plat, app_state, gw_state, storage) = make_harness(&tmp);

    let black_scene = UtteranceScene {
        state: UtteranceSceneState::ActiveWindow,
        app_id: "com.1password.1password".to_string(),
        app_name: "1Password".to_string(),
        window_title: "Vault".to_string(),
    };
    let mut speech: Vec<f32> = vec![0.0005f32; 4_800];
    speech.extend((0..16_800).map(|i| 0.25 * (i as f32 * 0.05).sin()));
    let res = settle_captured_audio(
        &app_state,
        &gw_state,
        "2026-12-29T08:10:00.000Z".to_string(),
        black_scene,
        &speech,
        48_000,
    )
    .await;
    assert!(res.ok);
    assert!(!res.pasted);
    assert_eq!(res.action, "blacklisted_app_blocked");
    assert!(plat.pasted.lock().unwrap().is_empty());
    assert!(storage.read_handoff_latest().unwrap().is_none());
    assert!(!paths.events_jsonl_path().exists());
}

#[tokio::test]
async fn ax_unverified_paste_triggers_off_focus_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let (_paths, plat, app_state, gw_state, _storage) = make_harness(&tmp);
    *plat.focused_text.lock().unwrap() = Some("existing".to_string());
    plat.sticky_focused.store(true, Ordering::Release);

    let scene = UtteranceScene {
        state: UtteranceSceneState::ActiveWindow,
        app_id: "com.tencent.xinWeChat".to_string(),
        app_name: "微信".to_string(),
        window_title: "Chat".to_string(),
    };
    let mut speech: Vec<f32> = vec![0.0005f32; 4_800];
    speech.extend((0..16_800).map(|i| 0.25 * (i as f32 * 0.05).sin()));
    let res = settle_captured_audio(
        &app_state,
        &gw_state,
        "2026-12-29T08:20:00.000Z".to_string(),
        scene,
        &speech,
        48_000,
    )
    .await;
    assert!(res.ok);
    assert!(!res.pasted);
    assert_eq!(res.action, "off_focus_fallback");
    assert_eq!(plat.clipboard_kept.lock().unwrap().len(), 1);
    let recent = app_state.paste_ledger.recent();
    assert_eq!(recent.len(), 1);
    assert!(!recent[0].verified);
    assert!(recent[0].fallback_used);
}

#[tokio::test]
async fn unavailable_local_asr_archives_raw_audio_instead_of_dropping_or_pasting_stub() {
    let tmp = tempfile::tempdir().unwrap();
    let (paths, plat, app_state, gw_state, storage) = make_harness(&tmp);
    // Switch out of Mock to Qwen3Local while local_asr_ready = false
    {
        let mut cfg = app_state.config.write().unwrap();
        cfg.asr.mode = AsrMode::Qwen3Local;
    }

    let scene = UtteranceScene {
        state: UtteranceSceneState::ActiveWindow,
        app_id: "com.tencent.xinWeChat".to_string(),
        app_name: "微信".to_string(),
        window_title: "Chat".to_string(),
    };
    let mut speech: Vec<f32> = vec![0.0005f32; 4_800];
    speech.extend((0..16_800).map(|i| 0.25 * (i as f32 * 0.05).sin()));
    let res = settle_captured_audio(
        &app_state,
        &gw_state,
        "2026-12-29T08:30:00.000Z".to_string(),
        scene,
        &speech,
        48_000,
    )
    .await;
    assert!(!res.pasted);
    assert!(plat.pasted.lock().unwrap().is_empty());
    assert_eq!(res.action, "empty_transcript_archived");
    let latest = storage.get_latest(1).unwrap();
    assert_eq!(latest.len(), 1);
    let rel = latest[0].audio.local_rel_path.as_deref().expect("raw audio must be preserved");
    assert!(paths.home_dir.join(rel).exists());
}

#[tokio::test]
async fn posted_unverified_runs_ax_check_and_falls_back_when_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let (_paths, plat, app_state, gw_state, _storage) = make_harness(&tmp);
    plat.return_unverified.store(true, Ordering::Release);
    *plat.focused_text.lock().unwrap() = Some("existing".to_string());
    plat.sticky_focused.store(true, Ordering::Release);

    let scene = UtteranceScene {
        state: UtteranceSceneState::ActiveWindow,
        app_id: "com.tencent.xinWeChat".to_string(),
        app_name: "微信".to_string(),
        window_title: "Chat".to_string(),
    };
    let mut speech: Vec<f32> = vec![0.0005f32; 4_800];
    speech.extend((0..16_800).map(|i| 0.25 * (i as f32 * 0.05).sin()));

    // 1. PostedUnverified + unchanged AX -> off_focus_fallback, pasted = false
    let res = settle_captured_audio(
        &app_state,
        &gw_state,
        "2026-12-29T08:40:00.000Z".to_string(),
        scene.clone(),
        &speech,
        48_000,
    )
    .await;
    assert!(res.ok);
    assert!(!res.pasted);
    assert_eq!(res.action, "off_focus_fallback");
    assert_eq!(plat.clipboard_kept.lock().unwrap().len(), 1);
    let recent = app_state.paste_ledger.recent();
    let last = recent.last().unwrap();
    assert!(!last.verified);
    assert!(last.fallback_used);

    // 2. PostedUnverified + changed AX -> pasted with verified = true
    plat.sticky_focused.store(false, Ordering::Release);
    let res2 = settle_captured_audio(
        &app_state,
        &gw_state,
        "2026-12-29T08:40:05.000Z".to_string(),
        scene.clone(),
        &speech,
        48_000,
    )
    .await;
    assert!(res2.ok && res2.pasted);
    assert_eq!(res2.action, "pasted");
    assert!(app_state.paste_ledger.recent().last().unwrap().verified);

    // 3. PostedUnverified + before_ax = None -> pasted with verified = false
    *plat.focused_text.lock().unwrap() = None;
    let res3 = settle_captured_audio(
        &app_state,
        &gw_state,
        "2026-12-29T08:40:10.000Z".to_string(),
        scene,
        &speech,
        48_000,
    )
    .await;
    assert!(res3.ok && res3.pasted);
    assert_eq!(res3.action, "pasted");
    let recent3 = app_state.paste_ledger.recent();
    let last3 = recent3.last().unwrap();
    assert!(!last3.verified);
    assert!(!last3.fallback_used);
}
