// End-to-End Desktop Dictation Pipeline (WeChat Voice Input Parity):
// Right Option (hold >=350ms push-to-talk / short tap <350ms toggle lock) or Tray/IPC
// -> Sync zero-AX blacklist gate + lock-free slot reservation (zero main-thread deadlock)
// -> Instant NSPanel ignition before CoreAudio open + session-owned Esc/overlay lifecycle
// -> Unified 60ms RMS waveform telemetry + SSOT quiet/whisper VAD & silence auto-stop
// -> Dual-Track ASR Router (Bailian Cloud WS with epoch-guarded circuit + local Qwen3-ASR)
// -> Target-PID re-check before Cmd+V + honest Secure Input / fallback UX + 48kHz Opus archive

use crate::asr_router::{
    clear_dashscope_failure, dashscope_circuit_snapshot, record_dashscope_failure,
    run_local_worker, snapshot_cloud_request_context, transcribe_routed,
};
use crate::audio_cues::AudioCueKind;
use crate::engines::{DashScopeClient, DashScopePartialEvent, DashScopeTranscript};
use crate::gateway::{generate_utterance_id, mutate_and_persist_memory, GatewayState};
use crate::ipc::AppState;
use crate::overlay::{
    emit_overlay_state, hide_overlay, position_overlay_for_caret, show_overlay,
};
use chrono::Utc;
use dv_core::audio_archive::{
    encode_canonical_48k_ogg_opus, f32_to_i16_pcm, resample_linear_mono, CaptureProfile,
    CANONICAL_ARCHIVE_BITRATE_BPS,
};
use dv_core::config::AsrMode;
use dv_core::events::{append_speech_event, is_blacklisted_app};
use dv_core::memory::{extract_correction_suggestion, PendingSuggestion};
use dv_core::storage::StorageEngine;
use dv_core::styles::{clean_with_style, is_terminal_app_id, style_for_app_id, StyleOptions};
use dv_core::utterance::{
    AudioTier, DoraVoiceUtterance, UtteranceAudioMeta, UtteranceCounts, UtteranceCues,
    UtteranceDerivation, UtteranceDevice, UtteranceDeviceKind, UtteranceOutputAction,
    UtteranceScene, UtteranceSceneState, UtteranceSegment, DORAVOICE_UTTERANCE_SCHEMA,
};
use dv_core::vad::{
    analyze_pcm_i16, preview_speech_floor_dbfs, quiet_whisper_vad_config,
    silence_auto_stop_floor_dbfs, trim_speech_with_padding, AdaptiveVadConfig, VAD_END_PADDING_MS,
    VAD_PRE_ROLL_MS,
};
use dv_os::PasteResult;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Shortcut};

pub const HOLD_TO_TALK_THRESHOLD: Duration = Duration::from_millis(350);
pub const ACCIDENTAL_TAP_MAX_MS: u64 = 250;
pub const HOLD_SAFETY_SILENCE_SECS: u64 = 30;
pub const OVERLAY_LEVEL_INTERVAL: Duration = Duration::from_millis(60);

pub fn cancel_shortcut() -> Shortcut {
    Shortcut::new(None, Code::Escape)
}

fn register_cancel_shortcut(app_handle: Option<&AppHandle>) {
    if let Some(h) = app_handle {
        let sc = cancel_shortcut();
        if !h.global_shortcut().is_registered(sc) {
            if let Err(err) = h.global_shortcut().register(sc) {
                tracing::debug!("dynamic Esc cancel shortcut register skipped: {err}");
            }
        }
    }
}

fn unregister_cancel_shortcut(app_handle: Option<&AppHandle>) {
    if let Some(h) = app_handle {
        let sc = cancel_shortcut();
        if h.global_shortcut().is_registered(sc) {
            if let Err(err) = h.global_shortcut().unregister(sc) {
                tracing::debug!("dynamic Esc cancel shortcut unregister skipped: {err}");
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictationOutcome {
    pub ok: bool,
    pub empty_vad: bool,
    pub pasted: bool,
    pub degraded_to_local: bool,
    pub asr_model: String,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utterance_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clean_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

struct LiveStreamHandle {
    audio_tx: tokio::sync::mpsc::Sender<(Vec<f32>, u32)>,
    task: tauri::async_runtime::JoinHandle<Result<DashScopeTranscript, String>>,
    partial_task: tauri::async_runtime::JoinHandle<()>,
    epoch: u64,
    req_seq: u64,
}

struct ActiveCapture {
    session_id: u64,
    started_at_iso: String,
    started_instant: Instant,
    target_pid: Option<i32>,
    target_fingerprint_slot: Arc<Mutex<Option<String>>>,
    scene_slot: Arc<Mutex<Option<UtteranceScene>>>,
    blacklisted: Arc<AtomicBool>,
    quiet_whisper_mode: bool,
    hands_free_locked: Arc<AtomicBool>,
    _auto_stop_triggered: Arc<AtomicBool>,
    cloud_live_failed: Arc<AtomicBool>,
    local_stream_stop: Arc<AtomicBool>,
    local_stream_task: Option<tauri::async_runtime::JoinHandle<()>>,
    live: Option<LiveStreamHandle>,
    #[cfg(target_os = "macos")]
    handle: Option<dv_os::macos::CaptureHandle>,
}

struct TakenCapture {
    session_id: u64,
    t_start: String,
    elapsed_ms: u64,
    target_pid: Option<i32>,
    target_fingerprint: Option<String>,
    scene: UtteranceScene,
    blacklisted: bool,
    quiet_whisper_mode: bool,
    cloud_live_failed: bool,
    stream_error: bool,
    truncated_by_limit: bool,
    ring_overflows: u64,
    device_name: String,
    device_uid: Option<String>,
    raw_samples: Vec<f32>,
    sample_rate: u32,
    live: Option<LiveStreamHandle>,
}

fn default_scene() -> UtteranceScene {
    UtteranceScene {
        state: UtteranceSceneState::NoFocus,
        app_id: String::new(),
        app_name: String::new(),
        window_title: String::new(),
    }
}

fn compute_chunk_rms_dbfs(samples: &[f32]) -> (f32, f32) {
    if samples.is_empty() {
        return (-60.0, 0.0);
    }
    let mut sum_sq = 0.0f64;
    for &s in samples {
        let v = s as f64;
        sum_sq += v * v;
    }
    let rms = (sum_sq / samples.len() as f64).sqrt() as f32;
    let dbfs = 20.0 * rms.max(1e-6).log10();
    let norm = ((dbfs + 55.0) / 40.0).clamp(0.0, 1.0);
    (dbfs, norm)
}

fn reset_overlay_idle_fields(app_state: &AppState) {
    *app_state
        .recording_mode
        .write()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *app_state
        .level_norm
        .write()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *app_state
        .auto_stop_countdown_secs
        .write()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *app_state
        .live_preview_text
        .write()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *app_state
        .overlay_hint
        .write()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *app_state
        .off_focus_text
        .write()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *app_state
        .active_engine_label
        .write()
        .unwrap_or_else(|e| e.into_inner()) = None;
    *app_state
        .recording_state
        .write()
        .unwrap_or_else(|e| e.into_inner()) = "idle".to_string();
}

pub struct DictationController {
    active: Mutex<Option<ActiveCapture>>,
    overlay_ui_lock: Mutex<()>,
    pending_archives: Mutex<Vec<tauri::async_runtime::JoinHandle<()>>>,
    in_flight_settlements: Mutex<Vec<tauri::async_runtime::JoinHandle<()>>>,
    session_seq: AtomicU64,
    active_session_id: AtomicU64,
    hotkey_session_id: AtomicU64,
    settling_session_id: AtomicU64,
    settling_cancelled: AtomicBool,
    overlay_owner_session_id: AtomicU64,
    shutting_down: AtomicBool,
}

impl Default for DictationController {
    fn default() -> Self {
        Self {
            active: Mutex::new(None),
            overlay_ui_lock: Mutex::new(()),
            pending_archives: Mutex::new(Vec::new()),
            in_flight_settlements: Mutex::new(Vec::new()),
            session_seq: AtomicU64::new(1),
            active_session_id: AtomicU64::new(0),
            hotkey_session_id: AtomicU64::new(0),
            settling_session_id: AtomicU64::new(0),
            settling_cancelled: AtomicBool::new(false),
            overlay_owner_session_id: AtomicU64::new(0),
            shutting_down: AtomicBool::new(false),
        }
    }
}

impl DictationController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lock-free recording check so tray/UI/hotkeys never deadlock against start().
    pub fn is_recording(&self) -> bool {
        self.active_session_id.load(Ordering::Acquire) != 0
    }

    pub fn active_session_id(&self) -> u64 {
        self.active_session_id.load(Ordering::Acquire)
    }

    pub fn is_settling(&self) -> bool {
        self.settling_session_id.load(Ordering::Acquire) != 0
    }

    pub fn is_overlay_owner(&self, session_id: u64) -> bool {
        session_id != 0 && self.overlay_owner_session_id.load(Ordering::Acquire) == session_id
    }

    pub fn start_from_hotkey(
        &self,
        app_state: &Arc<AppState>,
        gw_state: Option<Arc<GatewayState>>,
        app_handle: Option<&AppHandle>,
    ) -> Result<(), String> {
        let res = self.start(app_state, gw_state, app_handle, false);
        if res.is_ok() {
            let sid = self.active_session_id.load(Ordering::Acquire);
            if sid != 0 {
                self.hotkey_session_id.store(sid, Ordering::Release);
            }
        }
        res
    }

    pub fn cancel_hotkey_session(
        &self,
        app_state: &AppState,
        app_handle: Option<&AppHandle>,
    ) -> bool {
        let sid = self.hotkey_session_id.swap(0, Ordering::AcqRel);
        if sid == 0 {
            return false;
        }
        self.cancel_session(app_state, app_handle, Some(sid))
    }

    fn apply_overlay_idle_if_owner(
        &self,
        app_state: &AppState,
        app_handle: Option<&AppHandle>,
        session_id: u64,
    ) {
        let should_hide = {
            let _ui = self
                .overlay_ui_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !self.is_overlay_owner(session_id) {
                false
            } else {
                self.overlay_owner_session_id.store(0, Ordering::Release);
                unregister_cancel_shortcut(app_handle);
                reset_overlay_idle_fields(app_state);
                true
            }
        };
        if should_hide {
            if let Some(h) = app_handle {
                hide_overlay(h, &app_state.current_overlay_payload());
            }
        }
    }

    fn push_archive_task(&self, handle: tauri::async_runtime::JoinHandle<()>) {
        let mut list = self
            .pending_archives
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        list.retain(|h| !h.inner().is_finished());
        list.push(handle);
    }

    pub fn register_settlement_task(&self, handle: tauri::async_runtime::JoinHandle<()>) {
        self.push_settlement_task(handle);
    }

    fn push_settlement_task(&self, handle: tauri::async_runtime::JoinHandle<()>) {
        let mut list = self
            .in_flight_settlements
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        list.retain(|h| !h.inner().is_finished());
        list.push(handle);
    }

    pub async fn drain_pending_archives(&self) {
        let tasks: Vec<_> = {
            let mut list = self
                .pending_archives
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *list)
        };
        for h in tasks {
            let _ = h.await;
        }
    }

    pub async fn begin_shutdown_and_drain(
        &self,
        app_state: &Arc<AppState>,
        gw_state: &Arc<GatewayState>,
        app_handle: Option<&AppHandle>,
    ) {
        self.shutting_down.store(true, Ordering::Release);
        let sid = self.active_session_id.load(Ordering::Acquire);
        if sid != 0 {
            let _ = stop_and_settle_session(app_state, gw_state, app_handle, Some(sid)).await;
        }
        let settlements: Vec<_> = {
            let mut list = self
                .in_flight_settlements
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *list)
        };
        for h in settlements {
            let _ = h.await;
        }
        self.drain_pending_archives().await;
    }

    pub fn start(
        &self,
        app_state: &Arc<AppState>,
        gw_state: Option<Arc<GatewayState>>,
        app_handle: Option<&AppHandle>,
        hands_free_locked: bool,
    ) -> Result<(), String> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err("shutting_down".to_string());
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (app_state, gw_state, app_handle, hands_free_locked);
            return Err("platform_capture_unavailable".to_string());
        }
        #[cfg(target_os = "macos")]
        {
            self.start_macos(app_state, gw_state, app_handle, hands_free_locked)
        }
    }

    #[cfg(target_os = "macos")]
    fn start_macos(
        &self,
        app_state: &Arc<AppState>,
        gw_state: Option<Arc<GatewayState>>,
        app_handle: Option<&AppHandle>,
        hands_free_locked: bool,
    ) -> Result<(), String> {
        // Fast in-memory check only (< 1ms) — never block mic ignition on AX probes.
        if app_state.platform.is_secure_input_active() {
            app_state.audio_cues.play(AudioCueKind::Fallback);
            return Err("secure_input_active".to_string());
        }

        // P0-1 sync zero-AX privacy gate BEFORE creating cloud stream, opening mic, or showing orb.
        let front_fast = app_state.platform.frontmost_app_fast();
        if let Some(ref f) = front_fast {
            if is_blacklisted_app(&f.app_id, &f.app_name) {
                app_state.audio_cues.play(AudioCueKind::Fallback);
                return Err("blacklisted_app".to_string());
            }
        }
        // Fail closed for cloud streaming when foreground app identity is unknown.
        let allow_cloud = front_fast
            .as_ref()
            .map(|f| !f.app_id.is_empty() || !f.app_name.is_empty())
            .unwrap_or(false);

        let target_pid = front_fast.as_ref().map(|f| f.pid);
        let initial_scene = match front_fast {
            Some(f) => UtteranceScene {
                state: UtteranceSceneState::ActiveWindow,
                app_id: f.app_id,
                app_name: f.app_name,
                window_title: String::new(),
            },
            None => default_scene(),
        };

        let (silence_limit_secs, quiet_whisper_mode, next_style, has_saved_overlay_pos) = {
            let cfg = app_state.config.read().unwrap_or_else(|e| e.into_inner());
            let style = cfg
                .styles
                .app_overrides
                .get(&initial_scene.app_id)
                .copied()
                .unwrap_or_else(|| {
                    if !initial_scene.app_id.is_empty() {
                        style_for_app_id(&initial_scene.app_id)
                    } else {
                        cfg.styles.default_mode
                    }
                });
            (
                cfg.ui.auto_stop_silence_secs,
                cfg.audio.quiet_whisper_mode,
                style,
                cfg.ui.overlay_pos.is_some(),
            )
        };

        let started_at_iso = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let started_instant = Instant::now();
        let scene_slot = Arc::new(Mutex::new(Some(initial_scene.clone())));
        let target_fingerprint_slot = Arc::new(Mutex::new(None));
        let blacklisted = Arc::new(AtomicBool::new(false));
        let locked_flag = Arc::new(AtomicBool::new(hands_free_locked));
        let auto_stop_flag = Arc::new(AtomicBool::new(false));
        let cloud_live_ok = Arc::new(AtomicBool::new(false));
        let cloud_live_failed = Arc::new(AtomicBool::new(false));
        let local_stream_stop = Arc::new(AtomicBool::new(false));

        // Phase 1: reserve the active slot under the mutex, then IMMEDIATELY release it
        // BEFORE calling any main-thread AppKit / global-shortcut / CoreAudio APIs (P0-5 fix).
        let session_id = {
            let mut slot = self.active.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_some() || self.shutting_down.load(Ordering::Acquire) {
                return if self.shutting_down.load(Ordering::Acquire) {
                    Err("shutting_down".to_string())
                } else {
                    Ok(())
                };
            }
            let sid = self.session_seq.fetch_add(1, Ordering::AcqRel);
            *slot = Some(ActiveCapture {
                session_id: sid,
                started_at_iso: started_at_iso.clone(),
                started_instant,
                target_pid,
                target_fingerprint_slot: Arc::clone(&target_fingerprint_slot),
                scene_slot: Arc::clone(&scene_slot),
                blacklisted: Arc::clone(&blacklisted),
                quiet_whisper_mode,
                hands_free_locked: Arc::clone(&locked_flag),
                _auto_stop_triggered: Arc::clone(&auto_stop_flag),
                cloud_live_failed: Arc::clone(&cloud_live_failed),
                local_stream_stop: Arc::clone(&local_stream_stop),
                local_stream_task: None,
                live: None,
                handle: None,
            });
            self.active_session_id.store(sid, Ordering::Release);
            let _ui = self
                .overlay_ui_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.overlay_owner_session_id.store(sid, Ordering::Release);
            sid
        };

        // Re-check ownership under overlay_ui_lock before touching UI/Esc.
        let initial_payload = {
            let _ui = self
                .overlay_ui_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !self.is_overlay_owner(session_id) {
                return Ok(());
            }
            *app_state
                .active_style_mode
                .write()
                .unwrap_or_else(|e| e.into_inner()) = next_style;
            *app_state
                .active_engine_label
                .write()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *app_state
                .live_preview_text
                .write()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *app_state
                .auto_stop_countdown_secs
                .write()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *app_state
                .level_norm
                .write()
                .unwrap_or_else(|e| e.into_inner()) = Some(0.08);
            *app_state
                .recording_mode
                .write()
                .unwrap_or_else(|e| e.into_inner()) = Some(if hands_free_locked {
                "locked".to_string()
            } else {
                "hold".to_string()
            });
            *app_state
                .overlay_hint
                .write()
                .unwrap_or_else(|e| e.into_inner()) = Some(if hands_free_locked {
                "已锁定 · 再按结束".to_string()
            } else {
                "正在聆听".to_string()
            });
            *app_state
                .off_focus_text
                .write()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *app_state
                .recording_state
                .write()
                .unwrap_or_else(|e| e.into_inner()) = "recording".to_string();
            register_cancel_shortcut(app_handle);
            app_state.current_overlay_payload()
        };

        app_state.audio_cues.play(AudioCueKind::Start);
        if let Some(h) = app_handle {
            if self.is_overlay_owner(session_id) {
                show_overlay(h, None, &initial_payload);
            }
        }

        // Optional live streaming session when Bailian cloud mode + API key are active,
        // foreground identity is known, and the circuit breaker is not tripped.
        let rolling_16k: Arc<Mutex<Vec<f32>>> =
            Arc::new(Mutex::new(Vec::with_capacity(16_000 * 12)));
        let total_pushed: Arc<AtomicUsize> = Arc::new(AtomicUsize::new(0));

        let mut live_handle: Option<LiveStreamHandle> = None;
        let mut audio_chunk_tx: Option<tokio::sync::mpsc::Sender<(Vec<f32>, u32)>> = None;
        if allow_cloud && self.active_session_id.load(Ordering::Acquire) == session_id {
            if let Some(gw) = gw_state.clone() {
                let ctx = snapshot_cloud_request_context(&gw);
                if matches!(ctx.cfg.asr.mode, AsrMode::DashscopeQwen31 | AsrMode::Online)
                    && !ctx.circuit_open
                {
                    if let Some(api_key) = ctx.api_key {
                        match DashScopeClient::new_for_system_key(
                            ctx.cfg.asr.dashscope_ws_url.as_deref(),
                            ctx.cfg.asr.dashscope_model.as_deref(),
                            api_key,
                            gw.allow_loopback_ws,
                        ) {
                            Ok(client) => {
                                let (atx, mut arx) =
                                    tokio::sync::mpsc::channel::<(Vec<f32>, u32)>(128);
                                let (ptx, mut prx) =
                                    tokio::sync::mpsc::unbounded_channel::<DashScopePartialEvent>();

                                let state_for_partial = Arc::clone(app_state);
                                let handle_for_partial = app_handle.cloned();
                                let partial_task = tauri::async_runtime::spawn(async move {
                                    let mut committed = String::new();
                                    while let Some(ev) = prx.recv().await {
                                        if !state_for_partial
                                            .dictation
                                            .is_overlay_owner(session_id)
                                        {
                                            break;
                                        }
                                        let preview = if ev.is_endpoint {
                                            committed.push_str(&ev.text);
                                            committed.clone()
                                        } else {
                                            format!("{committed}{}", ev.text)
                                        };
                                        *state_for_partial
                                            .live_preview_text
                                            .write()
                                            .unwrap_or_else(|e| e.into_inner()) = Some(preview);
                                        if let Some(h) = &handle_for_partial {
                                            emit_overlay_state(
                                                h,
                                                &state_for_partial.current_overlay_payload(),
                                            );
                                        }
                                    }
                                });

                                let gw_for_cloud = Arc::clone(&gw);
                                let state_for_cloud = Arc::clone(app_state);
                                let handle_for_cloud = app_handle.cloned();
                                let cloud_ok_flag = Arc::clone(&cloud_live_ok);
                                let cloud_fail_flag = Arc::clone(&cloud_live_failed);
                                let black_for_cloud = Arc::clone(&blacklisted);
                                let ws_epoch = ctx.epoch;
                                let req_seq = ctx.req_seq;
                                cloud_ok_flag.store(true, Ordering::Release);
                                *app_state
                                    .active_engine_label
                                    .write()
                                    .unwrap_or_else(|e| e.into_inner()) = Some("云端".to_string());
                                let task = tauri::async_runtime::spawn(async move {
                                    let mut sess = match client.start_stream(ptx).await {
                                        Ok(s) => s,
                                        Err(err) => {
                                            let safe = client.sanitize_error(&err);
                                            tracing::warn!(
                                                "live desktop DashScope start failed: {safe}"
                                            );
                                            cloud_ok_flag.store(false, Ordering::Release);
                                            cloud_fail_flag.store(true, Ordering::Release);
                                            let fallback_payload = {
                                                let _ui = state_for_cloud
                                                    .dictation
                                                    .overlay_ui_lock
                                                    .lock()
                                                    .unwrap_or_else(|e| e.into_inner());
                                                if state_for_cloud
                                                    .dictation
                                                    .is_overlay_owner(session_id)
                                                {
                                                    *state_for_cloud
                                                        .active_engine_label
                                                        .write()
                                                        .unwrap_or_else(|e| e.into_inner()) = Some(
                                                        if gw_for_cloud.local_asr_ready {
                                                            "本地"
                                                        } else {
                                                            "离线"
                                                        }
                                                        .to_string(),
                                                    );
                                                    Some(state_for_cloud.current_overlay_payload())
                                                } else {
                                                    None
                                                }
                                            };
                                            if let (Some(h), Some(p)) =
                                                (&handle_for_cloud, fallback_payload)
                                            {
                                                emit_overlay_state(h, &p);
                                            }
                                            record_dashscope_failure(
                                                &gw_for_cloud,
                                                ws_epoch,
                                                req_seq,
                                                safe.clone(),
                                            );
                                            return Err(safe);
                                        }
                                    };

                                    while let Some((chunk, sr)) = arx.recv().await {
                                        if black_for_cloud.load(Ordering::Acquire) {
                                            sess.cancel().await;
                                            return Err("blacklisted_app".to_string());
                                        }
                                        let pcm_16k =
                                            resample_linear_mono(&chunk, sr.max(8_000), 16_000);
                                        let pcm_i16 = f32_to_i16_pcm(&pcm_16k);
                                        let mut bytes = Vec::with_capacity(pcm_i16.len() * 2);
                                        for s in pcm_i16 {
                                            bytes.extend_from_slice(&s.to_le_bytes());
                                        }
                                        if let Err(err) = sess.send_pcm16_bytes(&bytes).await {
                                            let safe = client.sanitize_error(&err);
                                            tracing::warn!(
                                                "live desktop DashScope send failed: {safe}"
                                            );
                                            cloud_ok_flag.store(false, Ordering::Release);
                                            cloud_fail_flag.store(true, Ordering::Release);
                                            record_dashscope_failure(
                                                &gw_for_cloud,
                                                ws_epoch,
                                                req_seq,
                                                safe.clone(),
                                            );
                                            sess.cancel().await;
                                            return Err(safe);
                                        }
                                    }

                                    if black_for_cloud.load(Ordering::Acquire) {
                                        sess.cancel().await;
                                        return Err("blacklisted_app".to_string());
                                    }

                                    match sess.finish().await {
                                        Ok(tr) => {
                                            clear_dashscope_failure(
                                                &gw_for_cloud,
                                                ws_epoch,
                                                req_seq,
                                            );
                                            Ok(tr)
                                        }
                                        Err(err) => {
                                            let safe = client.sanitize_error(&err);
                                            tracing::warn!(
                                                "live desktop DashScope finish failed: {safe}"
                                            );
                                            cloud_ok_flag.store(false, Ordering::Release);
                                            cloud_fail_flag.store(true, Ordering::Release);
                                            record_dashscope_failure(
                                                &gw_for_cloud,
                                                ws_epoch,
                                                req_seq,
                                                safe.clone(),
                                            );
                                            Err(safe)
                                        }
                                    }
                                });

                                audio_chunk_tx = Some(atx.clone());
                                live_handle = Some(LiveStreamHandle {
                                    audio_tx: atx,
                                    task,
                                    partial_task,
                                    epoch: ws_epoch,
                                    req_seq,
                                });
                            }
                            Err(err) => {
                                tracing::warn!(
                                    "live desktop DashScope URL rejected for system key: {err}"
                                );
                                cloud_live_failed.store(true, Ordering::Release);
                            }
                        }
                    }
                }
            }
        }

        // Local rolling streaming preview for Qwen3-ASR (~100 ms warm latency on Apple Silicon).
        // Uses `transcribe_preview` (try_lock + final priority) and preserves committed prefix on roll.
        let preview_floor_dbfs = preview_speech_floor_dbfs(quiet_whisper_mode);
        let mut local_stream_task = gw_state
            .as_ref()
            .filter(|gw| gw.local_asr_ready)
            .map(|gw| {
                let gw_loc = Arc::clone(gw);
                let state_loc = Arc::clone(app_state);
                let handle_loc = app_handle.cloned();
                let rolling_loc = Arc::clone(&rolling_16k);
                let total_pushed_loc = Arc::clone(&total_pushed);
                let cloud_ok_loc = Arc::clone(&cloud_live_ok);
                let stop_loc = Arc::clone(&local_stream_stop);
                tauri::async_runtime::spawn(async move {
                    let mut last_pushed: usize = 0;
                    let mut last_buf_len: usize = 0;
                    let mut last_text = String::new();
                    let mut committed_prefix = String::new();
                    let mut last_window_text = String::new();
                    let mut rolled_count: usize = 0;
                    while !stop_loc.load(Ordering::Acquire) {
                        let sleep_ms = if last_buf_len < 16_000 * 6 { 450 } else { 650 };
                        tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
                        if stop_loc.load(Ordering::Acquire)
                            || !state_loc.dictation.is_overlay_owner(session_id)
                        {
                            break;
                        }
                        if cloud_ok_loc.load(Ordering::Acquire) {
                            continue;
                        }
                        let pushed = total_pushed_loc.load(Ordering::Acquire);
                        if pushed < 9_600 || pushed < last_pushed + 4_800 {
                            continue;
                        }
                        let snap = {
                            let buf = rolling_loc.lock().unwrap_or_else(|e| e.into_inner());
                            let len = buf.len();
                            last_buf_len = len;
                            if len < 9_600 {
                                None
                            } else {
                                let recent_start = len.saturating_sub(19_200);
                                let (dbfs, _) = compute_chunk_rms_dbfs(&buf[recent_start..]);
                                if dbfs < preview_floor_dbfs {
                                    None
                                } else {
                                    last_pushed = pushed;
                                    let is_rolling = pushed > 16_000 * 12;
                                    Some((buf.clone(), is_rolling))
                                }
                            }
                        };
                        let Some((pcm_snap, is_rolling)) = snap else {
                            continue;
                        };
                        let sup = Arc::clone(&gw_loc.supervisor);
                        let engine = gw_loc.default_worker_engine;
                        let model_dir = gw_loc
                            .local_model_dir
                            .as_ref()
                            .map(|p| p.to_string_lossy().into_owned());
                        let hotwords = gw_loc
                            .memory
                            .read()
                            .unwrap_or_else(|e| e.into_inner())
                            .top_hotwords(32);
                        let cpu_only = *gw_loc.cpu_only.read().unwrap_or_else(|e| e.into_inner());
                        let res = tokio::task::spawn_blocking(move || {
                            sup.transcribe_preview(
                                engine,
                                model_dir,
                                &pcm_snap,
                                16_000,
                                Some("zh".to_string()),
                                hotwords,
                                cpu_only,
                            )
                        })
                        .await;
                        if stop_loc.load(Ordering::Acquire)
                            || !state_loc.dictation.is_overlay_owner(session_id)
                        {
                            break;
                        }
                        if let Ok(Ok(resp)) = res {
                            if resp.ok {
                                let win_text = resp.text.unwrap_or_default().trim().to_string();
                                if !win_text.is_empty() {
                                    let cur_roll_bucket = pushed / (16_000 * 10);
                                    if is_rolling && cur_roll_bucket > rolled_count && !last_window_text.is_empty() {
                                        committed_prefix.push_str(&last_window_text);
                                        rolled_count = cur_roll_bucket;
                                    }
                                    last_window_text = win_text.clone();
                                    let combined = if committed_prefix.is_empty() {
                                        win_text
                                    } else {
                                        format!("{committed_prefix}{win_text}")
                                    };
                                    if combined != last_text {
                                        last_text = combined.clone();
                                        *state_loc
                                            .live_preview_text
                                            .write()
                                            .unwrap_or_else(|e| e.into_inner()) = Some(combined);
                                        if let Some(h) = &handle_loc {
                                            emit_overlay_state(
                                                h,
                                                &state_loc.current_overlay_payload(),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                })
            });

        // Unified 60ms RMS level callback + 250ms privacy poll + silence auto-stop.
        let silence_floor_dbfs = silence_auto_stop_floor_dbfs(quiet_whisper_mode);
        let mut capture_handle = {
            let mac_audio = dv_os::macos::MacAudioInput;
            let state_cb = Arc::clone(app_state);
            let gw_cb = gw_state.clone();
            let handle_cb = app_handle.cloned();
            let locked_cb = Arc::clone(&locked_flag);
            let auto_stop_cb = Arc::clone(&auto_stop_flag);
            let black_cb = Arc::clone(&blacklisted);
            let rolling_cb = Arc::clone(&rolling_16k);
            let total_pushed_cb = Arc::clone(&total_pushed);
            let mut last_emit = Instant::now() - OVERLAY_LEVEL_INTERVAL;
            let mut last_privacy_poll = Instant::now();
            let mut silent_since: Option<Instant> = None;
            let mut last_countdown: Option<u8> = None;

            let cb: Box<dyn FnMut(&[f32], u32) + Send> =
                Box::new(move |samples: &[f32], sr: u32| {
                    if last_privacy_poll.elapsed() >= Duration::from_millis(250) {
                        last_privacy_poll = Instant::now();
                        let sec_on = state_cb.platform.is_secure_input_active();
                        let blk_on = state_cb
                            .platform
                            .frontmost_app_fast()
                            .map(|f| is_blacklisted_app(&f.app_id, &f.app_name))
                            .unwrap_or(false);
                        if sec_on || blk_on {
                            black_cb.store(true, Ordering::Release);
                            let s_cancel = Arc::clone(&state_cb);
                            let h_cancel = handle_cb.clone();
                            tauri::async_runtime::spawn(async move {
                                s_cancel.dictation.cancel_session(
                                    &s_cancel,
                                    h_cancel.as_ref(),
                                    Some(session_id),
                                );
                            });
                            return;
                        }
                    }
                    if black_cb.load(Ordering::Acquire) {
                        return;
                    }
                    if let Some(tx) = &audio_chunk_tx {
                        let _ = tx.try_send((samples.to_vec(), sr));
                    }
                    let chunk_16k = resample_linear_mono(samples, sr.max(8_000), 16_000);
                    {
                        const MAX_ROLLING_SAMPLES: usize = 16_000 * 12;
                        let mut buf = rolling_cb.lock().unwrap_or_else(|e| e.into_inner());
                        buf.extend_from_slice(&chunk_16k);
                        if buf.len() > MAX_ROLLING_SAMPLES {
                            let drop_n = buf.len() - MAX_ROLLING_SAMPLES;
                            buf.drain(0..drop_n);
                        }
                    }
                    total_pushed_cb.fetch_add(chunk_16k.len(), Ordering::Release);

                    if !state_cb.dictation.is_overlay_owner(session_id) {
                        return;
                    }

                    let (dbfs, norm) = compute_chunk_rms_dbfs(samples);
                    let mut should_emit = false;
                    if last_emit.elapsed() >= OVERLAY_LEVEL_INTERVAL {
                        last_emit = Instant::now();
                        *state_cb.level_norm.write().unwrap_or_else(|e| e.into_inner()) =
                            Some(norm);
                        should_emit = true;
                    }

                    let is_locked = locked_cb.load(Ordering::Acquire);
                    let active_limit = if is_locked {
                        silence_limit_secs as u64
                    } else {
                        HOLD_SAFETY_SILENCE_SECS
                    };

                    if active_limit > 0 && !auto_stop_cb.load(Ordering::Acquire) {
                        if dbfs < silence_floor_dbfs {
                            let start_s = silent_since.get_or_insert_with(Instant::now);
                            let silent_secs = start_s.elapsed().as_secs();
                            let warn_at = active_limit.saturating_sub(3);
                            if silent_secs >= active_limit {
                                if auto_stop_cb
                                    .compare_exchange(
                                        false,
                                        true,
                                        Ordering::AcqRel,
                                        Ordering::Acquire,
                                    )
                                    .is_ok()
                                {
                                    if let Some(gw_stop) = gw_cb.clone() {
                                        let s_stop = Arc::clone(&state_cb);
                                        let s_reg = Arc::clone(&state_cb);
                                        let h_stop = handle_cb.clone();
                                        let task = tauri::async_runtime::spawn(async move {
                                            let _ = stop_and_settle_session(
                                                &s_stop,
                                                &gw_stop,
                                                h_stop.as_ref(),
                                                Some(session_id),
                                            )
                                            .await;
                                        });
                                        s_reg.dictation.register_settlement_task(task);
                                    }
                                    return;
                                }
                            } else if is_locked && silent_secs >= warn_at {
                                let rem = (active_limit - silent_secs).min(255) as u8;
                                if last_countdown != Some(rem) {
                                    last_countdown = Some(rem);
                                    *state_cb
                                        .auto_stop_countdown_secs
                                        .write()
                                        .unwrap_or_else(|e| e.into_inner()) = Some(rem);
                                    should_emit = true;
                                }
                            }
                        } else {
                            silent_since = None;
                            if last_countdown.is_some() {
                                last_countdown = None;
                                *state_cb
                                    .auto_stop_countdown_secs
                                    .write()
                                    .unwrap_or_else(|e| e.into_inner()) = None;
                                should_emit = true;
                            }
                        }
                    } else if last_countdown.is_some() {
                        silent_since = None;
                        last_countdown = None;
                        *state_cb
                            .auto_stop_countdown_secs
                            .write()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                        should_emit = true;
                    }

                    if should_emit {
                        if let Some(h) = &handle_cb {
                            emit_overlay_state(h, &state_cb.current_overlay_payload());
                        }
                    }
                });

            let state_err = Arc::clone(app_state);
            let gw_err = gw_state.clone();
            let handle_err = app_handle.cloned();
            let err_cb: Box<dyn FnOnce(String) + Send> = Box::new(move |msg: String| {
                tracing::warn!("CoreAudio mid-capture error (sid={session_id}): {msg}");
                if let Some(gw_stop) = gw_err {
                    let s_reg = Arc::clone(&state_err);
                    let task = tauri::async_runtime::spawn(async move {
                        let _ = stop_and_settle_session(
                            &state_err,
                            &gw_stop,
                            handle_err.as_ref(),
                            Some(session_id),
                        )
                        .await;
                    });
                    s_reg.dictation.register_settlement_task(task);
                } else {
                    state_err
                        .dictation
                        .cancel_session(&state_err, handle_err.as_ref(), Some(session_id));
                }
            });

            match mac_audio.start_lockfree_capture_streaming_with_error(Some(cb), Some(err_cb)) {
                Ok(h) => Some(h),
                Err(err) => {
                    local_stream_stop.store(true, Ordering::Release);
                    if let Some(t) = local_stream_task.take() {
                        t.abort();
                    }
                    if let Some(live) = live_handle.take() {
                        drop(live.audio_tx);
                        live.task.abort();
                        live.partial_task.abort();
                    }
                    let mut slot = self.active.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.as_ref().map(|c| c.session_id) == Some(session_id) {
                        slot.take();
                        self.active_session_id.store(0, Ordering::Release);
                    }
                    drop(slot);
                    self.apply_overlay_idle_if_owner(app_state, app_handle, session_id);
                    return Err(err);
                }
            }
        };

        // Phase 2: install handles if this session is still active; otherwise tear them down cleanly.
        let installed = {
            let mut slot = self.active.lock().unwrap_or_else(|e| e.into_inner());
            match slot.as_mut() {
                Some(cap) if cap.session_id == session_id => {
                    cap.local_stream_task = local_stream_task.take();
                    cap.live = live_handle.take();
                    cap.handle = capture_handle.take();
                    true
                }
                _ => false,
            }
        };
        if !installed {
            local_stream_stop.store(true, Ordering::Release);
            if let Some(t) = local_stream_task.take() {
                t.abort();
            }
            if let Some(live) = live_handle.take() {
                drop(live.audio_tx);
                live.task.abort();
                live.partial_task.abort();
            }
            if let Some(h) = capture_handle.take() {
                let _ = h.stop();
            }
            return Ok(());
        }

        // Async non-blocking AX probe solely to enrich `window_title`, record target element
        // fingerprint, position near caret (120ms budget when unsaved), & catch dynamic blacklist.
        let plat_probe = Arc::clone(&app_state.platform);
        let scene_probe = Arc::clone(&scene_slot);
        let fp_probe = Arc::clone(&target_fingerprint_slot);
        let black_probe = Arc::clone(&blacklisted);
        let state_probe = Arc::clone(app_state);
        let handle_probe = app_handle.cloned();
        tauri::async_runtime::spawn(async move {
            let plat_fp = Arc::clone(&plat_probe);
            let plat_caret = Arc::clone(&plat_probe);
            let identity_task = tokio::task::spawn_blocking(move || {
                let front = plat_probe.frontmost_app();
                let fp = plat_fp.focused_element_fingerprint();
                (front, fp)
            });
            let caret = if !has_saved_overlay_pos {
                tokio::time::timeout(
                    Duration::from_millis(120),
                    tokio::task::spawn_blocking(move || plat_caret.caret_bounds()),
                )
                .await
                .ok()
                .and_then(|r| r.ok())
                .flatten()
            } else {
                None
            };
            let (front, fp) = identity_task.await.unwrap_or((None, None));

            if let Some(fp_val) = fp {
                *fp_probe.lock().unwrap_or_else(|e| e.into_inner()) = Some(fp_val);
            }
            if !state_probe.dictation.is_overlay_owner(session_id) {
                return;
            }
            if let Some(bounds) = caret {
                if let Some(h) = &handle_probe {
                    let _ = position_overlay_for_caret(h, Some(bounds));
                }
            }
            if let Some(ctx) = front {
                if is_blacklisted_app(&ctx.app_id, &ctx.app_name) {
                    black_probe.store(true, Ordering::Release);
                    {
                        let mut guard = scene_probe.lock().unwrap_or_else(|e| e.into_inner());
                        *guard = Some(UtteranceScene {
                            state: UtteranceSceneState::ActiveWindow,
                            app_id: ctx.app_id,
                            app_name: ctx.app_name,
                            window_title: ctx.window_title,
                        });
                    }
                    state_probe
                        .dictation
                        .cancel_session(&state_probe, handle_probe.as_ref(), Some(session_id));
                    return;
                }
                let mut guard = scene_probe.lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some(UtteranceScene {
                    state: UtteranceSceneState::ActiveWindow,
                    app_id: ctx.app_id,
                    app_name: ctx.app_name,
                    window_title: ctx.window_title,
                });
            }
        });

        Ok(())
    }

    pub fn cancel(&self, app_state: &AppState, app_handle: Option<&AppHandle>) -> bool {
        self.cancel_session(app_state, app_handle, None)
    }

    pub fn cancel_session(
        &self,
        app_state: &AppState,
        app_handle: Option<&AppHandle>,
        expected_session: Option<u64>,
    ) -> bool {
        let taken = {
            let mut slot = self.active.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(exp) = expected_session {
                if slot.as_ref().map(|c| c.session_id) != Some(exp) {
                    // Check if user hit Esc while this session is in settling phase.
                    drop(slot);
                    let settling_sid = self.settling_session_id.load(Ordering::Acquire);
                    if settling_sid == exp {
                        self.settling_cancelled.store(true, Ordering::Release);
                        app_state.audio_cues.play(AudioCueKind::Cancel);
                        self.apply_overlay_idle_if_owner(app_state, app_handle, settling_sid);
                        return true;
                    }
                    return false;
                }
            }
            let cap = slot.take();
            if cap.is_some() {
                self.active_session_id.store(0, Ordering::Release);
            }
            cap
        };
        let Some(mut cap) = taken else {
            let settling_sid = self.settling_session_id.load(Ordering::Acquire);
            if settling_sid != 0 && expected_session.is_none() {
                self.settling_cancelled.store(true, Ordering::Release);
                app_state.audio_cues.play(AudioCueKind::Cancel);
                self.apply_overlay_idle_if_owner(app_state, app_handle, settling_sid);
                return true;
            }
            if expected_session.is_none() {
                unregister_cancel_shortcut(app_handle);
            }
            return false;
        };
        let _ = self
            .hotkey_session_id
            .compare_exchange(cap.session_id, 0, Ordering::AcqRel, Ordering::Acquire);
        cap.local_stream_stop.store(true, Ordering::Release);
        if let Some(t) = cap.local_stream_task.take() {
            t.abort();
        }
        if let Some(live) = cap.live.take() {
            drop(live.audio_tx);
            live.task.abort();
            live.partial_task.abort();
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(h) = cap.handle.take() {
                let _ = h.stop();
            }
        }
        app_state.audio_cues.play(AudioCueKind::Cancel);
        self.apply_overlay_idle_if_owner(app_state, app_handle, cap.session_id);
        true
    }

    pub fn on_right_option_released(
        &self,
        app_state: Arc<AppState>,
        gw_state: Arc<GatewayState>,
        app_handle: Option<AppHandle>,
    ) {
        let hotkey_sid = self.hotkey_session_id.load(Ordering::Acquire);
        if hotkey_sid == 0 {
            return;
        }
        let (should_stop_sid, locked_now_sid) = {
            let slot = self.active.lock().unwrap_or_else(|e| e.into_inner());
            match slot.as_ref() {
                Some(cap) if cap.session_id != hotkey_sid => (None, None),
                Some(cap) if cap.hands_free_locked.load(Ordering::Acquire) => (None, None),
                Some(cap) if cap.started_instant.elapsed() >= HOLD_TO_TALK_THRESHOLD => {
                    (Some(cap.session_id), None)
                }
                Some(cap) => {
                    // Short tap (< 350ms): lock into hands-free mode until next tap or silence auto-stop.
                    cap.hands_free_locked.store(true, Ordering::Release);
                    (None, Some(cap.session_id))
                }
                None => (None, None),
            }
        };
        if let Some(sid) = locked_now_sid {
            let payload = {
                let _ui = self
                    .overlay_ui_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if self.is_overlay_owner(sid) {
                    *app_state
                        .recording_mode
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = Some("locked".to_string());
                    *app_state
                        .overlay_hint
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = Some("已锁定 · 再按结束".to_string());
                    Some(app_state.current_overlay_payload())
                } else {
                    None
                }
            };
            if let (Some(h), Some(p)) = (&app_handle, payload) {
                emit_overlay_state(h, &p);
            }
        }
        if let Some(sid) = should_stop_sid {
            let s_settle = Arc::clone(&app_state);
            let handle_ref = app_handle.clone();
            let task = tauri::async_runtime::spawn(async move {
                let _ = stop_and_settle_session(
                    &s_settle,
                    &gw_state,
                    handle_ref.as_ref(),
                    Some(sid),
                )
                .await;
            });
            app_state.dictation.push_settlement_task(task);
        }
    }

    fn take_active(
        &self,
        with_tail_drain: bool,
        expected_session: Option<u64>,
    ) -> Result<Option<TakenCapture>, (u64, String)> {
        let mut cap = {
            let mut slot = self.active.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(exp) = expected_session {
                if slot.as_ref().map(|c| c.session_id) != Some(exp) {
                    return Ok(None);
                }
            }
            let taken = slot.take();
            if let Some(ref c) = taken {
                self.settling_cancelled.store(false, Ordering::Release);
                self.settling_session_id
                    .store(c.session_id, Ordering::Release);
                self.active_session_id.store(0, Ordering::Release);
            }
            let Some(c) = taken else {
                return Ok(None);
            };
            c
        };
        let _ = self
            .hotkey_session_id
            .compare_exchange(cap.session_id, 0, Ordering::AcqRel, Ordering::Acquire);
        cap.local_stream_stop.store(true, Ordering::Release);
        if let Some(t) = cap.local_stream_task.take() {
            t.abort();
        }
        let live = cap.live.take();
        let elapsed_ms = cap.started_instant.elapsed().as_millis() as u64;
        let blacklisted = cap.blacklisted.load(Ordering::Acquire);
        let quiet_whisper_mode = cap.quiet_whisper_mode;
        let cloud_live_failed = cap.cloud_live_failed.load(Ordering::Acquire);
        let scene = cap
            .scene_slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_else(default_scene);
        let target_fingerprint = cap
            .target_fingerprint_slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        #[cfg(target_os = "macos")]
        {
            let Some(h) = cap.handle.take() else {
                if let Some(l) = live {
                    l.task.abort();
                    l.partial_task.abort();
                }
                let _ = self.settling_session_id.compare_exchange(
                    cap.session_id,
                    0,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                return Err((cap.session_id, "capture_handle_missing".to_string()));
            };
            let tail_ms = if with_tail_drain && !blacklisted {
                dv_os::macos::RELEASE_TAIL_DRAIN_MS
            } else {
                0
            };
            match h.stop_with_tail(tail_ms) {
                Ok(audio) => {
                    if audio.stream_error {
                        tracing::warn!(
                            "CoreAudio stream error during capture; settling {} captured samples",
                            audio.samples.len()
                        );
                    }
                    if audio.truncated_by_limit || audio.ring_overflows > 0 {
                        tracing::warn!(
                            "capture truncated={} ring_overflows={} samples={}",
                            audio.truncated_by_limit,
                            audio.ring_overflows,
                            audio.samples.len()
                        );
                    }
                    Ok(Some(TakenCapture {
                        session_id: cap.session_id,
                        t_start: cap.started_at_iso,
                        elapsed_ms,
                        target_pid: cap.target_pid,
                        target_fingerprint,
                        scene,
                        blacklisted,
                        quiet_whisper_mode,
                        cloud_live_failed,
                        stream_error: audio.stream_error,
                        truncated_by_limit: audio.truncated_by_limit,
                        ring_overflows: audio.ring_overflows,
                        device_name: audio.device_name,
                        device_uid: audio.device_uid,
                        raw_samples: audio.samples,
                        sample_rate: audio.sample_rate,
                        live,
                    }))
                }
                Err(err) => {
                    if let Some(l) = live {
                        l.task.abort();
                        l.partial_task.abort();
                    }
                    let _ = self.settling_session_id.compare_exchange(
                        cap.session_id,
                        0,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                    tracing::warn!("capture stop error: {err}");
                    Err((cap.session_id, err))
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            if let Some(l) = live {
                l.task.abort();
                l.partial_task.abort();
            }
            let _ = (
                cap,
                elapsed_ms,
                scene,
                target_fingerprint,
                blacklisted,
                quiet_whisper_mode,
                cloud_live_failed,
                with_tail_drain,
            );
            Ok(None)
        }
    }
}

pub async fn stop_and_settle(
    app_state: &AppState,
    gw_state: &Arc<GatewayState>,
    app_handle: Option<&AppHandle>,
) -> DictationOutcome {
    stop_and_settle_session(app_state, gw_state, app_handle, None).await
}

pub async fn stop_and_settle_session(
    app_state: &AppState,
    gw_state: &Arc<GatewayState>,
    app_handle: Option<&AppHandle>,
    expected_session: Option<u64>,
) -> DictationOutcome {
    let taken_res = app_state.dictation.take_active(true, expected_session);
    let mut cap = match taken_res {
        Ok(Some(c)) => c,
        Ok(None) => {
            return DictationOutcome {
                ok: false,
                empty_vad: false,
                pasted: false,
                degraded_to_local: false,
                asr_model: String::new(),
                action: "not_recording".to_string(),
                utterance_id: None,
                clean_text: None,
                error: Some("not_recording".to_string()),
            };
        }
        Err((sid, err)) => {
            // P1-11: always clean up overlay & Esc on capture error so the orb never sticks.
            app_state.audio_cues.play(AudioCueKind::Fallback);
            app_state
                .dictation
                .apply_overlay_idle_if_owner(app_state, app_handle, sid);
            return DictationOutcome {
                ok: false,
                empty_vad: false,
                pasted: false,
                degraded_to_local: false,
                asr_model: String::new(),
                action: "capture_error".to_string(),
                utterance_id: None,
                clean_text: None,
                error: Some(err),
            };
        }
    };

    let sid = cap.session_id;
    // Check if Esc fired during the 200 ms tail drain before touching overlay or starting ASR.
    if app_state.dictation.settling_session_id.load(Ordering::Acquire) == sid
        && app_state.dictation.settling_cancelled.load(Ordering::Acquire)
    {
        if let Some(live) = cap.live.take() {
            drop(live.audio_tx);
            live.task.abort();
            live.partial_task.abort();
        }
        let _ = app_state
            .dictation
            .settling_session_id
            .compare_exchange(sid, 0, Ordering::AcqRel, Ordering::Acquire);
        app_state
            .dictation
            .apply_overlay_idle_if_owner(app_state, app_handle, sid);
        return DictationOutcome {
            ok: true,
            empty_vad: false,
            pasted: false,
            degraded_to_local: false,
            asr_model: String::new(),
            action: "cancelled_during_settle".to_string(),
            utterance_id: None,
            clean_text: None,
            error: None,
        };
    }

    let settling_payload = {
        let _ui = app_state
            .dictation
            .overlay_ui_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if app_state.dictation.is_overlay_owner(sid) {
            *app_state
                .auto_stop_countdown_secs
                .write()
                .unwrap_or_else(|e| e.into_inner()) = None;
            *app_state
                .overlay_hint
                .write()
                .unwrap_or_else(|e| e.into_inner()) = Some("正在上屏…".to_string());
            *app_state
                .recording_state
                .write()
                .unwrap_or_else(|e| e.into_inner()) = "settling".to_string();
            Some(app_state.current_overlay_payload())
        } else {
            None
        }
    };
    if let (Some(h), Some(p)) = (app_handle, settling_payload) {
        emit_overlay_state(h, &p);
    }

    let precomputed_live: Option<(String, String)> = if let Some(mut live) = cap.live.take() {
        drop(live.audio_tx);
        let res = tokio::time::timeout(Duration::from_secs(6), &mut live.task).await;
        if res.is_err() {
            // P1-5: abort timed-out cloud task and mark utterance failed so we do NOT double-retry cloud.
            live.task.abort();
            cap.cloud_live_failed = true;
            record_dashscope_failure(
                gw_state,
                live.epoch,
                live.req_seq,
                "cloud_stream_finish_timeout".to_string(),
            );
        }
        live.partial_task.abort();
        match res {
            Ok(Ok(Ok(tr))) if !tr.text.trim().is_empty() => Some((tr.text, tr.model)),
            _ => {
                cap.cloud_live_failed = true;
                None
            }
        }
    } else {
        None
    };

    let outcome = settle_captured_audio_internal(
        app_state,
        gw_state,
        sid,
        cap.t_start,
        cap.elapsed_ms,
        cap.target_pid,
        cap.target_fingerprint,
        cap.scene,
        cap.blacklisted,
        cap.quiet_whisper_mode,
        cap.cloud_live_failed,
        cap.stream_error,
        cap.truncated_by_limit,
        cap.ring_overflows,
        cap.device_name,
        cap.device_uid,
        cap.raw_samples,
        cap.sample_rate,
        precomputed_live,
        app_handle,
        true,
    )
    .await;

    let _ = app_state
        .dictation
        .settling_session_id
        .compare_exchange(sid, 0, Ordering::AcqRel, Ordering::Acquire);

    tracing::info!(
        "dictation settled: sid={}, action={}, pasted={}, degraded_local={}, model={}, chars={}",
        sid,
        outcome.action,
        outcome.pasted,
        outcome.degraded_to_local,
        outcome.asr_model,
        outcome
            .clean_text
            .as_deref()
            .map(|s| s.chars().count())
            .unwrap_or(0)
    );

    let show_feedback_toast = app_state.dictation.is_overlay_owner(sid)
        && ((!outcome.pasted
            && outcome
                .clean_text
                .as_deref()
                .map(|s| !s.is_empty())
                .unwrap_or(false))
            || matches!(
                outcome.action.as_str(),
                "empty_transcript_archived" | "archive_failed"
            ));

    if show_feedback_toast {
        if let Some(h) = app_handle {
            let hint_text = match outcome.action.as_str() {
                "off_focus_fallback" => "未检测到输入框，已复制到剪贴板 · Command+V 粘贴",
                "target_switched_fallback" => "窗口已切换，已复制到剪贴板 · Command+V 粘贴",
                "copied_fallback" => "已复制到剪贴板，按 Command+V 粘贴",
                "timed_out_restored" => "粘贴超时，已还原剪贴板，请在记录页复制",
                "paste_error" => "未能自动粘贴，请在记录页复制",
                "skipped_secure_input" => "检测到密码输入框，已跳过粘贴",
                "empty_transcript_archived" => "识别未成功，原声已保留",
                "archive_failed" => "识别与原声保存均未完成，请重试",
                _ => "未能自动粘贴，请在记录页复制",
            };
            let is_off_focus = matches!(
                outcome.action.as_str(),
                "off_focus_fallback" | "target_switched_fallback" | "skipped_secure_input"
            );
            let show_copy_text = !matches!(
                outcome.action.as_str(),
                "skipped_secure_input" | "paste_error" | "timed_out_restored"
            );
            let toast_payload = {
                let _ui = app_state
                    .dictation
                    .overlay_ui_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if app_state.dictation.is_overlay_owner(sid) {
                    *app_state
                        .live_preview_text
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    *app_state
                        .level_norm
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                    *app_state
                        .off_focus_text
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = if show_copy_text {
                        outcome.clean_text.clone()
                    } else {
                        None
                    };
                    *app_state
                        .overlay_hint
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = Some(hint_text.to_string());
                    Some(app_state.current_overlay_payload())
                } else {
                    None
                }
            };
            if let Some(p) = toast_payload {
                emit_overlay_state(h, &p);
                tokio::time::sleep(Duration::from_millis(if is_off_focus { 3500 } else { 2200 }))
                    .await;
            }
        }
    }

    app_state
        .dictation
        .apply_overlay_idle_if_owner(app_state, app_handle, sid);
    outcome
}

/// Core hardware-independent synchronous dictation settlement pipeline (unit-testable):
/// waits for archival before returning so tests can immediately assert persisted `.opus` / DB rows.
pub async fn settle_captured_audio(
    app_state: &AppState,
    gw_state: &GatewayState,
    t_start: String,
    scene: UtteranceScene,
    raw_samples: &[f32],
    sample_rate: u32,
) -> DictationOutcome {
    let elapsed_ms = (raw_samples.len() as u64 * 1000) / sample_rate.max(8_000) as u64;
    let quiet_whisper_mode = gw_state
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .audio
        .quiet_whisper_mode;
    let gw_arc = Arc::new(GatewayState {
        paths: gw_state.paths.clone(),
        storage: Arc::clone(&gw_state.storage),
        config: Arc::clone(&gw_state.config),
        config_write_lock: Arc::clone(&gw_state.config_write_lock),
        memory: Arc::clone(&gw_state.memory),
        memory_write_lock: Arc::clone(&gw_state.memory_write_lock),
        supervisor: Arc::clone(&gw_state.supervisor),
        platform: Arc::clone(&gw_state.platform),
        token: gw_state.token.clone(),
        web_dist_dir: gw_state.web_dist_dir.clone(),
        default_worker_engine: gw_state.default_worker_engine,
        local_model_dir: gw_state.local_model_dir.clone(),
        local_binary_ready: gw_state.local_binary_ready,
        local_asr_ready: gw_state.local_asr_ready,
        allow_loopback_ws: gw_state.allow_loopback_ws,
        dashscope_circuit: Arc::clone(&gw_state.dashscope_circuit),
        overlay_notifier: gw_state.overlay_notifier.clone(),
        utterance_settled_notifier: gw_state.utterance_settled_notifier.clone(),
        audio_cues: gw_state.audio_cues.clone(),
        tray_sound_sync: gw_state.tray_sound_sync.clone(),
        cpu_only: Arc::clone(&gw_state.cpu_only),
        skill_report: Arc::clone(&gw_state.skill_report),
        ws_semaphore: Arc::clone(&gw_state.ws_semaphore),
    });
    settle_captured_audio_internal(
        app_state,
        &gw_arc,
        0,
        t_start,
        elapsed_ms,
        None,
        None,
        scene,
        false,
        quiet_whisper_mode,
        false,
        false,
        false,
        0,
        "DoraVoice Desktop".to_string(),
        None,
        raw_samples.to_vec(),
        sample_rate,
        None,
        None,
        false,
    )
    .await
}

struct ArchiveJob {
    gw_state: Arc<GatewayState>,
    raw_samples: Vec<f32>,
    sample_rate: u32,
    utterance: DoraVoiceUtterance,
    skip_event_log: bool,
}

fn run_archive_job_sync(job: ArchiveJob) -> Result<(), String> {
    let ogg_bytes = if !job.raw_samples.is_empty() {
        match encode_canonical_48k_ogg_opus(&job.raw_samples, job.sample_rate.max(8_000)) {
            Ok(bytes) => Some(bytes),
            Err(err) => {
                let msg = format!("failed to encode canonical 48k OggOpus archive: {err}");
                tracing::error!("{msg}");
                return Err(msg);
            }
        }
    } else {
        None
    };

    match job
        .gw_state
        .storage
        .insert_utterance(job.utterance, ogg_bytes.as_deref(), None)
    {
        Ok(inserted) => {
            if !inserted.utterance.clean_text.is_empty() {
                let _ = job
                    .gw_state
                    .storage
                    .record_lexicon_terms(&inserted.utterance.clean_text);
            }
            if !job.skip_event_log {
                if let Err(err) = append_speech_event(&job.gw_state.paths, &inserted.utterance) {
                    tracing::warn!("failed to append speech event: {err}");
                }
            }
            if let Some(notify) = &job.gw_state.utterance_settled_notifier {
                notify(&inserted.utterance.id);
            }
            Ok(())
        }
        Err(err) => {
            let msg = format!("CRITICAL: failed to archive utterance to storage: {err}");
            tracing::error!("{msg}");
            Err(msg)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn settle_captured_audio_internal(
    app_state: &AppState,
    gw_state: &Arc<GatewayState>,
    session_id: u64,
    t_start: String,
    elapsed_ms: u64,
    target_pid: Option<i32>,
    target_fingerprint: Option<String>,
    scene: UtteranceScene,
    blacklisted: bool,
    quiet_whisper_mode: bool,
    cloud_live_failed: bool,
    stream_error: bool,
    truncated_by_limit: bool,
    ring_overflows: u64,
    device_name: String,
    device_uid: Option<String>,
    raw_samples: Vec<f32>,
    sample_rate: u32,
    precomputed_live: Option<(String, String)>,
    app_handle: Option<&AppHandle>,
    async_archive: bool,
) -> DictationOutcome {
    // Cancel check if Esc fired during settling.
    if session_id != 0
        && app_state.dictation.settling_session_id.load(Ordering::Acquire) == session_id
        && app_state.dictation.settling_cancelled.load(Ordering::Acquire)
    {
        return DictationOutcome {
            ok: true,
            empty_vad: false,
            pasted: false,
            degraded_to_local: false,
            asr_model: String::new(),
            action: "cancelled_during_settle".to_string(),
            utterance_id: None,
            clean_text: None,
            error: None,
        };
    }

    // P0-3 hard privacy block: blacklisted apps NEVER reach ASR, paste, DB, .opus, or events.jsonl.
    let live_blacklisted = app_state
        .platform
        .frontmost_app_fast()
        .map(|f| is_blacklisted_app(&f.app_id, &f.app_name))
        .unwrap_or(false);
    if blacklisted || live_blacklisted || is_blacklisted_app(&scene.app_id, &scene.app_name) {
        return DictationOutcome {
            ok: true,
            empty_vad: false,
            pasted: false,
            degraded_to_local: false,
            asr_model: String::new(),
            action: "blacklisted_app_blocked".to_string(),
            utterance_id: None,
            clean_text: None,
            error: None,
        };
    }

    let t_end = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let pcm_16k = resample_linear_mono(&raw_samples, sample_rate.max(8_000), 16_000);
    let pcm_i16 = f32_to_i16_pcm(&pcm_16k);
    let cfg = gw_state
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    let vad_cfg = if quiet_whisper_mode {
        quiet_whisper_vad_config()
    } else {
        AdaptiveVadConfig::default()
    };

    let vad = analyze_pcm_i16(&pcm_i16, 16_000, &vad_cfg);
    let preserve_interrupted = stream_error && raw_samples.len() >= (sample_rate.max(8_000) as usize / 2);
    if !vad.has_speech && precomputed_live.is_none() && !preserve_interrupted {
        // Silent accidental tap (< 250ms): stay completely quiet without alarming beep or empty row.
        if elapsed_ms < ACCIDENTAL_TAP_MAX_MS {
            return DictationOutcome {
                ok: true,
                empty_vad: true,
                pasted: false,
                degraded_to_local: false,
                asr_model: String::new(),
                action: "accidental_tap_ignored".to_string(),
                utterance_id: None,
                clean_text: None,
                error: None,
            };
        }
        app_state.audio_cues.play(AudioCueKind::Fallback);
        return DictationOutcome {
            ok: true,
            empty_vad: true,
            pasted: false,
            degraded_to_local: false,
            asr_model: String::new(),
            action: format!("vad_gated:{}", vad.reason),
            utterance_id: None,
            clean_text: None,
            error: None,
        };
    }

    let mem_snapshot = gw_state
        .memory
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let (verbatim_raw, asr_model, degraded_to_local, fallback_reason) =
        if let Some((live_txt, live_model)) = precomputed_live {
            (live_txt.trim().to_string(), live_model, false, None)
        } else {
            let hotwords = mem_snapshot.top_hotwords(32);
            let asr_pcm = trim_speech_with_padding(
                &pcm_16k,
                16_000,
                &vad_cfg,
                VAD_PRE_ROLL_MS,
                VAD_END_PADDING_MS,
            );
            let routed = if cloud_live_failed {
                // Skip retrying a cloud session that already failed during this utterance.
                let (text, engine_used) = if gw_state.local_asr_ready {
                    run_local_worker(
                        gw_state,
                        gw_state.default_worker_engine,
                        &asr_pcm,
                        hotwords,
                    )
                    .await
                } else {
                    (String::new(), "unavailable".to_string())
                };
                let (_, reason, _) = dashscope_circuit_snapshot(&gw_state.dashscope_circuit);
                crate::asr_router::RoutedAsrResult {
                    text,
                    asr_model: engine_used,
                    degraded_to_local: gw_state.local_asr_ready,
                    fallback_reason: reason,
                }
            } else {
                transcribe_routed(gw_state, &asr_pcm, hotwords, None).await
            };
            (
                routed.text.trim().to_string(),
                routed.asr_model,
                routed.degraded_to_local,
                routed.fallback_reason,
            )
        };

    // Re-check cancellation right after async ASR completes.
    if session_id != 0
        && app_state.dictation.settling_session_id.load(Ordering::Acquire) == session_id
        && app_state.dictation.settling_cancelled.load(Ordering::Acquire)
    {
        return DictationOutcome {
            ok: true,
            empty_vad: false,
            pasted: false,
            degraded_to_local,
            asr_model,
            action: "cancelled_during_settle".to_string(),
            utterance_id: None,
            clean_text: None,
            error: None,
        };
    }

    let duration_ms = (pcm_16k.len() as u64 * 1000) / 16_000;
    let ingested_at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let utt_id = generate_utterance_id();
    let device_kind = if cfg!(target_os = "windows") {
        UtteranceDeviceKind::DesktopWin
    } else {
        UtteranceDeviceKind::DesktopMac
    };
    let effective_model = if device_name.trim().is_empty() {
        "DoraVoice Desktop".to_string()
    } else {
        device_name
    };
    let capture_profile = Some(CaptureProfile {
        sample_rate: 48_000,
        bitrate: CANONICAL_ARCHIVE_BITRATE_BPS,
        source_sample_rate: Some(sample_rate.max(8_000)),
        ..CaptureProfile::default()
    });
    if truncated_by_limit || ring_overflows > 0 || stream_error {
        tracing::info!(
            "archiving utterance {} with capture flags: stream_error={}, truncated={}, ring_overflows={}",
            utt_id,
            stream_error,
            truncated_by_limit,
            ring_overflows
        );
    }

    // P1-9: even when ASR fails / returns empty on real speech, still preserve the 48 kHz archive
    // and report honest status based on actual disk commit!
    if verbatim_raw.is_empty() {
        app_state.audio_cues.play(AudioCueKind::Fallback);
        let fallback_utt = DoraVoiceUtterance {
            schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
            id: utt_id.clone(),
            t_start,
            t_end,
            ingested_at: ingested_at.clone(),
            duration_ms,
            device: UtteranceDevice {
                kind: device_kind,
                model: effective_model,
                device_id: device_uid,
            },
            output_action: UtteranceOutputAction::SilentArchive,
            scene,
            verbatim_raw: String::new(),
            clean_text: String::new(),
            removed_fillers: Vec::new(),
            cues: UtteranceCues::default(),
            segments: Vec::new(),
            counts: UtteranceCounts::default(),
            audio: UtteranceAudioMeta {
                tier: AudioTier::None,
                local_rel_path: None,
                sha256: String::new(),
                bytes: 0,
                github_release_tag: None,
                github_asset_id: None,
                capture_profile,
                is_preview_audio: false,
            },
            derivation: Some(UtteranceDerivation {
                asr_model: asr_model.clone(),
                refine_model: "deterministic".to_string(),
                derived_at: ingested_at,
                revision: 1,
            }),
            redacted_count: 0,
            style_mode: None,
            memory_replacements: Vec::new(),
        };
        let job = ArchiveJob {
            gw_state: Arc::clone(gw_state),
            raw_samples,
            sample_rate,
            utterance: fallback_utt,
            skip_event_log: true,
        };
        let archive_res = tokio::task::spawn_blocking(move || run_archive_job_sync(job))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        let (action, err_msg) = match archive_res {
            Ok(()) => ("empty_transcript_archived".to_string(), fallback_reason),
            Err(e) => ("archive_failed".to_string(), Some(e)),
        };
        return DictationOutcome {
            ok: false,
            empty_vad: false,
            pasted: false,
            degraded_to_local,
            asr_model,
            action,
            utterance_id: Some(utt_id),
            clean_text: None,
            error: err_msg,
        };
    }

    let style_mode = cfg
        .styles
        .app_overrides
        .get(&scene.app_id)
        .copied()
        .unwrap_or_else(|| {
            if !scene.app_id.is_empty() {
                style_for_app_id(&scene.app_id)
            } else {
                cfg.styles.default_mode
            }
        });

    let cleaned = clean_with_style(
        &verbatim_raw,
        style_mode,
        &mem_snapshot,
        &StyleOptions {
            simplified_chinese: cfg.memory.simplified_chinese,
            is_terminal: is_terminal_app_id(&scene.app_id),
            punctuation_mode: cfg.styles.punctuation_mode,
        },
    );

    let (pasted, output_action, paste_action_str) = if cleaned.text.is_empty() {
        (false, UtteranceOutputAction::SilentArchive, "empty_cleaned")
    } else {
        let plat_paste = Arc::clone(&app_state.platform);
        let ledger = Arc::clone(&app_state.paste_ledger);
        let text_to_paste = cleaned.text.clone();
        let expected_fp = target_fingerprint;
        let paste_outcome = tokio::task::spawn_blocking(move || {
            let _serial = ledger.lock_serial();
            if plat_paste.is_secure_input_active() {
                ledger.record(&text_to_paste, false, true);
                return Ok("skipped_secure_input");
            }
            // P0-4: re-verify frontmost app, blacklist, PID, and focused element BEFORE clipboard or Cmd+V.
            let curr_opt = plat_paste.frontmost_app_fast();
            if let Some(ref curr) = curr_opt {
                if is_blacklisted_app(&curr.app_id, &curr.app_name) {
                    ledger.record(&text_to_paste, false, true);
                    return Ok("skipped_secure_input");
                }
                if let Some(expected_pid) = target_pid {
                    if curr.pid != expected_pid {
                        let copied = plat_paste
                            .keep_text_on_clipboard_if_unchanged(&text_to_paste, None)
                            .unwrap_or(false);
                        ledger.record(&text_to_paste, false, true);
                        return Ok(if copied {
                            "target_switched_fallback"
                        } else {
                            "paste_error"
                        });
                    }
                }
            } else if target_pid.is_some() {
                // Target identity was known at start and lost before paste: fail safe!
                let copied = plat_paste
                    .keep_text_on_clipboard_if_unchanged(&text_to_paste, None)
                    .unwrap_or(false);
                ledger.record(&text_to_paste, false, true);
                return Ok(if copied {
                    "target_switched_fallback"
                } else {
                    "paste_error"
                });
            }
            if let Some(ref exp_fp) = expected_fp {
                if plat_paste.focused_element_fingerprint().as_deref() != Some(exp_fp.as_str()) {
                    let copied = plat_paste
                        .keep_text_on_clipboard_if_unchanged(&text_to_paste, None)
                        .unwrap_or(false);
                    ledger.record(&text_to_paste, false, true);
                    return Ok(if copied {
                        "target_switched_fallback"
                    } else {
                        "paste_error"
                    });
                }
            }
            let before_ax = plat_paste.read_focused_text_value();
            let res = plat_paste.paste_with_receipt(&text_to_paste, Duration::from_millis(2000));
            match res {
                Ok(
                    ref variant @ (PasteResult::ReceiptConfirmed { .. }
                    | PasteResult::PostedUnverified { .. }),
                ) => {
                    let is_receipt_confirmed =
                        matches!(variant, PasteResult::ReceiptConfirmed { .. });
                    let verified = if let Some(prev) = before_ax {
                        std::thread::sleep(Duration::from_millis(60));
                        let after_ax = plat_paste.read_focused_text_value();
                        if after_ax.as_deref() == Some(prev.as_str()) {
                            let copied = plat_paste
                                .keep_text_on_clipboard_if_unchanged(&text_to_paste, None)
                                .unwrap_or(false);
                            ledger.record(&text_to_paste, false, true);
                            return Ok(if copied {
                                "off_focus_fallback"
                            } else {
                                "paste_error"
                            });
                        }
                        after_ax.is_some() || is_receipt_confirmed
                    } else {
                        is_receipt_confirmed
                    };
                    ledger.record(&text_to_paste, verified, false);
                    Ok("pasted")
                }
                Ok(PasteResult::CopiedFallback) => {
                    ledger.record(&text_to_paste, false, true);
                    Ok("copied_fallback")
                }
                Ok(PasteResult::SkippedSecureInput) => {
                    ledger.record(&text_to_paste, false, true);
                    Ok("skipped_secure_input")
                }
                Ok(PasteResult::TimedOutRestored) => {
                    ledger.record(&text_to_paste, false, true);
                    Ok("timed_out_restored")
                }
                Ok(PasteResult::NotImplemented) => Ok("not_implemented"),
                Err(err) => {
                    ledger.record(&text_to_paste, false, true);
                    Err(err)
                }
            }
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        match paste_outcome {
            Ok("pasted") => {
                app_state.audio_cues.play(AudioCueKind::Complete);
                app_state
                    .dictation
                    .apply_overlay_idle_if_owner(app_state, app_handle, session_id);
                (true, UtteranceOutputAction::Pasted, "pasted")
            }
            Ok(code @ ("off_focus_fallback" | "target_switched_fallback" | "copied_fallback")) => {
                app_state.audio_cues.play(AudioCueKind::Fallback);
                (false, UtteranceOutputAction::FallbackToast, code)
            }
            Ok("skipped_secure_input") => {
                app_state.audio_cues.play(AudioCueKind::Fallback);
                (
                    false,
                    UtteranceOutputAction::FallbackToast,
                    "skipped_secure_input",
                )
            }
            Ok("timed_out_restored") => {
                app_state.audio_cues.play(AudioCueKind::Fallback);
                (
                    false,
                    UtteranceOutputAction::FallbackToast,
                    "timed_out_restored",
                )
            }
            Ok("not_implemented") => {
                (false, UtteranceOutputAction::SilentArchive, "not_implemented")
            }
            _ => {
                app_state.audio_cues.play(AudioCueKind::Fallback);
                (false, UtteranceOutputAction::FallbackToast, "paste_error")
            }
        }
    };

    let utterance = DoraVoiceUtterance {
        schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
        id: utt_id.clone(),
        t_start: t_start.clone(),
        t_end: t_end.clone(),
        ingested_at: ingested_at.clone(),
        duration_ms,
        device: UtteranceDevice {
            kind: device_kind,
            model: effective_model,
            device_id: device_uid,
        },
        output_action,
        scene: scene.clone(),
        verbatim_raw: verbatim_raw.clone(),
        clean_text: cleaned.text.clone(),
        removed_fillers: cleaned.removed_fillers,
        cues: UtteranceCues::default(),
        segments: vec![UtteranceSegment {
            t0_ms: 0,
            t1_ms: duration_ms,
            t_abs_start: t_start,
            t_abs_end: t_end,
            raw: verbatim_raw.clone(),
            clean: cleaned.text.clone(),
        }],
        counts: UtteranceCounts {
            verbatim_chars: verbatim_raw.chars().count(),
            clean_chars: cleaned.text.chars().count(),
        },
        audio: UtteranceAudioMeta {
            tier: AudioTier::None,
            local_rel_path: None,
            sha256: String::new(),
            bytes: 0,
            github_release_tag: None,
            github_asset_id: None,
            capture_profile,
            is_preview_audio: false,
        },
        derivation: Some(UtteranceDerivation {
            asr_model: asr_model.clone(),
            refine_model: "deterministic".to_string(),
            derived_at: ingested_at,
            revision: 1,
        }),
        redacted_count: 0,
        style_mode: Some(style_mode),
        memory_replacements: cleaned.memory_replacements,
    };

    let job = ArchiveJob {
        gw_state: Arc::clone(gw_state),
        raw_samples,
        sample_rate,
        utterance,
        skip_event_log: blacklisted,
    };
    if async_archive {
        let task = tauri::async_runtime::spawn(async move {
            let _ = tokio::task::spawn_blocking(move || {
                if let Err(err) = run_archive_job_sync(job) {
                    tracing::error!("background archive failed: {err}");
                }
            })
            .await;
        });
        app_state.dictation.push_archive_task(task);
    } else {
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(err) = run_archive_job_sync(job) {
                tracing::error!("sync archive failed: {err}");
            }
        })
        .await;
    }

    // Post-paste 15s edit observer: if user corrects a misrecognized term in the same app,
    // record a deduplicated pending suggestion via serialized mutate_and_persist_memory.
    if pasted && cfg.memory.auto_learn_suggestions && !cleaned.text.is_empty() {
        let plat_obs = Arc::clone(&app_state.platform);
        let gw_obs = Arc::clone(gw_state);
        let pasted_text = cleaned.text.clone();
        let target_app_id = scene.app_id.clone();
        let target_app_name = scene.app_name.clone();
        tokio::spawn(async move {
            let mut last_seen = pasted_text.clone();
            for wait_secs in [4u64, 5, 5] {
                tokio::time::sleep(Duration::from_secs(wait_secs)).await;
                let plat_probe = Arc::clone(&plat_obs);
                let target_id = target_app_id.clone();
                let observed = tokio::task::spawn_blocking(move || {
                    if !target_id.is_empty() {
                        match plat_probe.frontmost_app() {
                            Some(ctx) if ctx.app_id == target_id => {}
                            _ => return None,
                        }
                    }
                    plat_probe.read_focused_text_value()
                })
                .await
                .ok()
                .flatten();

                let Some(obs) = observed else {
                    break;
                };
                if obs == last_seen {
                    continue;
                }
                last_seen = obs.clone();
                if let Some((from, to)) = extract_correction_suggestion(&pasted_text, &obs) {
                    let app_name_cl = target_app_name.clone();
                    if let Err(err) = mutate_and_persist_memory(&gw_obs, |store| {
                        if let Some(existing) = store
                            .pending_suggestions
                            .iter_mut()
                            .find(|s| s.from == from && s.to == to)
                        {
                            existing.count = existing.count.saturating_add(1);
                            if !app_name_cl.is_empty() {
                                existing.app = app_name_cl;
                            }
                        } else {
                            let id = format!(
                                "sug_auto_{}",
                                Utc::now().timestamp_millis() & 0xffff_ffff
                            );
                            store.pending_suggestions.push(PendingSuggestion {
                                id,
                                from,
                                to,
                                count: 1,
                                app: app_name_cl,
                            });
                        }
                        Ok(())
                    }) {
                        tracing::debug!("failed to persist auto-learn suggestion: {err}");
                    }
                    break;
                }
            }
        });
    }

    DictationOutcome {
        ok: true,
        empty_vad: false,
        pasted,
        degraded_to_local,
        asr_model,
        action: paste_action_str.to_string(),
        utterance_id: Some(utt_id),
        clean_text: Some(cleaned.text),
        error: fallback_reason,
    }
}
