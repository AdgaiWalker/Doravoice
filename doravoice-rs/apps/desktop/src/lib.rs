pub mod asr_router;
pub mod audio_cues;
pub mod dictation;
pub mod engine_supervisor;
pub mod engines;
pub mod gateway;
pub mod ipc;
pub mod overlay;
pub mod tray;
pub mod ux_episodes;
pub mod worker;

use crate::audio_cues::AudioCuePlayer;
use crate::engine_supervisor::{EngineSupervisor, SupervisorConfig};
use crate::gateway::{
    generate_session_token, start_gateway, GatewayInfo, GatewayState, DEFAULT_DEV_GATEWAY_ADDR,
};
use crate::ipc::{perform_re_paste_latest, AppState, DesktopPlatform};
use crate::overlay::emit_overlay_state;
use dv_core::config::DoraVoiceConfig;
use dv_core::paths::DoraVoicePaths;
use dv_core::protocol::WorkerEngineKind;
use dv_core::storage::SqliteStorageEngine;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use tauri::{Manager, WindowEvent};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

fn default_platform() -> Arc<dyn DesktopPlatform> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(dv_os::MacOsPlatform)
    }
    #[cfg(target_os = "windows")]
    {
        Arc::new(dv_os::WinOsPlatform)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        compile_error!("DoraVoice desktop currently targets macOS and Windows")
    }
}

fn resolve_gateway_bind_addr() -> SocketAddr {
    let raw = std::env::var("DORAVOICE_RS_GATEWAY_BIND")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_DEV_GATEWAY_ADDR.to_string());
    let addr: SocketAddr = raw
        .parse()
        .unwrap_or_else(|_| DEFAULT_DEV_GATEWAY_ADDR.parse().unwrap());
    // Never bind the live legacy port 47820 unless explicitly requested outside tests
    if addr.port() == 47820 {
        DEFAULT_DEV_GATEWAY_ADDR.parse().unwrap()
    } else {
        addr
    }
}

fn resolve_web_dist_dir() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let bundled = parent.join("../Resources/web-dist");
            if bundled.is_dir() {
                return Some(bundled);
            }
        }
    }
    let candidates = [
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../web-ui/dist"),
        PathBuf::from("apps/web-ui/dist"),
    ];
    candidates.into_iter().find(|p| p.is_dir())
}

pub fn auto_register_skills_on_launch(paths: &DoraVoicePaths) -> Option<dv_core::SkillSyncReport> {
    if std::env::var("DORAVOICE_SKILL_AUTO_REGISTER")
        .ok()
        .as_deref()
        == Some("0")
    {
        tracing::info!("Agent Skill auto-registration disabled via DORAVOICE_SKILL_AUTO_REGISTER=0");
        return None;
    }

    let skill_home = crate::gateway::resolve_safe_skill_home(paths)?;
    let cli_path = std::env::current_exe()
        .ok()
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p))
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "doravoice".to_string());

    let opts = dv_core::SkillSyncOptions {
        cli_path,
        version: dv_core::agent_cli::DORAVOICE_CLI_VERSION.to_string(),
        home_dir: Some(skill_home),
        skill_dirs: Vec::new(),
    };
    match dv_core::SkillSelfRegistrar::sync(&opts) {
        Ok(report) => {
            let managed = report
                .targets
                .iter()
                .filter(|t| {
                    matches!(
                        t.action,
                        dv_core::SkillTargetAction::Created
                            | dv_core::SkillTargetAction::Updated
                            | dv_core::SkillTargetAction::UpToDate
                    )
                })
                .count();
            tracing::info!(
                "Auto-registered DoraVoice Agent Skill across {managed} harness(es) (symlink={:?})",
                report.symlink_state
            );
            Some(report)
        }
        Err(err) => {
            tracing::warn!("Agent Skill auto-registration skipped: {err}");
            None
        }
    }
}

pub fn run_desktop() {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let paths = DoraVoicePaths::from_env().unwrap_or_else(|err| {
        panic!("failed to resolve DoraVoicePaths: {err}");
    });
    let is_first_launch = !paths.config_path().exists();
    paths
        .ensure_layout()
        .expect("failed to initialize DoraVoice directory layout");

    let initial_skill_report = auto_register_skills_on_launch(&paths);
    let skill_report_lock = Arc::new(RwLock::new(initial_skill_report));

    let cfg = DoraVoiceConfig::load(&paths).unwrap_or_default();
    let initial_style_mode = cfg.styles.default_mode;
    let sound_enabled = cfg.ui.sound_feedback;
    let memory = GatewayState::load_memory_from_disk(&paths);
    let storage = Arc::new(SqliteStorageEngine::open(paths.clone()).expect("open index.sqlite"));
    let config_lock = Arc::new(RwLock::new(cfg));
    let memory_lock = Arc::new(RwLock::new(memory));
    let config_write_lock = Arc::new(Mutex::new(()));
    let cpu_only_lock = Arc::new(RwLock::new(false));
    let dashscope_circuit_lock =
        Arc::new(RwLock::new(asr_router::DashScopeCircuitState::default()));
    let local_model_dir = engines::speech_swift::resolve_default_local_model_dir();
    let local_binary_ready = engines::speech_swift::resolve_server_binary(None).is_some()
        || engines::speech_swift::resolve_cli_binary(None).is_some();
    let local_asr_ready = local_model_dir.is_some() && local_binary_ready;
    let default_worker_engine = if local_asr_ready {
        tracing::info!(
            "Auto-detected local Qwen3-ASR model at {:?}",
            local_model_dir.as_ref()
        );
        WorkerEngineKind::SpeechSwift
    } else {
        tracing::warn!("Local Qwen3-ASR model/binary not detected; cloud-only or archive-only mode");
        WorkerEngineKind::Stub
    };
    let supervisor = Arc::new(EngineSupervisor::new(SupervisorConfig::default()));
    let platform = default_platform();
    let audio_cues = Arc::new(AudioCuePlayer::new(sound_enabled));
    let audio_cues_for_gw = Arc::clone(&audio_cues);
    let session_token = generate_session_token();
    let bind_addr = resolve_gateway_bind_addr();

    let recording_state = RwLock::new("idle".to_string());
    let dictation = Arc::new(dictation::DictationController::new());

    let app_state = Arc::new(AppState {
        paths: paths.clone(),
        storage: Arc::clone(&storage),
        config: Arc::clone(&config_lock),
        config_write_lock: Arc::clone(&config_write_lock),
        memory: Arc::clone(&memory_lock),
        supervisor: Arc::clone(&supervisor),
        platform: Arc::clone(&platform),
        audio_cues,
        gateway_info: RwLock::new(GatewayInfo {
            base_url: format!("http://{bind_addr}"),
            ws_url: format!("ws://{bind_addr}/ws"),
            token: session_token.clone(),
        }),
        recording_state,
        recording_mode: RwLock::new(None),
        level_norm: RwLock::new(None),
        auto_stop_countdown_secs: RwLock::new(None),
        live_preview_text: RwLock::new(None),
        overlay_hint: RwLock::new(None),
        off_focus_text: RwLock::new(None),
        active_engine_label: RwLock::new(None),
        active_style_mode: RwLock::new(initial_style_mode),
        paste_ledger: Arc::new(dv_os::PasteCommitLedger::new()),
        tray_sound_sync: RwLock::new(None),
        dashscope_circuit: Arc::clone(&dashscope_circuit_lock),
        local_asr_ready,
        cpu_only: Arc::clone(&cpu_only_lock),
        dictation,
    });

    let app_handle_slot: Arc<RwLock<Option<tauri::AppHandle>>> = Arc::new(RwLock::new(None));
    let notifier_handle_slot = Arc::clone(&app_handle_slot);
    let notifier_app_state = Arc::clone(&app_state);
    let overlay_notifier: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        if let Some(h) = notifier_handle_slot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            emit_overlay_state(h, &notifier_app_state.current_overlay_payload());
        }
    });

    let settled_handle_slot = Arc::clone(&app_handle_slot);
    let utterance_settled_notifier: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |utt_id: &str| {
        if let Some(h) = settled_handle_slot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            use tauri::Emitter;
            let _ = h.emit("doravoice://utterance-settled", utt_id.to_string());
        }
    });

    let tray_sync_app_state = Arc::clone(&app_state);
    let tray_sound_sync_cb: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(move |enabled: bool| {
        if let Some(cb) = tray_sync_app_state
            .tray_sound_sync
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            cb(enabled);
        }
    });

    let gateway_state = Arc::new(GatewayState {
        paths,
        storage,
        config: config_lock,
        config_write_lock,
        memory: memory_lock,
        memory_write_lock: Arc::new(std::sync::Mutex::new(())),
        supervisor,
        platform,
        token: session_token,
        web_dist_dir: resolve_web_dist_dir(),
        default_worker_engine,
        local_model_dir,
        local_binary_ready,
        local_asr_ready,
        allow_loopback_ws: false,
        dashscope_circuit: dashscope_circuit_lock,
        cpu_only: cpu_only_lock,
        overlay_notifier: Some(overlay_notifier),
        utterance_settled_notifier: Some(utterance_settled_notifier),
        audio_cues: Some(audio_cues_for_gw),
        tray_sound_sync: Some(tray_sound_sync_cb),
        skill_report: skill_report_lock,
        ws_semaphore: Arc::new(tokio::sync::Semaphore::new(4)),
    });

    let repaste_shortcut = Shortcut::new(Some(Modifiers::ALT | Modifiers::SHIFT), Code::KeyV);
    let cancel_shortcut = dictation::cancel_shortcut();
    let state_for_shortcut = Arc::clone(&app_state);
    let state_for_setup = Arc::clone(&app_state);
    let gateway_state_for_setup = Arc::clone(&gateway_state);

    tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        if shortcut == &repaste_shortcut {
                            if let Err(err) = perform_re_paste_latest(&state_for_shortcut) {
                                tracing::warn!("hotkey re-paste failed: {err}");
                            }
                        } else if shortcut == &cancel_shortcut
                            && (state_for_shortcut.dictation.is_recording()
                                || state_for_shortcut.dictation.is_settling())
                        {
                            state_for_shortcut
                                .dictation
                                .cancel(&state_for_shortcut, Some(app));
                        }
                    }
                })
                .build(),
        )
        .manage(Arc::clone(&app_state))
        .manage(Arc::clone(&gateway_state))
        .invoke_handler(tauri::generate_handler![
            ipc::get_gateway_info,
            ipc::re_paste_latest,
            ipc::toggle_sound_feedback,
            ipc::get_runtime_status,
            ipc::start_dictation,
            ipc::stop_dictation,
            ipc::cancel_dictation,
            ipc::open_data_folder,
            overlay::reset_overlay_position,
            overlay::start_overlay_drag,
        ])
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            } else if window.label() == overlay::OVERLAY_WINDOW_LABEL {
                #[cfg(not(target_os = "macos"))]
                if let WindowEvent::Moved(pos) = event {
                    if !overlay::is_programmatic_move() && window.is_visible().unwrap_or(false) {
                        let scale = window.scale_factor().unwrap_or(1.0).max(1.0);
                        let lx = (pos.x as f64 / scale).round() as i32;
                        let ly = (pos.y as f64 / scale).round() as i32;
                        if let Some(st) = window.app_handle().try_state::<Arc<AppState>>() {
                            let _w = st
                                .config_write_lock
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            let mut cfg = st.config.read().unwrap_or_else(|e| e.into_inner()).clone();
                            let next_pos = dv_core::config::OverlayPosition { x: lx, y: ly };
                            if cfg.ui.overlay_pos != Some(next_pos) {
                                cfg.ui.overlay_pos = Some(next_pos);
                                if let Ok(saved) = cfg.save(&st.paths) {
                                    *st.config.write().unwrap_or_else(|e| e.into_inner()) = saved;
                                }
                            }
                        }
                    }
                }
                #[cfg(target_os = "macos")]
                let _ = event;
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            *app_handle_slot.write().unwrap_or_else(|e| e.into_inner()) = Some(handle.clone());
            #[cfg(target_os = "macos")]
            {
                let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
                let state_for_move = Arc::clone(&state_for_setup);
                dv_os::macos_panel::set_overlay_moved_callback(Arc::new(move |lx, ly, ep| {
                    let _w = state_for_move
                        .config_write_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if dv_os::macos_panel::current_move_epoch() != ep {
                        return;
                    }
                    let mut cfg = state_for_move
                        .config
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    let next_pos = dv_core::config::OverlayPosition { x: lx, y: ly };
                    if cfg.ui.overlay_pos != Some(next_pos) {
                        cfg.ui.overlay_pos = Some(next_pos);
                        if let Ok(saved) = cfg.save(&state_for_move.paths) {
                            *state_for_move.config.write().unwrap_or_else(|e| e.into_inner()) =
                                saved;
                        }
                    }
                }));
            }
            overlay::configure_native_overlay(&handle);

            // Always pre-warm local zero-Python Qwen3-ASR weights off the UI thread when installed
            // so both local streaming and instant cloud-error fallback run in ~100 ms (~14 MB idle RSS).
            if default_worker_engine == WorkerEngineKind::SpeechSwift {
                let sup_warm = Arc::clone(&state_for_setup.supervisor);
                let model_warm = gateway_state_for_setup
                    .local_model_dir
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned());
                std::thread::Builder::new()
                    .name("dv-local-asr-warmup".to_string())
                    .spawn(move || {
                        if let Err(err) =
                            sup_warm.warmup(WorkerEngineKind::SpeechSwift, model_warm, false)
                        {
                            tracing::info!("background local ASR warmup skipped: {err}");
                        } else {
                            tracing::info!("background local Qwen3-ASR warmup complete");
                        }
                    })
                    .ok();
            }

            // Start embedded axum HTTP/WS gateway on dedicated Tokio runtime thread
            let state_for_gw_update = Arc::clone(&state_for_setup);
            let gw_state = Arc::clone(&gateway_state_for_setup);
            std::thread::Builder::new()
                .name("dv-axum-gateway".to_string())
                .spawn(move || {
                    let rt = tokio::runtime::Builder::new_multi_thread()
                        .enable_all()
                        .build()
                        .expect("tokio runtime for axum gateway");
                    rt.block_on(async move {
                        match start_gateway(bind_addr, gw_state).await {
                            Ok(gw) => {
                                {
                                    let mut info = state_for_gw_update
                                        .gateway_info
                                        .write()
                                        .unwrap_or_else(|e| e.into_inner());
                                    info.base_url = gw.base_url.clone();
                                    info.ws_url = gw.ws_url.clone();
                                }
                                tracing::info!(
                                    "DoraVoice embedded gateway listening at {}",
                                    gw.base_url
                                );
                                // Keep gateway alive for the lifetime of the desktop process
                                std::future::pending::<()>().await;
                            }
                            Err(err) => {
                                tracing::error!("failed to bind embedded gateway: {err}");
                            }
                        }
                    });
                })
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;

            tray::setup_tray(
                &handle,
                Arc::clone(&state_for_setup),
                Arc::clone(&gateway_state_for_setup),
            )?;

            if let Err(err) = app.global_shortcut().register(repaste_shortcut) {
                tracing::warn!("global shortcut Option+Shift+V registration skipped: {err}");
            }

            let needs_onboarding = is_first_launch;

            #[cfg(target_os = "macos")]
            {
                let start_tap = |app_for_opt: Arc<AppState>,
                                 gw_for_opt: Arc<GatewayState>,
                                 handle_for_opt: tauri::AppHandle| {
                    let (ev_tx, mut ev_rx) =
                        tokio::sync::mpsc::unbounded_channel::<dv_os::macos_hotkey::RightOptionEvent>();
                    tauri::async_runtime::spawn(async move {
                        use dv_os::macos_hotkey::RightOptionEvent;
                        while let Some(ev) = ev_rx.recv().await {
                            tracing::info!("Right Option event: {ev:?}");
                            match ev {
                                RightOptionEvent::Pressed => {
                                    let active_sid = app_for_opt.dictation.active_session_id();
                                    if active_sid != 0 {
                                        let s = Arc::clone(&app_for_opt);
                                        let g = Arc::clone(&gw_for_opt);
                                        let h = handle_for_opt.clone();
                                        let task = tauri::async_runtime::spawn(async move {
                                            let _ = dictation::stop_and_settle_session(
                                                &s,
                                                &g,
                                                Some(&h),
                                                Some(active_sid),
                                            )
                                            .await;
                                        });
                                        app_for_opt.dictation.register_settlement_task(task);
                                    } else if let Err(err) = app_for_opt.dictation.start_from_hotkey(
                                        &app_for_opt,
                                        Some(Arc::clone(&gw_for_opt)),
                                        Some(&handle_for_opt),
                                    ) {
                                        tracing::warn!("Right Option start skipped: {err}");
                                    }
                                }
                                RightOptionEvent::Released => {
                                    app_for_opt.dictation.on_right_option_released(
                                        Arc::clone(&app_for_opt),
                                        Arc::clone(&gw_for_opt),
                                        Some(handle_for_opt.clone()),
                                    );
                                }
                                RightOptionEvent::CancelledByCombo => {
                                    app_for_opt
                                        .dictation
                                        .cancel_hotkey_session(&app_for_opt, Some(&handle_for_opt));
                                }
                            }
                        }
                    });
                    dv_os::macos_hotkey::RightOptionTap::start(move |ev| {
                        let _ = ev_tx.send(ev);
                    })
                };

                let ax_ok = dv_os::macos_hotkey::is_accessibility_trusted();
                tracing::info!("macOS accessibility_trusted={ax_ok}");
                if !ax_ok {
                    let _ = dv_os::macos_hotkey::request_accessibility_prompt();
                }

                let tap_slot: Arc<std::sync::Mutex<Option<dv_os::macos_hotkey::RightOptionTap>>> =
                    Arc::new(std::sync::Mutex::new(None));
                if ax_ok {
                    match start_tap(
                        Arc::clone(&state_for_setup),
                        Arc::clone(&gateway_state_for_setup),
                        handle.clone(),
                    ) {
                        Ok(tap) => {
                            *tap_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(tap);
                        }
                        Err(err) => {
                            tracing::warn!("Right Option CGEventTap unavailable: {err}");
                        }
                    }
                }
                app.manage(Arc::clone(&tap_slot));

                // Continuous Accessibility & RightOptionTap health watcher: recovers cleanly
                // when permission is granted later, revoked+regranted, or tap fails at startup.
                {
                    let tap_slot_watch = Arc::clone(&tap_slot);
                    let app_watch = Arc::clone(&state_for_setup);
                    let gw_watch = Arc::clone(&gateway_state_for_setup);
                    let handle_watch = handle.clone();
                    tauri::async_runtime::spawn(async move {
                        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(3));
                        ticker.tick().await;
                        loop {
                            ticker.tick().await;
                            let trusted = dv_os::macos_hotkey::is_accessibility_trusted();
                            let tap_healthy = tap_slot_watch
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .as_ref()
                                .map(|t| t.is_healthy())
                                .unwrap_or(false);
                            let has_tap = tap_slot_watch
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .is_some();
                            if trusted && !tap_healthy {
                                if has_tap {
                                    let mut guard = tap_slot_watch
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    if let Some(mut old) = guard.take() {
                                        old.stop();
                                    }
                                    app_watch
                                        .dictation
                                        .cancel_hotkey_session(&app_watch, Some(&handle_watch));
                                    tracing::warn!("RightOptionTap unhealthy; recreating");
                                }
                                match start_tap(
                                    Arc::clone(&app_watch),
                                    Arc::clone(&gw_watch),
                                    handle_watch.clone(),
                                ) {
                                    Ok(tap) => {
                                        let mut guard = tap_slot_watch
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner());
                                        if let Some(mut old) = guard.take() {
                                            old.stop();
                                        }
                                        *guard = Some(tap);
                                        tracing::info!(
                                            "Accessibility active; RightOptionTap bound live"
                                        );
                                    }
                                    Err(err) => {
                                        tracing::warn!("RightOptionTap live bind failed: {err}");
                                    }
                                }
                            } else if !trusted && has_tap {
                                let mut guard = tap_slot_watch
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                if let Some(mut old) = guard.take() {
                                    old.stop();
                                }
                                app_watch
                                    .dictation
                                    .cancel_hotkey_session(&app_watch, Some(&handle_watch));
                                tracing::warn!("Accessibility revoked; RightOptionTap detached");
                            }
                        }
                    });
                }
            }

            if needs_onboarding {
                tray::open_main_settings_window(&handle);
            }

            let state_for_reap = Arc::clone(&state_for_setup);
            tauri::async_runtime::spawn(async move {
                let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
                ticker.tick().await;
                loop {
                    ticker.tick().await;
                    if state_for_reap.supervisor.reap_if_idle() {
                        tracing::info!("reaped idle ASR worker process");
                    }
                }
            });

            #[cfg(target_os = "macos")]
            {
                let handle_for_sec = handle.clone();
                let state_for_sec = Arc::clone(&state_for_setup);
                let monitor = dv_os::macos_hotkey::SecureInputMonitor::start(
                    dv_os::macos_hotkey::SECURE_INPUT_POLL_INTERVAL,
                    move |transition| {
                        use dv_os::macos_hotkey::SecureInputTransition;
                        tracing::debug!("macOS SecureEventInput transition: {transition:?}");
                        match transition {
                            SecureInputTransition::EnteredSecureInput => {
                                if state_for_sec.dictation.is_recording() {
                                    state_for_sec
                                        .dictation
                                        .cancel(&state_for_sec, Some(&handle_for_sec));
                                }
                                if handle_for_sec
                                    .global_shortcut()
                                    .is_registered(cancel_shortcut)
                                {
                                    let _ =
                                        handle_for_sec.global_shortcut().unregister(cancel_shortcut);
                                }
                                if !handle_for_sec
                                    .global_shortcut()
                                    .is_registered(repaste_shortcut)
                                {
                                    let _ =
                                        handle_for_sec.global_shortcut().register(repaste_shortcut);
                                }
                            }
                            SecureInputTransition::ExitedSecureInput => {
                                if !handle_for_sec
                                    .global_shortcut()
                                    .is_registered(repaste_shortcut)
                                {
                                    let _ =
                                        handle_for_sec.global_shortcut().register(repaste_shortcut);
                                }
                                if state_for_sec.dictation.is_recording()
                                    && !handle_for_sec
                                        .global_shortcut()
                                        .is_registered(cancel_shortcut)
                                {
                                    let _ =
                                        handle_for_sec.global_shortcut().register(cancel_shortcut);
                                }
                            }
                        }
                        emit_overlay_state(&handle_for_sec, &state_for_sec.current_overlay_payload());
                    },
                );
                app.manage(monitor);
            }

            emit_overlay_state(&handle, &state_for_setup.current_overlay_payload());

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running DoraVoice Tauri application");
}
