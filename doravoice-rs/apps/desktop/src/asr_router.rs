// Unified Dual-Track ASR Router:
// - Cloud: Pure-Rust Alibaba Cloud Bailian (DashScope) WebSocket duplex ASR (rustls + ring)
// - Local: Zero-Python MLX Swift Qwen3-ASR (`speech-swift`) via isolated `--worker` child process
// Automatic seamless fallback to local engine whenever cloud key is missing, unreachable, or fails.

use crate::engines::{is_hard_cloud_error, sanitize_secret, DashScopeClient, DashScopePartialEvent};
use crate::gateway::GatewayState;
use dv_core::config::{AsrMode, DoraVoiceConfig};
use dv_core::protocol::WorkerEngineKind;
use dv_os::AppAndVault;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

pub const DASHSCOPE_KEYCHAIN_KEY: &str = "dashscope_api_key";
pub const DASHSCOPE_CIRCUIT_COOLDOWN: Duration = Duration::from_secs(300);
static CLOUD_REQ_SEQ: AtomicU64 = AtomicU64::new(1);

/// Single atomic circuit-breaker state tagged with `config_epoch` and monotonic `last_failure_seq`
/// so stale responses or draft connection tests can never corrupt active production state.
#[derive(Debug, Clone, Default)]
pub struct DashScopeCircuitState {
    pub config_epoch: u64,
    pub last_failure_seq: u64,
    pub last_error: Option<String>,
    pub open_until: Option<Instant>,
}

/// Atomic snapshot captured once per cloud request so config, key, epoch, and sequence match.
#[derive(Debug, Clone)]
pub struct CloudRequestContext {
    pub cfg: DoraVoiceConfig,
    pub api_key: Option<String>,
    pub circuit_open: bool,
    pub last_error: Option<String>,
    pub epoch: u64,
    pub req_seq: u64,
}

impl DashScopeCircuitState {
    pub fn is_open(&self) -> bool {
        self.open_until
            .map(|deadline| Instant::now() < deadline)
            .unwrap_or(false)
    }
}

pub fn next_cloud_req_seq() -> u64 {
    CLOUD_REQ_SEQ.fetch_add(1, Ordering::AcqRel)
}

pub fn snapshot_cloud_request_context(state: &GatewayState) -> CloudRequestContext {
    let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
    let api_key = resolve_dashscope_api_key(state.platform.as_ref());
    let (circuit_open, last_error, epoch) = dashscope_circuit_snapshot(&state.dashscope_circuit);
    CloudRequestContext {
        cfg,
        api_key,
        circuit_open,
        last_error,
        epoch,
        req_seq: next_cloud_req_seq(),
    }
}

pub fn dashscope_circuit_epoch(circuit: &RwLock<DashScopeCircuitState>) -> u64 {
    circuit
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .config_epoch
}

pub fn is_dashscope_circuit_open(circuit: &RwLock<DashScopeCircuitState>) -> bool {
    circuit.read().unwrap_or_else(|e| e.into_inner()).is_open()
}

pub fn dashscope_circuit_snapshot(
    circuit: &RwLock<DashScopeCircuitState>,
) -> (bool, Option<String>, u64) {
    let g = circuit.read().unwrap_or_else(|e| e.into_inner());
    (g.is_open(), g.last_error.clone(), g.config_epoch)
}

pub fn bump_dashscope_config_epoch(state: &GatewayState) {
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
    if let Some(notify) = &state.overlay_notifier {
        notify();
    }
}

pub fn record_dashscope_failure(
    state: &GatewayState,
    expected_epoch: u64,
    req_seq: u64,
    safe_err: String,
) {
    let hard = is_hard_cloud_error(&safe_err);
    let mut changed = false;
    {
        let mut g = state
            .dashscope_circuit
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if g.config_epoch != expected_epoch {
            return;
        }
        if hard {
            g.last_failure_seq = g.last_failure_seq.max(req_seq);
            g.last_error = Some(safe_err);
            g.open_until = Some(Instant::now() + DASHSCOPE_CIRCUIT_COOLDOWN);
            changed = true;
        } else if req_seq >= g.last_failure_seq {
            g.last_error = Some(safe_err);
        }
    }
    if changed {
        if let Some(notify) = &state.overlay_notifier {
            notify();
        }
    }
}

pub fn clear_dashscope_failure(state: &GatewayState, expected_epoch: u64, req_seq: u64) {
    let mut changed = false;
    {
        let mut g = state
            .dashscope_circuit
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if g.config_epoch != expected_epoch || req_seq < g.last_failure_seq {
            return;
        }
        if g.last_error.is_some() || g.open_until.is_some() {
            g.last_error = None;
            g.open_until = None;
            changed = true;
        }
    }
    if changed {
        if let Some(notify) = &state.overlay_notifier {
            notify();
        }
    }
}

#[derive(Debug, Clone)]
pub struct RoutedAsrResult {
    pub text: String,
    pub asr_model: String,
    pub degraded_to_local: bool,
    pub fallback_reason: Option<String>,
}

/// Resolves the DashScope API key strictly from OS Keychain or read-only env vars.
/// Keys are NEVER read from or persisted into `config.json`.
pub fn resolve_dashscope_api_key(platform: &dyn AppAndVault) -> Option<String> {
    if let Ok(Some(val)) = platform.read_secret(DASHSCOPE_KEYCHAIN_KEY) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    for env_name in ["DASHSCOPE_API_KEY", "DORAVOICE_DASHSCOPE_API_KEY"] {
        if let Ok(val) = std::env::var(env_name) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub fn local_engine_display(state: &GatewayState) -> String {
    match state.default_worker_engine {
        WorkerEngineKind::SpeechSwift => {
            if let Some(dir) = &state.local_model_dir {
                let repo = dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Qwen3-ASR");
                format!("{repo} (speech-swift)")
            } else {
                "speech-swift".to_string()
            }
        }
        WorkerEngineKind::SherpaOnnx => "qwen3-asr (sherpa-onnx)".to_string(),
        WorkerEngineKind::Stub => "unavailable".to_string(),
    }
}

pub fn active_model_display(state: &GatewayState) -> String {
    let cfg = state.config.read().unwrap_or_else(|e| e.into_inner());
    match cfg.asr.mode {
        AsrMode::DashscopeQwen31 | AsrMode::Online => cfg
            .asr
            .dashscope_model
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| dv_core::engine::DEFAULT_DASHSCOPE_MODEL.to_string()),
        AsrMode::Mock => "stub".to_string(),
        AsrMode::Qwen3Local | AsrMode::Auto | AsrMode::Sensevoice => local_engine_display(state),
    }
}

pub async fn run_local_worker(
    state: &GatewayState,
    engine_kind: WorkerEngineKind,
    pcm_16k_f32: &[f32],
    hotwords: Vec<String>,
) -> (String, String) {
    if engine_kind == WorkerEngineKind::Stub
        && state.config.read().unwrap_or_else(|e| e.into_inner()).asr.mode != AsrMode::Mock
        && !state.local_asr_ready
    {
        return (String::new(), "unavailable".to_string());
    }
    let supervisor = Arc::clone(&state.supervisor);
    let model_dir_str = state
        .local_model_dir
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned());
    let cpu_only = *state.cpu_only.read().unwrap_or_else(|e| e.into_inner());
    let pcm = pcm_16k_f32.to_vec();

    let worker_res = tokio::task::spawn_blocking(move || {
        supervisor.transcribe(
            engine_kind,
            model_dir_str,
            &pcm,
            16_000,
            Some("zh".to_string()),
            hotwords,
            cpu_only,
        )
    })
    .await;

    match worker_res {
        Ok(Ok(resp)) if resp.ok => (resp.text.unwrap_or_default(), resp.engine_used),
        Ok(Ok(resp)) => (
            String::new(),
            format!(
                "{}:err({})",
                resp.engine_used,
                resp.error.unwrap_or_default()
            ),
        ),
        Ok(Err(err)) => {
            tracing::warn!("worker transcribe failed: {err}");
            (String::new(), "unavailable".to_string())
        }
        Err(err) => {
            tracing::warn!("worker join failed: {err}");
            (String::new(), "unavailable".to_string())
        }
    }
}

/// Routes transcription through either Bailian cloud WebSocket or local isolated `--worker`,
/// with automatic seamless fallback to the local worker if cloud transcription fails.
pub async fn transcribe_routed(
    state: &GatewayState,
    pcm_16k_f32: &[f32],
    hotwords: Vec<String>,
    partial_tx: Option<UnboundedSender<DashScopePartialEvent>>,
) -> RoutedAsrResult {
    let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
    let mode = cfg.asr.mode;

    if matches!(mode, AsrMode::DashscopeQwen31 | AsrMode::Online) {
        let ctx = snapshot_cloud_request_context(state);
        if ctx.circuit_open {
            let reason = ctx
                .last_error
                .or_else(|| Some("dashscope_circuit_open".to_string()));
            let (text, engine_used) = if state.local_asr_ready {
                run_local_worker(state, state.default_worker_engine, pcm_16k_f32, hotwords).await
            } else {
                (String::new(), "unavailable".to_string())
            };
            return RoutedAsrResult {
                text,
                asr_model: engine_used,
                degraded_to_local: state.local_asr_ready,
                fallback_reason: reason,
            };
        }
        match ctx.api_key {
            Some(api_key) => {
                match DashScopeClient::new_for_system_key(
                    ctx.cfg.asr.dashscope_ws_url.as_deref(),
                    ctx.cfg.asr.dashscope_model.as_deref(),
                    api_key.clone(),
                    state.allow_loopback_ws,
                ) {
                    Ok(client) => match client.transcribe_pcm(pcm_16k_f32, partial_tx).await {
                        Ok(out) => {
                            clear_dashscope_failure(state, ctx.epoch, ctx.req_seq);
                            return RoutedAsrResult {
                                text: out.text,
                                asr_model: out.model,
                                degraded_to_local: false,
                                fallback_reason: None,
                            };
                        }
                        Err(err) => {
                            let safe_err = err.sanitized_message(&api_key);
                            tracing::warn!(
                                "DashScope ASR failed ({safe_err}); falling back to local worker"
                            );
                            record_dashscope_failure(state, ctx.epoch, ctx.req_seq, safe_err.clone());
                            let (text, engine_used) = if state.local_asr_ready {
                                run_local_worker(
                                    state,
                                    state.default_worker_engine,
                                    pcm_16k_f32,
                                    hotwords,
                                )
                                .await
                            } else {
                                (String::new(), "unavailable".to_string())
                            };
                            return RoutedAsrResult {
                                text,
                                asr_model: engine_used,
                                degraded_to_local: state.local_asr_ready,
                                fallback_reason: Some(safe_err),
                            };
                        }
                    },
                    Err(err) => {
                        let safe_err = sanitize_secret(&err.to_string(), &api_key);
                        record_dashscope_failure(state, ctx.epoch, ctx.req_seq, safe_err.clone());
                        let (text, engine_used) = if state.local_asr_ready {
                            run_local_worker(
                                state,
                                state.default_worker_engine,
                                pcm_16k_f32,
                                hotwords,
                            )
                            .await
                        } else {
                            (String::new(), "unavailable".to_string())
                        };
                        return RoutedAsrResult {
                            text,
                            asr_model: engine_used,
                            degraded_to_local: state.local_asr_ready,
                            fallback_reason: Some(safe_err),
                        };
                    }
                }
            }
            None => {
                let reason = "missing_dashscope_api_key".to_string();
                record_dashscope_failure(state, ctx.epoch, ctx.req_seq, reason.clone());
                let (text, engine_used) = if state.local_asr_ready {
                    run_local_worker(state, state.default_worker_engine, pcm_16k_f32, hotwords)
                        .await
                } else {
                    (String::new(), "unavailable".to_string())
                };
                return RoutedAsrResult {
                    text,
                    asr_model: engine_used,
                    degraded_to_local: state.local_asr_ready,
                    fallback_reason: Some(reason),
                };
            }
        }
    }

    let engine_kind = if mode == AsrMode::Mock {
        WorkerEngineKind::Stub
    } else {
        state.default_worker_engine
    };
    let (text, asr_model) = run_local_worker(state, engine_kind, pcm_16k_f32, hotwords).await;
    RoutedAsrResult {
        text,
        asr_model,
        degraded_to_local: false,
        fallback_reason: None,
    }
}

