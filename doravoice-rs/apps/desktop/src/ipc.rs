use crate::audio_cues::{AudioCueKind, AudioCuePlayer};
use crate::dictation::{stop_and_settle, DictationController, DictationOutcome};
use crate::engine_supervisor::EngineSupervisor;
use crate::gateway::{GatewayInfo, GatewayState};
use crate::overlay::OverlayStatePayload;
use dv_core::config::{AsrMode, DoraVoiceConfig};
use dv_core::memory::MemoryStore;
use dv_core::paths::DoraVoicePaths;
use dv_core::storage::SqliteStorageEngine;
use dv_core::styles::{style_for_app_id, StyleMode};
use dv_os::{AppAndVault, InputAndPasteTx, PasteResult};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tauri::State;

pub trait DesktopPlatform: InputAndPasteTx + AppAndVault + Send + Sync {}
impl<T: InputAndPasteTx + AppAndVault + Send + Sync> DesktopPlatform for T {}

pub struct AppState {
    pub paths: DoraVoicePaths,
    pub storage: Arc<SqliteStorageEngine>,
    pub config: Arc<RwLock<DoraVoiceConfig>>,
    pub config_write_lock: Arc<Mutex<()>>,
    pub memory: Arc<RwLock<MemoryStore>>,
    pub supervisor: Arc<EngineSupervisor>,
    pub platform: Arc<dyn DesktopPlatform>,
    pub audio_cues: Arc<AudioCuePlayer>,
    pub gateway_info: RwLock<GatewayInfo>,
    pub recording_state: RwLock<String>,
    pub recording_mode: RwLock<Option<String>>,
    pub level_norm: RwLock<Option<f32>>,
    pub auto_stop_countdown_secs: RwLock<Option<u8>>,
    pub live_preview_text: RwLock<Option<String>>,
    pub overlay_hint: RwLock<Option<String>>,
    pub off_focus_text: RwLock<Option<String>>,
    pub active_engine_label: RwLock<Option<String>>,
    pub active_style_mode: RwLock<StyleMode>,
    pub paste_ledger: Arc<dv_os::PasteCommitLedger>,
    pub tray_sound_sync: RwLock<Option<Arc<dyn Fn(bool) + Send + Sync>>>,
    pub dashscope_circuit: Arc<RwLock<crate::asr_router::DashScopeCircuitState>>,
    pub local_asr_ready: bool,
    pub cpu_only: Arc<RwLock<bool>>,
    pub dictation: Arc<DictationController>,
}

impl AppState {
    pub fn set_sound_feedback_sync(&self, enabled: bool) -> bool {
        self.audio_cues.set_enabled(enabled);
        {
            let _w = self
                .config_write_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut cfg = self.config.read().unwrap_or_else(|e| e.into_inner()).clone();
            cfg.ui.sound_feedback = enabled;
            if let Ok(saved) = cfg.save(&self.paths) {
                *self.config.write().unwrap_or_else(|e| e.into_inner()) = saved;
            }
        }
        if let Some(cb) = self
            .tray_sound_sync
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            cb(enabled);
        }
        enabled
    }

    pub fn toggle_sound_feedback_sync(&self) -> bool {
        let enabled = !self.audio_cues.is_enabled();
        self.set_sound_feedback_sync(enabled)
    }

    pub fn current_runtime_status(&self) -> RuntimeStatus {
        let cfg = self.config.read().unwrap_or_else(|e| e.into_inner()).clone();
        let (sup_running, sup_cpu_only, _) = self.supervisor.status_fast();
        let front = self.platform.frontmost_app_fast();
        let style_mode = front
            .as_ref()
            .and_then(|ctx| {
                cfg.styles
                    .app_overrides
                    .get(&ctx.app_id)
                    .copied()
                    .or_else(|| {
                        if ctx.app_id.is_empty() {
                            None
                        } else {
                            Some(style_for_app_id(&ctx.app_id))
                        }
                    })
            })
            .unwrap_or(cfg.styles.default_mode);

        let asr_mode = match cfg.asr.mode {
            AsrMode::Auto => "auto",
            AsrMode::Online => "online",
            AsrMode::Sensevoice => "sensevoice",
            AsrMode::Mock => "mock",
            AsrMode::Qwen3Local => "qwen3_local",
            AsrMode::DashscopeQwen31 => "dashscope_qwen31",
        }
        .to_string();

        RuntimeStatus {
            asr_mode,
            style_mode,
            recording_state: self.recording_state.read().unwrap_or_else(|e| e.into_inner()).clone(),
            sound_feedback: self.audio_cues.is_enabled(),
            secure_input_active: self.platform.is_secure_input_active(),
            worker_running: sup_running,
            cpu_only: *self.cpu_only.read().unwrap_or_else(|e| e.into_inner()) || sup_cpu_only,
            frontmost_app_name: front.as_ref().map(|c| c.app_name.clone()),
            frontmost_app_id: front.map(|c| c.app_id),
        }
    }

    /// Pure in-memory overlay state projection — NEVER calls `frontmost_app()` or AX IPC
    /// so ignition and the 60ms audio callback stay completely non-blocking (P0-1 fix).
    pub fn current_overlay_payload(&self) -> OverlayStatePayload {
        let asr_mode = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .asr
            .mode;
        let circuit_open = crate::asr_router::is_dashscope_circuit_open(&self.dashscope_circuit);
        let fallback_label = match asr_mode {
            AsrMode::DashscopeQwen31 | AsrMode::Online if !circuit_open => "云端",
            _ if self.local_asr_ready || asr_mode == AsrMode::Mock => "本地",
            _ => "离线",
        };
        let engine_label = self
            .active_engine_label
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(|| fallback_label.to_string());
        let (_, sup_cpu_only, _) = self.supervisor.status_fast();
        let cpu_only = *self.cpu_only.read().unwrap_or_else(|e| e.into_inner()) || sup_cpu_only;
        OverlayStatePayload {
            recording_state: self
                .recording_state
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            engine_label: engine_label.to_string(),
            style_mode: *self
                .active_style_mode
                .read()
                .unwrap_or_else(|e| e.into_inner()),
            recording_mode: self
                .recording_mode
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            level_norm: *self.level_norm.read().unwrap_or_else(|e| e.into_inner()),
            auto_stop_countdown_secs: *self
                .auto_stop_countdown_secs
                .read()
                .unwrap_or_else(|e| e.into_inner()),
            rms_dbfs: None,
            degraded_cpu: Some(cpu_only),
            live_text: self
                .live_preview_text
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            hint: self
                .overlay_hint
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            off_focus_text: self
                .off_focus_text
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RePasteResponse {
    pub ok: bool,
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoundFeedbackResponse {
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeStatus {
    pub asr_mode: String,
    pub style_mode: StyleMode,
    pub recording_state: String,
    pub sound_feedback: bool,
    pub secure_input_active: bool,
    pub worker_running: bool,
    pub cpu_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontmost_app_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontmost_app_id: Option<String>,
}

pub fn perform_re_paste_latest(state: &AppState) -> Result<RePasteResponse, String> {
    let snap = state
        .storage
        .read_handoff_latest()
        .map_err(|e| e.to_string())?;
    let Some(handoff) = snap else {
        return Ok(RePasteResponse {
            ok: false,
            action: "empty".to_string(),
        });
    };
    let text = handoff.utterance.clean_text.trim();
    if text.is_empty() {
        return Ok(RePasteResponse {
            ok: false,
            action: "empty".to_string(),
        });
    }

    let _serial = state.paste_ledger.lock_serial();
    if let Some(curr) = state.platform.frontmost_app_fast() {
        if dv_core::events::is_blacklisted_app(&curr.app_id, &curr.app_name) {
            state.audio_cues.play(AudioCueKind::Fallback);
            return Ok(RePasteResponse {
                ok: false,
                action: "skipped_secure_input".to_string(),
            });
        }
    }

    match state
        .platform
        .paste_with_receipt(text, Duration::from_millis(2000))?
    {
        PasteResult::ReceiptConfirmed { .. } | PasteResult::PostedUnverified { .. } => {
            state.audio_cues.play(AudioCueKind::Complete);
            Ok(RePasteResponse {
                ok: true,
                action: "pasted".to_string(),
            })
        }
        PasteResult::CopiedFallback => {
            state.audio_cues.play(AudioCueKind::Fallback);
            Ok(RePasteResponse {
                ok: false,
                action: "copied_fallback".to_string(),
            })
        }
        PasteResult::TimedOutRestored => Ok(RePasteResponse {
            ok: false,
            action: "timed_out_restored".to_string(),
        }),
        PasteResult::SkippedSecureInput => {
            state.audio_cues.play(AudioCueKind::Fallback);
            Ok(RePasteResponse {
                ok: false,
                action: "skipped_secure_input".to_string(),
            })
        }
        PasteResult::NotImplemented => Ok(RePasteResponse {
            ok: false,
            action: "not_implemented".to_string(),
        }),
    }
}

pub fn toggle_asr_engine_mode(state: &AppState) -> Result<AsrMode, String> {
    let next = {
        let _w = state
            .config_write_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
        let next = match cfg.asr.mode {
            AsrMode::DashscopeQwen31 => AsrMode::Qwen3Local,
            _ => AsrMode::DashscopeQwen31,
        };
        cfg.asr.mode = next;
        let saved = cfg.save(&state.paths).map_err(|e| e.to_string())?;
        *state.config.write().unwrap_or_else(|e| e.into_inner()) = saved;
        next
    };
    {
        let mut g = state
            .dashscope_circuit
            .write()
            .unwrap_or_else(|e| e.into_inner());
        g.config_epoch = g.config_epoch.wrapping_add(1);
        g.last_failure_seq = 0;
        g.last_error = None;
        g.open_until = None;
    }
    Ok(next)
}

#[tauri::command]
pub fn get_gateway_info(state: State<'_, Arc<AppState>>) -> GatewayInfo {
    let info = state.gateway_info.read().unwrap_or_else(|e| e.into_inner());
    GatewayInfo {
        base_url: info.base_url.clone(),
        ws_url: info.ws_url.clone(),
        token: info.token.clone(),
    }
}

#[tauri::command]
pub async fn re_paste_latest(state: State<'_, Arc<AppState>>) -> Result<RePasteResponse, String> {
    let st = Arc::clone(&state);
    tokio::task::spawn_blocking(move || perform_re_paste_latest(&st))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn toggle_sound_feedback(state: State<'_, Arc<AppState>>) -> Result<SoundFeedbackResponse, String> {
    let enabled = state.toggle_sound_feedback_sync();
    Ok(SoundFeedbackResponse { enabled })
}

#[tauri::command]
pub async fn get_runtime_status(state: State<'_, Arc<AppState>>) -> Result<RuntimeStatus, String> {
    let st = Arc::clone(&state);
    tokio::task::spawn_blocking(move || st.current_runtime_status())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn start_dictation(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    gw_state: State<'_, Arc<GatewayState>>,
) -> Result<(), String> {
    state
        .dictation
        .start(&state, Some(Arc::clone(&gw_state)), Some(&app), true)
}

#[tauri::command]
pub async fn stop_dictation(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    gw_state: State<'_, Arc<GatewayState>>,
) -> Result<DictationOutcome, String> {
    Ok(stop_and_settle(&state, &gw_state, Some(&app)).await)
}

#[tauri::command]
pub fn cancel_dictation(app: tauri::AppHandle, state: State<'_, Arc<AppState>>) -> bool {
    state.dictation.cancel(&state, Some(&app))
}

#[tauri::command]
pub fn open_data_folder(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let target = if state.paths.hot_audio_dir().is_dir() {
        state.paths.hot_audio_dir()
    } else {
        state.paths.home_dir.clone()
    };
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&target)
            .spawn()
            .map_err(|e| format!("无法打开文件夹：{e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&target)
            .spawn()
            .map_err(|e| format!("无法打开文件夹：{e}"))?;
        return Ok(());
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = target;
        Err("当前平台暂不支持打开目录".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine_supervisor::SupervisorConfig;
    use dv_core::storage::StorageEngine;
    use dv_core::utterance::{
        AudioTier, DoraVoiceUtterance, UtteranceAudioMeta, UtteranceCounts, UtteranceCues,
        UtteranceDevice, UtteranceDeviceKind, UtteranceOutputAction, UtteranceScene,
        UtteranceSceneState, DORAVOICE_UTTERANCE_SCHEMA,
    };
    use dv_os::{ActiveAppContext, CaretBounds};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;

    struct TestDesktopPlatform {
        secure_input: AtomicBool,
        frontmost_calls: AtomicUsize,
        pasted_texts: Mutex<Vec<String>>,
        front_app_id: String,
        front_app_name: String,
    }

    impl TestDesktopPlatform {
        fn new(front_app_id: &str, front_app_name: &str) -> Self {
            Self {
                secure_input: AtomicBool::new(false),
                frontmost_calls: AtomicUsize::new(0),
                pasted_texts: Mutex::new(Vec::new()),
                front_app_id: front_app_id.to_string(),
                front_app_name: front_app_name.to_string(),
            }
        }
    }

    impl InputAndPasteTx for TestDesktopPlatform {
        fn is_secure_input_active(&self) -> bool {
            self.secure_input.load(Ordering::Acquire)
        }

        fn paste_with_receipt(
            &self,
            text: &str,
            _timeout: Duration,
        ) -> Result<PasteResult, String> {
            if self.is_secure_input_active() {
                return Ok(PasteResult::SkippedSecureInput);
            }
            self.pasted_texts.lock().unwrap().push(text.to_string());
            Ok(PasteResult::ReceiptConfirmed { receipt_ms: 1.5 })
        }
    }

    impl AppAndVault for TestDesktopPlatform {
        fn frontmost_app(&self) -> Option<ActiveAppContext> {
            self.frontmost_calls.fetch_add(1, Ordering::Relaxed);
            Some(ActiveAppContext {
                app_id: self.front_app_id.clone(),
                app_name: self.front_app_name.clone(),
                window_title: "Chat".to_string(),
                ax_readable: true,
                ax_error: 0,
                probe_ms: 0.2,
            })
        }

        fn frontmost_app_fast(&self) -> Option<dv_os::FrontmostAppIdentity> {
            Some(dv_os::FrontmostAppIdentity {
                app_id: self.front_app_id.clone(),
                app_name: self.front_app_name.clone(),
                pid: 1234,
            })
        }

        fn caret_bounds(&self) -> Option<CaretBounds> {
            None
        }

        fn write_secret(&self, _key: &str, _value: &str) -> Result<(), String> {
            Ok(())
        }

        fn read_secret(&self, _key: &str) -> Result<Option<String>, String> {
            Ok(None)
        }
    }

    fn make_test_state(
        tmp: &tempfile::TempDir,
        platform: Arc<TestDesktopPlatform>,
    ) -> Arc<AppState> {
        let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
        paths.ensure_layout().unwrap();
        let storage = Arc::new(SqliteStorageEngine::open(paths.clone()).unwrap());
        let cfg = DoraVoiceConfig::default();
        let audio_cues = Arc::new(AudioCuePlayer::new(cfg.ui.sound_feedback));
        let supervisor = Arc::new(EngineSupervisor::new(SupervisorConfig {
            worker_exe: PathBuf::from("doravoice"),
            ..Default::default()
        }));

        Arc::new(AppState {
            paths,
            storage,
            config: Arc::new(RwLock::new(cfg)),
            config_write_lock: Arc::new(Mutex::new(())),
            memory: Arc::new(RwLock::new(MemoryStore::default())),
            supervisor,
            platform,
            audio_cues,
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
            active_style_mode: RwLock::new(StyleMode::AgentCode),
            paste_ledger: Arc::new(dv_os::PasteCommitLedger::new()),
            tray_sound_sync: RwLock::new(None),
            dashscope_circuit: Arc::new(RwLock::new(crate::asr_router::DashScopeCircuitState::default())),
            local_asr_ready: false,
            cpu_only: Arc::new(RwLock::new(false)),
            dictation: Arc::new(DictationController::new()),
        })
    }

    #[test]
    fn current_overlay_payload_never_calls_frontmost_app() {
        let tmp = tempfile::tempdir().unwrap();
        let plat = Arc::new(TestDesktopPlatform::new("com.tencent.xinWeChat", "微信"));
        let state = make_test_state(&tmp, Arc::clone(&plat));
        assert_eq!(plat.frontmost_calls.load(Ordering::Relaxed), 0);
        for _ in 0..10 {
            let _ = state.current_overlay_payload();
        }
        assert_eq!(
            plat.frontmost_calls.load(Ordering::Relaxed),
            0,
            "current_overlay_payload must remain pure in-memory"
        );
    }

    #[test]
    fn ipc_repaste_toggle_engine_and_app_state_helpers() {
        let tmp = tempfile::tempdir().unwrap();
        let plat = Arc::new(TestDesktopPlatform::new("com.tencent.xinWeChat", "微信"));
        let state = make_test_state(&tmp, Arc::clone(&plat));

        // 1. Empty handoff -> action == "empty"
        let empty_res = perform_re_paste_latest(&state).unwrap();
        assert!(!empty_res.ok);
        assert_eq!(empty_res.action, "empty");

        // 2. Insert utterance -> handoff/latest.json populated -> re-paste succeeds
        let utt = DoraVoiceUtterance {
            schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
            id: "utt_ipc123456789".to_string(),
            t_start: "2026-12-29T07:00:00.000Z".to_string(),
            t_end: "2026-12-29T07:00:01.000Z".to_string(),
            ingested_at: "2026-12-29T07:00:01.000Z".to_string(),
            duration_ms: 1000,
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
            verbatim_raw: "测试重贴功能".to_string(),
            clean_text: "测试重贴功能".to_string(),
            removed_fillers: vec![],
            cues: UtteranceCues::default(),
            segments: vec![],
            counts: UtteranceCounts {
                verbatim_chars: 6,
                clean_chars: 6,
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
            style_mode: Some(StyleMode::ChatCasual),
            memory_replacements: vec![],
        };
        state.storage.insert_utterance(utt, None, None).unwrap();

        let paste_res = perform_re_paste_latest(&state).unwrap();
        assert!(paste_res.ok);
        assert_eq!(paste_res.action, "pasted");
        assert_eq!(
            plat.pasted_texts.lock().unwrap().as_slice(),
            &["测试重贴功能"]
        );

        // 3. Secure input active -> skipped_secure_input
        plat.secure_input.store(true, Ordering::Release);
        let skipped = perform_re_paste_latest(&state).unwrap();
        assert!(!skipped.ok);
        assert_eq!(skipped.action, "skipped_secure_input");
        assert!(state.current_runtime_status().secure_input_active);

        // 4. toggle_asr_engine_mode alternates & persists to config.json, updating overlay payload
        let first_mode = toggle_asr_engine_mode(&state).unwrap();
        assert_eq!(first_mode, AsrMode::DashscopeQwen31);
        assert_eq!(state.current_overlay_payload().engine_label, "云端");
        assert_eq!(
            DoraVoiceConfig::load(&state.paths).unwrap().asr.mode,
            AsrMode::DashscopeQwen31
        );

        let second_mode = toggle_asr_engine_mode(&state).unwrap();
        assert_eq!(second_mode, AsrMode::Qwen3Local);
        assert_eq!(state.current_overlay_payload().engine_label, "离线");

        // 5. toggle_sound_feedback_sync & current_runtime_status
        let sound_off = state.toggle_sound_feedback_sync();
        assert!(!sound_off);
        let status = state.current_runtime_status();
        assert!(!status.sound_feedback);
        assert_eq!(status.style_mode, StyleMode::ChatCasual);
        assert_eq!(status.asr_mode, "qwen3_local");
        assert_eq!(
            status.frontmost_app_id.as_deref(),
            Some("com.tencent.xinWeChat").filter(|_| state.platform.frontmost_app_fast().is_some())
        );
    }
}
