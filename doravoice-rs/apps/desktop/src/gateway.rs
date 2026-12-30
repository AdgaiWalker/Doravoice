use crate::asr_router::{
    active_model_display, clear_dashscope_failure, record_dashscope_failure,
    resolve_dashscope_api_key, transcribe_routed, DASHSCOPE_KEYCHAIN_KEY,
};
use crate::engine_supervisor::EngineSupervisor;
use crate::engines::{DashScopeClient, DashScopePartialEvent, DashScopeStreamSession};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Multipart, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use chrono::Utc;
use dv_core::audio_archive::{
    decode_audio_bytes_to_mono_f32, decode_wav_pcm16, encode_canonical_48k_ogg_opus,
    encode_wav_pcm16, f32_to_i16_pcm, resample_linear_mono, validate_playable_ogg_opus,
    CANONICAL_ARCHIVE_BITRATE_BPS,
};
use dv_core::config::{AsrMode, DoraVoiceConfig};
use dv_core::events::{
    append_speech_event, is_blacklisted_app, redact_sensitive_text, redact_utterance_for_output,
};
use dv_core::memory::{ExactRule, MemoryStore, PendingSuggestion};
use dv_core::paths::{write_atomic_private, DoraVoicePaths};
use dv_core::protocol::WorkerEngineKind;
use dv_core::storage::{
    DerivedTranscriptPatch, ExportFormat, ExportOptions, SearchOptions, SqliteStorageEngine,
    StorageEngine, WindowOptions,
};
use dv_core::styles::{
    clean_with_style, is_terminal_app_id, style_for_app_id, PunctuationMode, StyleMode,
    StyleOptions,
};
use dv_core::utterance::{
    AudioTier, DoraVoiceUtterance, UtteranceAudioMeta, UtteranceCounts, UtteranceCues,
    UtteranceDerivation, UtteranceDevice, UtteranceDeviceKind, UtteranceOutputAction,
    UtteranceScene, UtteranceSceneState, UtteranceSegment, DORAVOICE_UTTERANCE_SCHEMA,
};
use dv_os::AppAndVault;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub const DORAVOICE_GATEWAY_VERSION: &str = "0.1.0";
pub const DEFAULT_DEV_GATEWAY_ADDR: &str = "127.0.0.1:47821";
const WS_BEARER_SUBPROTOCOL_PREFIX: &str = "doravoice.bearer.";

static UTT_SEQ: AtomicU64 = AtomicU64::new(1);

pub struct GatewayState {
    pub paths: DoraVoicePaths,
    pub storage: Arc<SqliteStorageEngine>,
    pub config: Arc<RwLock<DoraVoiceConfig>>,
    pub config_write_lock: Arc<Mutex<()>>,
    pub memory: Arc<RwLock<MemoryStore>>,
    pub memory_write_lock: Arc<Mutex<()>>,
    pub supervisor: Arc<EngineSupervisor>,
    pub platform: Arc<dyn AppAndVault>,
    pub token: String,
    pub web_dist_dir: Option<PathBuf>,
    pub default_worker_engine: WorkerEngineKind,
    pub local_model_dir: Option<PathBuf>,
    pub local_binary_ready: bool,
    pub local_asr_ready: bool,
    pub allow_loopback_ws: bool,
    pub dashscope_circuit: Arc<RwLock<crate::asr_router::DashScopeCircuitState>>,
    pub overlay_notifier: Option<Arc<dyn Fn() + Send + Sync>>,
    pub utterance_settled_notifier: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    pub audio_cues: Option<Arc<crate::audio_cues::AudioCuePlayer>>,
    pub tray_sound_sync: Option<Arc<dyn Fn(bool) + Send + Sync>>,
    pub cpu_only: Arc<RwLock<bool>>,
    pub skill_report: Arc<RwLock<Option<dv_core::SkillSyncReport>>>,
    pub ws_semaphore: Arc<tokio::sync::Semaphore>,
}

/// Resolves a safe home directory for auto-registering Agent Skills.
/// Returns `None` when running with an isolated `DORAVOICE_HOME` (unless `DORAVOICE_SKILL_HOME`
/// is explicitly provided) so dev/test runs never touch live user skill files.
pub fn resolve_safe_skill_home(paths: &DoraVoicePaths) -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("DORAVOICE_SKILL_HOME") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    let real_home = dv_core::real_user_home_dir()?;
    if let Ok(custom_dv_home) = std::env::var("DORAVOICE_HOME") {
        let trimmed = custom_dv_home.trim();
        if !trimmed.is_empty() {
            let live_dv = real_home.join(".doravoice");
            let cand = std::fs::canonicalize(&paths.home_dir)
                .unwrap_or_else(|_| paths.home_dir.clone());
            let live = std::fs::canonicalize(&live_dv).unwrap_or(live_dv);
            if cand != live {
                return None;
            }
        }
    }
    Some(real_home)
}

impl GatewayState {
    pub fn load_memory_from_disk(paths: &DoraVoicePaths) -> MemoryStore {
        let mem_path = paths.memory_path();
        if mem_path.exists() {
            if let Ok(raw) = fs::read_to_string(&mem_path) {
                return MemoryStore::parse_markdown(&raw);
            }
        }
        MemoryStore::default_demo_memory()
    }
}

pub struct GatewayHandle {
    pub addr: SocketAddr,
    pub base_url: String,
    pub ws_url: String,
    pub token: String,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl GatewayHandle {
    pub async fn close(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for GatewayHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

pub fn generate_session_token() -> String {
    let mut bytes = [0u8; 24];
    if getrandom::fill(&mut bytes).is_err() {
        let now = Utc::now().timestamp_nanos_opt().unwrap_or(0) as u64;
        for (idx, b) in bytes.iter_mut().enumerate() {
            *b = ((now >> ((idx % 8) * 8)) as u8) ^ ((idx as u8).wrapping_mul(37));
        }
    }
    hex::encode(bytes)
}

pub fn generate_utterance_id() -> String {
    let mut rnd = [0u8; 6];
    let _ = getrandom::fill(&mut rnd);
    let seq = UTT_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("utt_{}{:04x}", hex::encode(rnd), seq & 0xffff)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let max_len = ab.len().max(bb.len());
    let mut diff = ab.len() ^ bb.len();
    for i in 0..max_len {
        let x = ab.get(i).copied().unwrap_or(0);
        let y = bb.get(i).copied().unwrap_or(0);
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

fn extract_bearer(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let mut parts = raw.splitn(2, ' ');
    let scheme = parts.next()?.trim();
    let token = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() {
        Some(token.to_string())
    } else {
        None
    }
}

fn extract_token_from_query(uri: &axum::http::Uri) -> Option<String> {
    let query = uri.query()?;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "token" && !v.trim().is_empty() {
                return Some(url_decode_simple(v.trim()));
            }
        }
    }
    None
}

fn url_decode_simple(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn api_auth_middleware(
    State(state): State<Arc<GatewayState>>,
    req: Request,
    next: Next,
) -> Response {
    let supplied = extract_bearer(req.headers())
        .or_else(|| extract_token_from_query(req.uri()))
        .unwrap_or_default();
    if !constant_time_eq(&supplied, &state.token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "unauthorized" })),
        )
            .into_response();
    }
    next.run(req).await
}

fn is_allowed_cors_origin(origin: &str) -> bool {
    let lower = origin.trim().to_ascii_lowercase();
    if lower == "tauri://localhost" || lower == "https://tauri.localhost" {
        return true;
    }
    let Some((scheme, rest)) = lower.split_once("://") else {
        return false;
    };
    let host = rest
        .split('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    let is_local = host == "localhost" || host == "127.0.0.1" || rest.starts_with("[::1]");
    let is_tailscale = scheme == "https" && host.ends_with(".ts.net");
    (matches!(scheme, "http" | "https") && is_local) || is_tailscale
}

async fn cors_middleware(req: Request, next: Next) -> Response {
    let req_origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(ToString::to_string);
    if req.method() == axum::http::Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        apply_cors_headers(resp.headers_mut(), req_origin.as_deref());
        return resp;
    }
    let mut resp = next.run(req).await;
    apply_cors_headers(resp.headers_mut(), req_origin.as_deref());
    resp
}

fn apply_cors_headers(headers: &mut HeaderMap, req_origin: Option<&str>) {
    if let Some(origin) = req_origin {
        if is_allowed_cors_origin(origin) {
            if let Ok(val) = HeaderValue::from_str(origin) {
                headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
                headers.insert(header::VARY, HeaderValue::from_static("Origin"));
            }
        }
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "Authorization, Content-Type, Idempotency-Key, X-Recorded-At, X-Recorded-End, X-Device-Kind, X-Device-Model, X-Audio-Format, X-Sample-Rate, X-Capture-Profile",
        ),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, DELETE, OPTIONS"),
    );
}

pub fn build_router(state: Arc<GatewayState>) -> Router {
    let api_routes = Router::new()
        .route("/stats", get(handle_stats))
        .route("/latest", get(handle_latest))
        .route("/search", get(handle_search))
        .route("/window", get(handle_window))
        .route("/lexicon", get(handle_lexicon))
        .route("/export", get(handle_export))
        .route("/ingest", post(handle_ingest))
        .route("/audio/{id}", get(handle_get_audio))
        .route("/audio/{id}/upgrade", post(handle_upgrade_audio))
        .route("/reprocess/{id}", post(handle_reprocess))
        .route(
            "/settings/asr",
            get(handle_get_asr_settings).post(handle_post_asr_settings),
        )
        .route("/settings/asr/test", post(handle_test_asr_connection))
        .route(
            "/settings/styles",
            get(handle_get_style_settings).post(handle_post_style_settings),
        )
        .route("/memory", get(handle_get_memory).put(handle_put_memory))
        .route("/memory/rules", post(handle_upsert_memory_rule))
        .route("/memory/rules/delete", post(handle_delete_memory_rule))
        .route("/memory/suggestions", post(handle_add_memory_suggestion))
        .route(
            "/memory/suggestions/{id}/approve",
            post(handle_approve_suggestion),
        )
        .route(
            "/memory/suggestions/{id}/dismiss",
            post(handle_dismiss_suggestion),
        )
        .route("/skills/status", get(handle_skills_status))
        .route("/skills/sync", post(handle_skills_sync))
        .route(
            "/settings/ui",
            get(handle_get_ui_settings).post(handle_post_ui_settings),
        )
        .route("/ux/episode", post(handle_post_ux_episode))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            api_auth_middleware,
        ));

    Router::new()
        .route("/healthz", get(handle_health))
        .route("/health", get(handle_health))
        .route("/ws", get(handle_ws_upgrade))
        .nest("/api/v1", api_routes)
        .fallback(handle_static_fallback)
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .layer(middleware::from_fn(cors_middleware))
        .with_state(state)
}

pub async fn start_gateway(
    bind_addr: SocketAddr,
    state: Arc<GatewayState>,
) -> Result<GatewayHandle, std::io::Error> {
    let listener = TcpListener::bind(bind_addr).await?;
    let actual_addr = listener.local_addr()?;
    let base_url = format!("http://{actual_addr}");
    let ws_url = format!("ws://{actual_addr}/ws");
    let token = state.token.clone();

    let router = build_router(state);
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let task = tokio::spawn(async move {
        let server = axum::serve(listener, router).with_graceful_shutdown(async {
            let _ = shutdown_rx.await;
        });
        if let Err(err) = server.await {
            tracing::error!("embedded axum gateway error: {err}");
        }
    });

    Ok(GatewayHandle {
        addr: actual_addr,
        base_url,
        ws_url,
        token,
        shutdown_tx: Some(shutdown_tx),
        task: Some(task),
    })
}

fn redact_utterance(utt: DoraVoiceUtterance, include_verbatim: bool) -> DoraVoiceUtterance {
    redact_utterance_for_output(utt, include_verbatim)
}

fn asr_mode_str(mode: AsrMode) -> &'static str {
    match mode {
        AsrMode::Auto => "auto",
        AsrMode::Online => "online",
        AsrMode::Sensevoice => "sensevoice",
        AsrMode::Mock => "mock",
        AsrMode::Qwen3Local => "qwen3_local",
        AsrMode::DashscopeQwen31 => "dashscope_qwen31",
    }
}

async fn handle_health(State(state): State<Arc<GatewayState>>) -> Json<Value> {
    let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
    let (sup_running, _, _) = state.supervisor.status_fast();
    let active_model = active_model_display(&state);
    let qwen_ready = state.local_asr_ready;
    let dash_ready = resolve_dashscope_api_key(state.platform.as_ref()).is_some();
    let (circuit_open, _, _) =
        crate::asr_router::dashscope_circuit_snapshot(&state.dashscope_circuit);
    let configured_mode = asr_mode_str(cfg.asr.mode);
    let effective_mode = if matches!(cfg.asr.mode, AsrMode::DashscopeQwen31 | AsrMode::Online)
        && circuit_open
    {
        if qwen_ready {
            "qwen3_local"
        } else {
            "offline"
        }
    } else {
        configured_mode
    };
    Json(json!({
        "ok": true,
        "version": DORAVOICE_GATEWAY_VERSION,
        "asr_ready": qwen_ready || dash_ready || sup_running || cfg.asr.mode == AsrMode::Mock,
        "asr_model": active_model,
        "asr_active_mode": configured_mode,
        "effective_mode": effective_mode,
        "dashscope_circuit_open": circuit_open,
        "llm_configured": cfg.llm.base_url.is_some(),
    }))
}

async fn handle_stats(State(state): State<Arc<GatewayState>>) -> Response {
    match state.storage.get_stats() {
        Ok(stats) => Json(json!({ "ok": true, "stats": stats })).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct LatestQuery {
    count: Option<usize>,
    verbatim: Option<String>,
}

async fn handle_latest(
    State(state): State<Arc<GatewayState>>,
    Query(q): Query<LatestQuery>,
) -> Response {
    let count = q.count.unwrap_or(10).clamp(1, 500);
    let include_verbatim = matches!(q.verbatim.as_deref(), Some("1" | "true"));
    match state.storage.get_latest(count) {
        Ok(items) => {
            let utterances: Vec<DoraVoiceUtterance> = items
                .into_iter()
                .map(|u| redact_utterance(u, include_verbatim))
                .collect();
            Json(json!({
                "ok": true,
                "count": utterances.len(),
                "utterances": utterances,
            }))
            .into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct SearchQueryParams {
    q: Option<String>,
    query: Option<String>,
    since: Option<String>,
    device: Option<UtteranceDeviceKind>,
    app: Option<String>,
    limit: Option<usize>,
    verbatim: Option<String>,
}

async fn handle_search(
    State(state): State<Arc<GatewayState>>,
    Query(params): Query<SearchQueryParams>,
) -> Response {
    let raw_query = params
        .q
        .or(params.query)
        .unwrap_or_default()
        .trim()
        .to_string();
    if raw_query.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "missing_query" })),
        )
            .into_response();
    }

    let include_verbatim = matches!(params.verbatim.as_deref(), Some("1" | "true"));
    let (redacted_q, q_redactions) = redact_sensitive_text(&raw_query);
    if q_redactions > 0 {
        return Json(json!({
            "ok": true,
            "query": redacted_q,
            "count": 0,
            "utterances": Vec::<DoraVoiceUtterance>::new(),
        }))
        .into_response();
    }

    let opts = SearchOptions {
        query: raw_query,
        since: params.since,
        device: params.device,
        app_id: params.app,
        limit: Some(params.limit.unwrap_or(20).clamp(1, 500)),
    };

    match state.storage.search(&opts) {
        Ok(items) => {
            let utterances: Vec<DoraVoiceUtterance> = items
                .into_iter()
                .map(|u| redact_utterance(u, include_verbatim))
                .collect();
            Json(json!({
                "ok": true,
                "query": redacted_q,
                "count": utterances.len(),
                "utterances": utterances,
            }))
            .into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct WindowQueryParams {
    around: Option<String>,
    radius: Option<i64>,
    from: Option<String>,
    to: Option<String>,
    limit: Option<usize>,
    verbatim: Option<String>,
}

async fn handle_window(
    State(state): State<Arc<GatewayState>>,
    Query(params): Query<WindowQueryParams>,
) -> Response {
    let include_verbatim = matches!(params.verbatim.as_deref(), Some("1" | "true"));
    let opts = WindowOptions {
        around: params.around,
        radius_seconds: Some(params.radius.unwrap_or(30).max(0)),
        from: params.from,
        to: params.to,
        limit: Some(params.limit.unwrap_or(50).clamp(1, 1000)),
    };
    match state.storage.window(&opts) {
        Ok(items) => {
            let utterances: Vec<DoraVoiceUtterance> = items
                .into_iter()
                .map(|u| redact_utterance(u, include_verbatim))
                .collect();
            Json(json!({
                "ok": true,
                "count": utterances.len(),
                "utterances": utterances,
            }))
            .into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct LexiconQueryParams {
    top: Option<usize>,
}

async fn handle_lexicon(
    State(state): State<Arc<GatewayState>>,
    Query(params): Query<LexiconQueryParams>,
) -> Response {
    let top = params.top.unwrap_or(50).clamp(1, 1000);
    match state.storage.get_lexicon() {
        Ok(lex) => {
            let total = lex.entries.len();
            let mut entries: Vec<_> = lex.entries.into_values().collect();
            entries.sort_by(|a, b| b.freq.cmp(&a.freq).then_with(|| a.term.cmp(&b.term)));
            entries.truncate(top);
            Json(json!({
                "ok": true,
                "total": total,
                "entries": entries,
            }))
            .into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct ExportQueryParams {
    format: Option<String>,
    since: Option<String>,
    from: Option<String>,
    to: Option<String>,
    device: Option<UtteranceDeviceKind>,
    app: Option<String>,
    query: Option<String>,
}

async fn handle_export(
    State(state): State<Arc<GatewayState>>,
    Query(params): Query<ExportQueryParams>,
) -> Response {
    let fmt_str = params.format.as_deref().unwrap_or("md");
    let (format, content_type) = match fmt_str {
        "md" => (ExportFormat::Md, "text/markdown; charset=utf-8"),
        "jsonl" => (ExportFormat::Jsonl, "application/x-ndjson; charset=utf-8"),
        "csv" => (ExportFormat::Csv, "text/csv; charset=utf-8"),
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": "invalid_format" })),
            )
                .into_response();
        }
    };

    match state.storage.export_utterances(&ExportOptions {
        format,
        since: params.since,
        from: params.from,
        to: params.to,
        device: params.device,
        app_id: params.app,
        query: params.query,
        out_path: None,
    }) {
        Ok(body) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, content_type)],
            body,
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IngestFormat {
    OggOpus,
    WebmOpus,
    Wav,
    PcmS16Le,
    M4a,
    Mp4,
}

fn parse_ingest_format(raw: &str) -> Option<IngestFormat> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if s == "ogg_opus" || s == "ogg" || s.contains("ogg") {
        Some(IngestFormat::OggOpus)
    } else if s == "webm_opus" || s == "webm" || s.contains("webm") {
        Some(IngestFormat::WebmOpus)
    } else if s == "pcm_s16le" || s == "pcm" || s.contains("pcm") {
        Some(IngestFormat::PcmS16Le)
    } else if s == "wav" || s == "wave" || s.contains("wav") {
        Some(IngestFormat::Wav)
    } else if s == "m4a" || s.contains("m4a") || s.contains("aac") {
        Some(IngestFormat::M4a)
    } else if s == "mp4" || s.contains("mp4") {
        Some(IngestFormat::Mp4)
    } else {
        None
    }
}

fn parse_device_kind(s: &str) -> UtteranceDeviceKind {
    match s.trim() {
        "desktop_mac" => UtteranceDeviceKind::DesktopMac,
        "desktop_win" => UtteranceDeviceKind::DesktopWin,
        "desktop_linux" => UtteranceDeviceKind::DesktopLinux,
        "desktop_web" => UtteranceDeviceKind::DesktopWeb,
        "mobile_web" => UtteranceDeviceKind::MobileWeb,
        _ => UtteranceDeviceKind::ExternalIngest,
    }
}

fn parse_output_action(s: &str) -> UtteranceOutputAction {
    match s.trim() {
        "pasted" => UtteranceOutputAction::Pasted,
        "silent_archive" => UtteranceOutputAction::SilentArchive,
        "fallback_toast" => UtteranceOutputAction::FallbackToast,
        "archived_web" => UtteranceOutputAction::ArchivedWeb,
        _ => UtteranceOutputAction::Ingested,
    }
}

async fn handle_ingest(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    request: axum::extract::Request,
) -> Response {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let header_str = |name: &str| -> Option<String> {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };

    let mut client_utterance_id = header_str("idempotency-key").unwrap_or_default();
    let mut t_start = header_str("x-recorded-at").unwrap_or_default();
    let mut t_end = header_str("x-recorded-end").unwrap_or_default();
    let mut device = UtteranceDevice {
        kind: header_str("x-device-kind")
            .map(|s| parse_device_kind(&s))
            .unwrap_or(UtteranceDeviceKind::ExternalIngest),
        model: header_str("x-device-model").unwrap_or_else(|| "External Ingest".to_string()),
        device_id: None,
    };
    let mut scene = UtteranceScene {
        state: UtteranceSceneState::Headless,
        app_id: String::new(),
        app_name: String::new(),
        window_title: String::new(),
    };
    let mut output_action: Option<UtteranceOutputAction> = None;
    let mut style_override: Option<StyleMode> = None;
    let mut explicit_format: Option<String> = header_str("x-audio-format");
    let mut sample_rate: u32 = header_str("x-sample-rate")
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(16_000);
    let mut is_secure_input = false;
    let mut audio_bytes: Vec<u8> = Vec::new();

    if content_type.contains("multipart/form-data") {
        let Ok(mut mp) = <Multipart as axum::extract::FromRequest<_>>::from_request(request, &state).await else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": "invalid_multipart" })),
            )
                .into_response();
        };
        while let Ok(Some(field)) = mp.next_field().await {
            let name = field.name().unwrap_or("").to_string();
            let filename = field.file_name().map(|s| s.to_ascii_lowercase());
            let field_ct = field.content_type().map(|s| s.to_ascii_lowercase());
            if name == "audio" || name == "file" {
                if explicit_format.is_none() {
                    if let Some(fname) = &filename {
                        if fname.ends_with(".opus") || fname.ends_with(".ogg") {
                            explicit_format = Some("ogg_opus".to_string());
                        } else if fname.ends_with(".wav") {
                            explicit_format = Some("wav".to_string());
                        } else if fname.ends_with(".m4a") {
                            explicit_format = Some("m4a".to_string());
                        } else if fname.ends_with(".mp4") {
                            explicit_format = Some("mp4".to_string());
                        } else if fname.ends_with(".webm") {
                            explicit_format = Some("webm_opus".to_string());
                        }
                    } else if let Some(ct) = &field_ct {
                        explicit_format = Some(ct.clone());
                    }
                }
                if let Ok(b) = field.bytes().await {
                    audio_bytes = b.to_vec();
                }
            } else if let Ok(txt) = field.text().await {
                let t = txt.trim();
                match name.as_str() {
                    "client_utterance_id" if !t.is_empty() => client_utterance_id = t.to_string(),
                    "t_start" if !t.is_empty() => t_start = t.to_string(),
                    "t_end" if !t.is_empty() => t_end = t.to_string(),
                    "device_kind" if !t.is_empty() => device.kind = parse_device_kind(t),
                    "device_model" if !t.is_empty() => device.model = t.to_string(),
                    "device" if !t.is_empty() => {
                        if let Ok(d) = serde_json::from_str::<UtteranceDevice>(t) {
                            device = d;
                        }
                    }
                    "scene" if !t.is_empty() => {
                        if let Ok(v) = serde_json::from_str::<Value>(t) {
                            apply_partial_scene(&mut scene, &v);
                        }
                    }
                    "output_action" if !t.is_empty() => {
                        output_action = Some(parse_output_action(t));
                    }
                    "audio_format" if !t.is_empty() => explicit_format = Some(t.to_string()),
                    "sample_rate" if !t.is_empty() => {
                        if let Ok(sr) = t.parse::<u32>() {
                            sample_rate = sr;
                        }
                    }
                    "is_secure_input" => {
                        is_secure_input = t == "true" || t == "1";
                    }
                    _ => {}
                }
            }
        }
    } else if content_type.contains("application/json") {
        let Ok(body) = <Bytes as axum::extract::FromRequest<_>>::from_request(request, &state).await else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": "invalid_body" })),
            )
                .into_response();
        };
        let Ok(val) = serde_json::from_slice::<Value>(&body) else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": "invalid_json" })),
            )
                .into_response();
        };
        if let Some(s) = val
            .get("client_utterance_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            client_utterance_id = s.to_string();
        }
        if let Some(s) = val
            .get("t_start")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            t_start = s.to_string();
        }
        if let Some(s) = val
            .get("t_end")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            t_end = s.to_string();
        }
        if let Some(d) = val.get("device") {
            if let Ok(parsed) = serde_json::from_value::<UtteranceDevice>(d.clone()) {
                device = parsed;
            }
        }
        if let Some(sc) = val.get("scene") {
            apply_partial_scene(&mut scene, sc);
        }
        if let Some(s) = val.get("output_action").and_then(Value::as_str) {
            output_action = Some(parse_output_action(s));
        }
        if let Some(sm) = val.get("style_mode") {
            if let Ok(parsed) = serde_json::from_value::<StyleMode>(sm.clone()) {
                style_override = Some(parsed);
            }
        }
        if let Some(s) = val
            .get("audio_format")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            explicit_format = Some(s.to_string());
        }
        if let Some(sr) = val.get("sample_rate").and_then(Value::as_u64) {
            sample_rate = sr as u32;
        }
        if let Some(sec) = val.get("is_secure_input").and_then(Value::as_bool) {
            is_secure_input = sec;
        }
        if let Some(b64) = val
            .get("audio_base64")
            .or_else(|| val.get("pcm_base64"))
            .and_then(Value::as_str)
        {
            if let Ok(decoded) = BASE64.decode(b64.trim()) {
                audio_bytes = decoded;
            }
        } else if let Some(arr) = val.get("audio_bytes").and_then(Value::as_array) {
            audio_bytes = arr
                .iter()
                .filter_map(|v| v.as_u64().map(|n| n as u8))
                .collect();
        }
    } else {
        let Ok(body) = <Bytes as axum::extract::FromRequest<_>>::from_request(request, &state).await else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": "invalid_body" })),
            )
                .into_response();
        };
        audio_bytes = body.to_vec();
        if explicit_format.is_none() && !content_type.is_empty() {
            explicit_format = Some(content_type.clone());
        }
    }

    if is_secure_input || is_blacklisted_app(&scene.app_id, &scene.app_name) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "ok": false, "error": "blocked_by_privacy_policy" })),
        )
            .into_response();
    }

    if audio_bytes.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "empty_audio_payload" })),
        )
            .into_response();
    }

    let format_raw = explicit_format.as_deref().unwrap_or("wav");
    let Some(format) = parse_ingest_format(format_raw) else {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({
                "ok": false,
                "error": "unsupported_audio_format",
                "message": format!("Unsupported audio format: {format_raw}"),
            })),
        )
            .into_response();
    };

    if matches!(format, IngestFormat::WebmOpus) {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({
                "ok": false,
                "error": "unsupported_audio_format",
                "message": "webm_opus requires Stage 2 media container demuxer",
            })),
        )
            .into_response();
    }

    let now = Utc::now();
    let final_start = if t_start.is_empty() {
        now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    } else if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&t_start) {
        dt.with_timezone(&Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    } else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "invalid_timestamp" })),
        )
            .into_response();
    };

    let (pcm_16k_f32, ogg_bytes_opt, ingest_profile, duration_ms): (
        Vec<f32>,
        Option<Vec<u8>>,
        Option<dv_core::audio_archive::CaptureProfile>,
        u64,
    ) = match format {
        IngestFormat::OggOpus => match validate_playable_ogg_opus(&audio_bytes) {
            Ok((info, dec)) => {
                let resampled = resample_linear_mono(&dec.mono_f32, dec.sample_rate, 16_000);
                let dur_ms = (resampled.len() as u64 * 1000) / 16_000;
                let archive_ogg = if info.channels == 1 && info.input_sample_rate == 48_000 {
                    audio_bytes
                } else {
                    match encode_canonical_48k_ogg_opus(&dec.mono_f32, dec.sample_rate) {
                        Ok(b) => b,
                        Err(err) => {
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(json!({
                                    "ok": false,
                                    "error": "invalid_audio_payload",
                                    "message": err.to_string(),
                                })),
                            )
                                .into_response();
                        }
                    }
                };
                let prof = dv_core::audio_archive::CaptureProfile {
                    sample_rate: 48_000,
                    bitrate: CANONICAL_ARCHIVE_BITRATE_BPS,
                    source_sample_rate: Some(info.input_sample_rate),
                    ..Default::default()
                };
                (resampled, Some(archive_ogg), Some(prof), dur_ms.max(100))
            }
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "ok": false,
                        "error": "invalid_audio_payload",
                        "message": err.to_string(),
                    })),
                )
                    .into_response();
            }
        },
        IngestFormat::Wav => match decode_wav_pcm16(&audio_bytes) {
            Ok((samples, sr, ch)) => {
                let ch_usize = usize::from(ch.max(1));
                let mono: Vec<f32> = samples
                    .chunks_exact(ch_usize)
                    .map(|frame| {
                        let sum: f32 = frame.iter().map(|&s| f32::from(s) / 32768.0).sum();
                        sum / (ch_usize as f32)
                    })
                    .collect();
                let resampled = resample_linear_mono(&mono, sr, 16_000);
                let dur_ms = (resampled.len() as u64 * 1000) / 16_000;
                let ogg = match encode_canonical_48k_ogg_opus(&mono, sr) {
                    Ok(b) => Some(b),
                    Err(err) => {
                        tracing::error!("ingest wav archive encode failed: {err}");
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({
                                "ok": false,
                                "error": "audio_archive_encode_failed",
                                "message": err.to_string(),
                            })),
                        )
                            .into_response();
                    }
                };
                let prof = Some(dv_core::audio_archive::CaptureProfile {
                    sample_rate: 48_000,
                    bitrate: CANONICAL_ARCHIVE_BITRATE_BPS,
                    source_sample_rate: Some(sr),
                    ..Default::default()
                });
                (resampled, ogg, prof, dur_ms)
            }
            Err(_) => match decode_audio_bytes_to_mono_f32(&audio_bytes, Some("wav")) {
                Ok(dec) => {
                    let resampled = resample_linear_mono(&dec.mono_f32, dec.sample_rate, 16_000);
                    let dur_ms = (resampled.len() as u64 * 1000) / 16_000;
                    let ogg = match encode_canonical_48k_ogg_opus(&dec.mono_f32, dec.sample_rate) {
                        Ok(b) => Some(b),
                        Err(err) => {
                            tracing::error!("ingest wav fallback archive encode failed: {err}");
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(json!({
                                    "ok": false,
                                    "error": "audio_archive_encode_failed",
                                    "message": err.to_string(),
                                })),
                            )
                                .into_response();
                        }
                    };
                    let prof = Some(dv_core::audio_archive::CaptureProfile {
                        sample_rate: 48_000,
                        bitrate: CANONICAL_ARCHIVE_BITRATE_BPS,
                        source_sample_rate: Some(dec.sample_rate),
                        ..Default::default()
                    });
                    (resampled, ogg, prof, dur_ms)
                }
                Err(err) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "ok": false,
                            "error": "invalid_audio_payload",
                            "message": err.to_string(),
                        })),
                    )
                        .into_response();
                }
            },
        },
        IngestFormat::PcmS16Le => {
            if audio_bytes.len() < 2 {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": "invalid_audio_payload" })),
                )
                    .into_response();
            }
            let sr = sample_rate.max(8000);
            let mono: Vec<f32> = audio_bytes
                .chunks_exact(2)
                .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
                .collect();
            let resampled = resample_linear_mono(&mono, sr, 16_000);
            let dur_ms = (resampled.len() as u64 * 1000) / 16_000;
            let ogg = match encode_canonical_48k_ogg_opus(&mono, sr) {
                Ok(b) => Some(b),
                Err(err) => {
                    tracing::error!("ingest pcm_s16le archive encode failed: {err}");
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({
                            "ok": false,
                            "error": "audio_archive_encode_failed",
                            "message": err.to_string(),
                        })),
                    )
                        .into_response();
                }
            };
            let prof = Some(dv_core::audio_archive::CaptureProfile {
                sample_rate: 48_000,
                bitrate: CANONICAL_ARCHIVE_BITRATE_BPS,
                source_sample_rate: Some(sr),
                ..Default::default()
            });
            (resampled, ogg, prof, dur_ms)
        }
        IngestFormat::M4a | IngestFormat::Mp4 => {
            let ext = if format == IngestFormat::M4a { "m4a" } else { "mp4" };
            match decode_audio_bytes_to_mono_f32(&audio_bytes, Some(ext)) {
                Ok(dec) => {
                    let resampled = resample_linear_mono(&dec.mono_f32, dec.sample_rate, 16_000);
                    let dur_ms = (resampled.len() as u64 * 1000) / 16_000;
                    let ogg = match encode_canonical_48k_ogg_opus(&dec.mono_f32, dec.sample_rate) {
                        Ok(b) => Some(b),
                        Err(err) => {
                            tracing::error!("ingest {ext} archive encode failed: {err}");
                            return (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(json!({
                                    "ok": false,
                                    "error": "audio_archive_encode_failed",
                                    "message": err.to_string(),
                                })),
                            )
                                .into_response();
                        }
                    };
                    let prof = Some(dv_core::audio_archive::CaptureProfile {
                        sample_rate: 48_000,
                        bitrate: CANONICAL_ARCHIVE_BITRATE_BPS,
                        source_sample_rate: Some(dec.sample_rate),
                        ..Default::default()
                    });
                    (resampled, ogg, prof, dur_ms)
                }
                Err(err) => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "ok": false,
                            "error": "invalid_audio_payload",
                            "message": err.to_string(),
                        })),
                    )
                        .into_response();
                }
            }
        }
        IngestFormat::WebmOpus => unreachable!(),
    };

    let final_end = if !t_end.is_empty() {
        match chrono::DateTime::parse_from_rfc3339(&t_end) {
            Ok(dt) => dt
                .with_timezone(&Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": "invalid_timestamp" })),
                )
                    .into_response();
            }
        }
    } else {
        let start_dt = chrono::DateTime::parse_from_rfc3339(&final_start)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or(now);
        (start_dt + chrono::Duration::milliseconds(duration_ms as i64))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };

    let mem_snapshot = state.memory.read().unwrap_or_else(|e| e.into_inner()).clone();
    let cfg_snapshot = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
    let hotwords = mem_snapshot.top_hotwords(32);

    let routed = transcribe_routed(&state, &pcm_16k_f32, hotwords, None).await;
    let verbatim_raw = routed.text;
    let asr_model_used = routed.asr_model;

    let style_mode = style_override
        .or_else(|| cfg_snapshot.styles.app_overrides.get(&scene.app_id).copied())
        .unwrap_or_else(|| {
            if !scene.app_id.is_empty() {
                style_for_app_id(&scene.app_id)
            } else {
                cfg_snapshot.styles.default_mode
            }
        });

    let clean_res = clean_with_style(
        &verbatim_raw,
        style_mode,
        &mem_snapshot,
        &StyleOptions {
            simplified_chinese: cfg_snapshot.memory.simplified_chinese,
            is_terminal: is_terminal_app_id(&scene.app_id),
            punctuation_mode: cfg_snapshot.styles.punctuation_mode,
        },
    );

    let default_action = match device.kind {
        UtteranceDeviceKind::MobileWeb | UtteranceDeviceKind::DesktopWeb => {
            UtteranceOutputAction::ArchivedWeb
        }
        _ => UtteranceOutputAction::Ingested,
    };

    let utt_id = generate_utterance_id();
    let ingested_at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let segments = if verbatim_raw.is_empty() {
        Vec::new()
    } else {
        vec![UtteranceSegment {
            t0_ms: 0,
            t1_ms: duration_ms,
            t_abs_start: final_start.clone(),
            t_abs_end: final_end.clone(),
            raw: verbatim_raw.clone(),
            clean: clean_res.text.clone(),
        }]
    };

    let utterance = DoraVoiceUtterance {
        schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
        id: utt_id,
        t_start: final_start,
        t_end: final_end,
        ingested_at: ingested_at.clone(),
        duration_ms,
        device,
        output_action: output_action.unwrap_or(default_action),
        scene,
        verbatim_raw: verbatim_raw.clone(),
        clean_text: clean_res.text.clone(),
        removed_fillers: clean_res.removed_fillers,
        cues: UtteranceCues::default(),
        segments,
        counts: UtteranceCounts {
            verbatim_chars: verbatim_raw.chars().count(),
            clean_chars: clean_res.text.chars().count(),
        },
        audio: UtteranceAudioMeta {
            tier: AudioTier::None,
            local_rel_path: None,
            sha256: String::new(),
            bytes: 0,
            github_release_tag: None,
            github_asset_id: None,
            capture_profile: ingest_profile,
            is_preview_audio: false,
        },
        derivation: Some(UtteranceDerivation {
            asr_model: asr_model_used,
            refine_model: "deterministic".to_string(),
            derived_at: ingested_at,
            revision: 1,
        }),
        redacted_count: 0,
        style_mode: Some(style_mode),
        memory_replacements: clean_res.memory_replacements,
    };

    let cid = if client_utterance_id.is_empty() {
        None
    } else {
        Some(client_utterance_id.as_str())
    };
    match state
        .storage
        .insert_utterance(utterance, ogg_bytes_opt.as_deref(), cid)
    {
        Ok(outcome) => {
            if !outcome.inserted {
                return (
                    StatusCode::OK,
                    Json(json!({
                        "ok": true,
                        "deduplicated": true,
                        "utterance": redact_utterance(outcome.utterance, false),
                    })),
                )
                    .into_response();
            }
            if !outcome.utterance.clean_text.is_empty() {
                let _ = state
                    .storage
                    .record_lexicon_terms(&outcome.utterance.clean_text);
            }
            let _ = append_speech_event(&state.paths, &outcome.utterance);
            (
                StatusCode::CREATED,
                Json(json!({
                    "ok": true,
                    "deduplicated": false,
                    "utterance": redact_utterance(outcome.utterance, false),
                })),
            )
                .into_response()
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

fn apply_partial_scene(scene: &mut UtteranceScene, val: &Value) {
    if let Some(st) = val.get("state").and_then(Value::as_str) {
        scene.state = match st {
            "active_window" => UtteranceSceneState::ActiveWindow,
            "remote_mobile" => UtteranceSceneState::RemoteMobile,
            "no_focus" => UtteranceSceneState::NoFocus,
            _ => UtteranceSceneState::Headless,
        };
    }
    if let Some(s) = val.get("app_id").and_then(Value::as_str) {
        scene.app_id = s.to_string();
    }
    if let Some(s) = val.get("app_name").and_then(Value::as_str) {
        scene.app_name = s.to_string();
    }
    if let Some(s) = val.get("window_title").and_then(Value::as_str) {
        scene.window_title = s.to_string();
    }
}

#[derive(Deserialize)]
struct AudioQuery {
    format: Option<String>,
}

async fn handle_get_audio(
    State(state): State<Arc<GatewayState>>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<AudioQuery>,
) -> Response {
    let utt = match state.storage.get_by_id(&id) {
        Ok(Some(u)) => u,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": "not_found" })),
            )
                .into_response();
        }
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": err.to_string() })),
            )
                .into_response();
        }
    };

    let Ok(base) = fs::canonicalize(&state.paths.home_dir) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "audio_unavailable" })),
        )
            .into_response();
    };

    let mut current_utt = utt;
    let mut retried = false;
    let (utt, bytes) = loop {
        let Some(rel_path) = current_utt.audio.local_rel_path.as_deref() else {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": "audio_unavailable" })),
            )
                .into_response();
        };
        let candidate = state.paths.home_dir.join(rel_path);
        let read_result = match fs::canonicalize(&candidate) {
            Ok(canon) => {
                if !canon.starts_with(&base) {
                    return (
                        StatusCode::FORBIDDEN,
                        Json(json!({ "ok": false, "error": "invalid_audio_path" })),
                    )
                        .into_response();
                }
                fs::read(&canon)
            }
            Err(err) => Err(err),
        };
        match read_result {
            Ok(bytes) => break (current_utt, bytes),
            Err(_) if !retried => {
                retried = true;
                if let Ok(Some(fresh)) = state.storage.get_by_id(&id) {
                    if fresh.audio.local_rel_path.as_deref() != Some(rel_path) {
                        current_utt = fresh;
                        continue;
                    }
                }
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "ok": false, "error": "audio_unavailable" })),
                )
                    .into_response();
            }
            Err(_) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "ok": false, "error": "audio_unavailable" })),
                )
                    .into_response();
            }
        }
    };
    if !utt.audio.sha256.is_empty() {
        use sha2::{Digest, Sha256};
        let actual_sha = hex::encode(Sha256::digest(&bytes));
        if actual_sha != utt.audio.sha256 {
            tracing::error!(
                "audio integrity mismatch for {}: expected {}, got {}",
                utt.id,
                utt.audio.sha256,
                actual_sha
            );
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": "audio_integrity_mismatch" })),
            )
                .into_response();
        }
    }

    let fmt = q
        .format
        .as_deref()
        .unwrap_or("ogg")
        .trim()
        .to_ascii_lowercase();

    if fmt == "wav" {
        if bytes.starts_with(b"RIFF") {
            return (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "audio/wav"),
                    (header::CACHE_CONTROL, "private, max-age=300"),
                ],
                bytes,
            )
                .into_response();
        }
        match decode_audio_bytes_to_mono_f32(&bytes, Some("ogg")) {
            Ok(dec) => {
                let pcm16 = f32_to_i16_pcm(&dec.mono_f32);
                let wav = encode_wav_pcm16(&pcm16, dec.sample_rate, 1);
                return (
                    StatusCode::OK,
                    [
                        (header::CONTENT_TYPE, "audio/wav"),
                        (header::CACHE_CONTROL, "private, max-age=300"),
                    ],
                    wav,
                )
                    .into_response();
            }
            Err(_) => {
                return (
                    StatusCode::NOT_IMPLEMENTED,
                    Json(json!({
                        "ok": false,
                        "error": "opus_to_wav_requires_stage2_opus_decoder",
                    })),
                )
                    .into_response();
            }
        }
    }

    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "audio/ogg")],
        bytes,
    )
        .into_response()
}

async fn handle_upgrade_audio(
    State(state): State<Arc<GatewayState>>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match state.storage.get_by_id(&id) {
        Ok(Some(_)) => {}
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": "not_found" })),
            )
                .into_response();
        }
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": err.to_string() })),
            )
                .into_response();
        }
    }

    let audio_format = headers
        .get("x-audio-format")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if audio_format.eq_ignore_ascii_case("ogg_opus") || body.starts_with(b"OggS") {
        let (info, dec) = match validate_playable_ogg_opus(&body) {
            Ok(v) => v,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": err.to_string() })),
                )
                    .into_response();
            }
        };
        let archive_ogg: std::borrow::Cow<'_, [u8]> =
            if info.channels == 1 && info.input_sample_rate == 48_000 {
                std::borrow::Cow::Borrowed(body.as_ref())
            } else {
                match encode_canonical_48k_ogg_opus(&dec.mono_f32, dec.sample_rate) {
                    Ok(b) => std::borrow::Cow::Owned(b),
                    Err(err) => {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({
                                "ok": false,
                                "error": "invalid_audio_payload",
                                "message": err.to_string(),
                            })),
                        )
                            .into_response();
                    }
                }
            };
        let profile = Some(dv_core::audio_archive::CaptureProfile {
            sample_rate: 48_000,
            bitrate: CANONICAL_ARCHIVE_BITRATE_BPS,
            source_sample_rate: Some(info.input_sample_rate),
            ..Default::default()
        });
        match state
            .storage
            .replace_hot_audio(&id, archive_ogg.as_ref(), profile)
        {
            Ok(Some(updated)) => {
                return Json(json!({
                    "ok": true,
                    "utterance": redact_utterance(updated, false),
                }))
                .into_response()
            }
            Ok(None) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "ok": false, "error": "not_found" })),
                )
                    .into_response();
            }
            Err(err) => {
                let msg = err.to_string();
                let status = if msg.contains("immutable_audio_cannot_be_overwritten") {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::BAD_REQUEST
                };
                return (status, Json(json!({ "ok": false, "error": msg }))).into_response();
            }
        }
    }

    if body.len() < 320 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "audio_too_short" })),
        )
            .into_response();
    }

    let pcm_mono_f32: Vec<f32> = body
        .chunks_exact(2)
        .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
        .collect();
    let sample_rate = headers
        .get("x-sample-rate")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(48_000)
        .max(8_000);
    let client_prof: Option<dv_core::audio_archive::CaptureProfile> = headers
        .get("x-capture-profile")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| serde_json::from_str(s).ok());
    let profile = Some(dv_core::audio_archive::CaptureProfile {
        sample_rate: 48_000,
        bitrate: CANONICAL_ARCHIVE_BITRATE_BPS,
        application: dv_core::audio_archive::CaptureApplication::Audio,
        noise_suppression: client_prof.as_ref().map(|p| p.noise_suppression).unwrap_or(false),
        auto_gain_control: client_prof.as_ref().map(|p| p.auto_gain_control).unwrap_or(false),
        echo_cancellation: client_prof.as_ref().map(|p| p.echo_cancellation).unwrap_or(false),
        source_sample_rate: Some(sample_rate),
    });

    match encode_canonical_48k_ogg_opus(&pcm_mono_f32, sample_rate) {
        Ok(ogg_bytes) => match state.storage.replace_hot_audio(&id, &ogg_bytes, profile) {
            Ok(Some(updated)) => Json(json!({
                "ok": true,
                "utterance": redact_utterance(updated, false),
            }))
            .into_response(),
            Ok(None) => (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": "not_found" })),
            )
                .into_response(),
            Err(err) => {
                let msg = err.to_string();
                let status = if msg.contains("immutable_audio_cannot_be_overwritten") {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::BAD_REQUEST
                };
                (status, Json(json!({ "ok": false, "error": msg }))).into_response()
            }
        },
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn handle_reprocess(
    State(state): State<Arc<GatewayState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let utt = match state.storage.get_by_id(&id) {
        Ok(Some(u)) => u,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": "not_found" })),
            )
                .into_response();
        }
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": err.to_string() })),
            )
                .into_response();
        }
    };

    let req_json: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
    let reclean_only = req_json
        .get("reclean_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mem_snapshot = state.memory.read().unwrap_or_else(|e| e.into_inner()).clone();
    let cfg_snapshot = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
    let style_mode = utt
        .style_mode
        .or_else(|| cfg_snapshot.styles.app_overrides.get(&utt.scene.app_id).copied())
        .unwrap_or_else(|| style_for_app_id(&utt.scene.app_id));

    let raw_for_clean = if reclean_only || utt.audio.local_rel_path.is_none() {
        utt.verbatim_raw.clone()
    } else if let Some(rel) = utt.audio.local_rel_path.as_deref() {
        let abs = state.paths.home_dir.join(rel);
        match fs::read(&abs) {
            Ok(bytes) => match decode_audio_bytes_to_mono_f32(&bytes, None) {
                Ok(dec) => {
                    let pcm_16k = resample_linear_mono(&dec.mono_f32, dec.sample_rate, 16_000);
                    let hotwords = mem_snapshot.top_hotwords(32);
                    let routed = transcribe_routed(&state, &pcm_16k, hotwords, None).await;
                    if routed.text.is_empty() {
                        utt.verbatim_raw.clone()
                    } else {
                        routed.text
                    }
                }
                Err(_) => utt.verbatim_raw.clone(),
            },
            Err(_) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "ok": false, "error": "audio_unavailable" })),
                )
                    .into_response();
            }
        }
    } else {
        utt.verbatim_raw.clone()
    };

    let cleaned = clean_with_style(
        &raw_for_clean,
        style_mode,
        &mem_snapshot,
        &StyleOptions {
            simplified_chinese: cfg_snapshot.memory.simplified_chinese,
            is_terminal: is_terminal_app_id(&utt.scene.app_id),
            punctuation_mode: cfg_snapshot.styles.punctuation_mode,
        },
    );
    let next_rev = utt.derivation.as_ref().map(|d| d.revision + 1).unwrap_or(2);
    let patch = DerivedTranscriptPatch {
        verbatim_raw: raw_for_clean.clone(),
        clean_text: cleaned.text.clone(),
        removed_fillers: cleaned.removed_fillers,
        cues: utt.cues.clone(),
        segments: if cleaned.text.is_empty() {
            Vec::new()
        } else {
            vec![UtteranceSegment {
                t0_ms: 0,
                t1_ms: utt.duration_ms,
                t_abs_start: utt.t_start.clone(),
                t_abs_end: utt.t_end.clone(),
                raw: raw_for_clean,
                clean: cleaned.text,
            }]
        },
        derivation: UtteranceDerivation {
            asr_model: utt
                .derivation
                .as_ref()
                .map(|d| d.asr_model.clone())
                .unwrap_or_else(|| "worker".to_string()),
            refine_model: "deterministic".to_string(),
            derived_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            revision: next_rev,
        },
    };

    match state.storage.update_derived_transcript(&id, patch) {
        Ok(Some(updated)) => Json(json!({
            "ok": true,
            "utterance": redact_utterance(updated, false),
        }))
        .into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "not_found" })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn handle_get_asr_settings(State(state): State<Arc<GatewayState>>) -> Json<Value> {
    let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
    let dash_configured = resolve_dashscope_api_key(state.platform.as_ref()).is_some();
    let local_model_dir_ready = state.local_model_dir.is_some();
    let qwen_ready = state.local_asr_ready;
    let (_, sup_cpu_only, _) = state.supervisor.status_fast();
    let cpu_only = *state.cpu_only.read().unwrap_or_else(|e| e.into_inner()) || sup_cpu_only;
    let (circuit_open, last_err, _) =
        crate::asr_router::dashscope_circuit_snapshot(&state.dashscope_circuit);
    let configured_mode = asr_mode_str(cfg.asr.mode);
    let effective_mode = if matches!(cfg.asr.mode, AsrMode::DashscopeQwen31 | AsrMode::Online)
        && circuit_open
    {
        if qwen_ready {
            "qwen3_local"
        } else {
            "offline"
        }
    } else {
        configured_mode
    };
    Json(json!({
        "ok": true,
        "active_mode": configured_mode,
        "effective_mode": effective_mode,
        "dashscope_circuit_open": circuit_open,
        "active_model": active_model_display(&state),
        "local_binary_ready": state.local_binary_ready,
        "local_model_dir_ready": local_model_dir_ready,
        "qwen3_local_available": qwen_ready,
        "qwen3_local_ready": qwen_ready,
        "dashscope_configured": dash_configured,
        "local_model_ready": qwen_ready,
        "cpu_only": cpu_only,
        "dashscope_model": cfg.asr.dashscope_model.clone().unwrap_or_else(|| dv_core::engine::DEFAULT_DASHSCOPE_MODEL.to_string()),
        "dashscope_ws_url": cfg.asr.dashscope_ws_url.clone().unwrap_or_else(|| dv_core::engine::DEFAULT_DASHSCOPE_WS_URL.to_string()),
        "dashscope_last_error": last_err,
    }))
}

async fn handle_post_asr_settings(
    State(state): State<Arc<GatewayState>>,
    Json(body): Json<Value>,
) -> Response {
    let mut should_bump_epoch = false;
    let mut save_err: Option<String> = None;
    {
        let _w = state
            .config_write_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut next_cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(model) = body.get("dashscope_model").and_then(Value::as_str) {
            if let Err(err) = next_cfg.set_by_key("asr.dashscope_model", json!(model)) {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": err.to_string() })),
                )
                    .into_response();
            }
            should_bump_epoch = true;
        }
        if let Some(ws_url) = body.get("dashscope_ws_url").and_then(Value::as_str) {
            let trimmed_url = ws_url.trim();
            let url_ok = trimmed_url.is_empty()
                || crate::engines::is_official_dashscope_wss_url(trimmed_url)
                || (state.allow_loopback_ws && crate::engines::is_loopback_ws_url(trimmed_url));
            if !url_ok {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": "dashscope_ws_url_must_be_official_wss" })),
                )
                    .into_response();
            }
            if let Err(err) = next_cfg.set_by_key("asr.dashscope_ws_url", json!(ws_url)) {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": err.to_string() })),
                )
                    .into_response();
            }
            should_bump_epoch = true;
        }
        if let Some(mode_val) = body.get("mode").and_then(Value::as_str) {
            if let Err(err) = next_cfg.set_by_key("asr.mode", json!(mode_val)) {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": err.to_string() })),
                )
                    .into_response();
            }
            should_bump_epoch = true;
        }

        // Validate ALL config fields before mutating Keychain so bad payloads never leave half-applied state.
        let mut keychain_mutated = false;
        let mut old_key: Option<String> = None;
        if body
            .get("clear_dashscope_api_key")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            old_key = state
                .platform
                .read_secret(DASHSCOPE_KEYCHAIN_KEY)
                .ok()
                .flatten();
            if let Err(err) = state.platform.write_secret(DASHSCOPE_KEYCHAIN_KEY, "") {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "ok": false, "error": format!("keychain_write_failed: {err}") })),
                )
                    .into_response();
            }
            keychain_mutated = true;
            should_bump_epoch = true;
        } else if let Some(api_key) = body.get("dashscope_api_key").and_then(Value::as_str) {
            let trimmed = api_key.trim();
            if !trimmed.is_empty() {
                old_key = state
                    .platform
                    .read_secret(DASHSCOPE_KEYCHAIN_KEY)
                    .ok()
                    .flatten();
                if let Err(err) = state.platform.write_secret(DASHSCOPE_KEYCHAIN_KEY, trimmed) {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "ok": false, "error": format!("keychain_write_failed: {err}") })),
                    )
                        .into_response();
                }
                keychain_mutated = true;
                should_bump_epoch = true;
            }
        }

        if let Err(err) = next_cfg.save(&state.paths) {
            if keychain_mutated {
                if let Err(rb_err) = state
                    .platform
                    .write_secret(DASHSCOPE_KEYCHAIN_KEY, old_key.as_deref().unwrap_or(""))
                {
                    tracing::error!(
                        "failed to roll back dashscope api key after config save error: {rb_err}"
                    );
                }
            }
            should_bump_epoch = keychain_mutated;
            save_err = Some(err.to_string());
        } else {
            *state.config.write().unwrap_or_else(|e| e.into_inner()) = next_cfg;
        }
    }
    if should_bump_epoch {
        crate::asr_router::bump_dashscope_config_epoch(&state);
    } else if save_err.is_none() {
        if let Some(notify) = &state.overlay_notifier {
            notify();
        }
    }
    if let Some(err) = save_err {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err })),
        )
            .into_response();
    }
    handle_get_asr_settings(State(state)).await.into_response()
}

async fn handle_test_asr_connection(
    State(state): State<Arc<GatewayState>>,
    body: Bytes,
) -> Response {
    let payload: Value = if body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&body).unwrap_or_else(|_| json!({}))
    };

    let ctx = crate::asr_router::snapshot_cloud_request_context(&state);
    let cfg = ctx.cfg;
    let explicit_key = payload
        .get("dashscope_api_key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let explicit_ws_url = payload
        .get("dashscope_ws_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let explicit_model = payload
        .get("dashscope_model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let ws_url = explicit_ws_url
        .as_deref()
        .or(cfg.asr.dashscope_ws_url.as_deref());
    let model = explicit_model
        .as_deref()
        .or(cfg.asr.dashscope_model.as_deref());

    // P0-2: system Keychain key may NEVER be sent to any non-official WS endpoint.
    if explicit_key.is_none() {
        if let Some(url) = ws_url {
            let ok_official = crate::engines::is_official_dashscope_wss_url(url);
            let ok_loopback = state.allow_loopback_ws
                && explicit_ws_url.is_none()
                && crate::engines::is_loopback_ws_url(url);
            if !url.trim().is_empty() && !ok_official && !ok_loopback {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "ok": false,
                        "provider": "dashscope",
                        "error": "custom_ws_url_requires_explicit_api_key",
                    })),
                )
                    .into_response();
            }
        }
    }

    let api_key = explicit_key.clone().or(ctx.api_key);

    let Some(api_key) = api_key else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "provider": "dashscope",
                "error": "未配置阿里云百炼 API Key",
            })),
        )
            .into_response();
    };

    // Draft tests using unsaved overrides must NOT mutate the production circuit breaker.
    let is_draft_override = explicit_key.is_some()
        || (explicit_ws_url.is_some()
            && explicit_ws_url.as_deref() != cfg.asr.dashscope_ws_url.as_deref())
        || (explicit_model.is_some()
            && explicit_model.as_deref() != cfg.asr.dashscope_model.as_deref());

    let client = if explicit_key.is_some() {
        DashScopeClient::new_with_policy(ws_url, model, api_key.clone(), true)
    } else {
        DashScopeClient::new_for_system_key(
            ws_url,
            model,
            api_key.clone(),
            state.allow_loopback_ws,
        )
    };
    let client = match client {
        Ok(c) => c,
        Err(err) => {
            let safe = err.sanitized_message(&api_key);
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "provider": "dashscope",
                    "error": safe,
                })),
            )
                .into_response();
        }
    };

    match client.test_connection().await {
        Ok(check) => {
            if !is_draft_override {
                clear_dashscope_failure(&state, ctx.epoch, ctx.req_seq);
            }
            Json(json!({
                "ok": true,
                "provider": "dashscope",
                "model": check.model,
                "ws_url": check.ws_url,
                "latency_ms": check.latency_ms,
                "draft": is_draft_override,
            }))
            .into_response()
        }
        Err(err) => {
            let safe = err.sanitized_message(&api_key);
            if !is_draft_override {
                record_dashscope_failure(&state, ctx.epoch, ctx.req_seq, safe.clone());
            }
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "ok": false,
                    "provider": "dashscope",
                    "model": client.model,
                    "error": safe,
                    "draft": is_draft_override,
                })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct StyleSettingsPost {
    default_mode: Option<StyleMode>,
    punctuation_mode: Option<PunctuationMode>,
    app_overrides: Option<BTreeMap<String, StyleMode>>,
    simplified_chinese: Option<bool>,
    quiet_whisper_mode: Option<bool>,
}

async fn handle_get_style_settings(State(state): State<Arc<GatewayState>>) -> Json<Value> {
    let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
    Json(json!({
        "ok": true,
        "default_mode": cfg.styles.default_mode,
        "punctuation_mode": cfg.styles.punctuation_mode,
        "app_overrides": cfg.styles.app_overrides,
        "simplified_chinese": cfg.memory.simplified_chinese,
        "quiet_whisper_mode": cfg.audio.quiet_whisper_mode,
    }))
}

async fn handle_post_style_settings(
    State(state): State<Arc<GatewayState>>,
    Json(body): Json<StyleSettingsPost>,
) -> Response {
    let save_res = {
        let _w = state
            .config_write_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(dm) = body.default_mode {
            cfg.styles.default_mode = dm;
        }
        if let Some(pm) = body.punctuation_mode {
            cfg.styles.punctuation_mode = pm;
        }
        if let Some(overrides) = body.app_overrides {
            cfg.styles.app_overrides = overrides;
        }
        if let Some(sc) = body.simplified_chinese {
            cfg.memory.simplified_chinese = sc;
        }
        if let Some(qwm) = body.quiet_whisper_mode {
            cfg.audio.quiet_whisper_mode = qwm;
        }
        cfg.save(&state.paths).map(|saved| {
            *state.config.write().unwrap_or_else(|e| e.into_inner()) = saved;
        })
    };

    match save_res {
        Ok(()) => {
            if let Some(notify) = &state.overlay_notifier {
                notify();
            }
            handle_get_style_settings(State(state)).await.into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

/// Serialized, disk-first memory.md mutation shared by HTTP endpoints and desktop auto-learning.
pub fn mutate_and_persist_memory<F>(
    state: &GatewayState,
    mutator: F,
) -> Result<(MemoryStore, String), std::io::Error>
where
    F: FnOnce(&mut MemoryStore) -> Result<(), std::io::Error>,
{
    let _w = state
        .memory_write_lock
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut next = state.memory.read().unwrap_or_else(|e| e.into_inner()).clone();
    mutator(&mut next)?;
    let md = next.to_markdown();
    write_atomic_private(&state.paths.memory_path(), md.as_bytes())?;
    *state.memory.write().unwrap_or_else(|e| e.into_inner()) = next.clone();
    Ok((next, md))
}

fn memory_response_json(store: &MemoryStore, md: String, cfg: &DoraVoiceConfig) -> Value {
    json!({
        "ok": true,
        "markdown": md,
        "store": store,
        "phonetic_enabled": cfg.memory.phonetic_enabled,
        "simplified_chinese": cfg.memory.simplified_chinese,
        "auto_learn_suggestions": cfg.memory.auto_learn_suggestions,
    })
}

async fn handle_get_memory(State(state): State<Arc<GatewayState>>) -> Json<Value> {
    let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
    let store = state.memory.read().unwrap_or_else(|e| e.into_inner()).clone();
    let md = if state.paths.memory_path().exists() {
        fs::read_to_string(state.paths.memory_path()).unwrap_or_else(|_| store.to_markdown())
    } else {
        store.to_markdown()
    };
    Json(memory_response_json(&store, md, &cfg))
}

#[derive(Deserialize)]
struct PutMemoryPayload {
    markdown: Option<String>,
    store: Option<MemoryStore>,
}

async fn handle_put_memory(
    State(state): State<Arc<GatewayState>>,
    Json(body): Json<PutMemoryPayload>,
) -> Response {
    let next_store = if let Some(md) = body.markdown {
        MemoryStore::parse_markdown(&md)
    } else if let Some(s) = body.store {
        MemoryStore::parse_markdown(&s.to_markdown())
    } else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "missing_markdown_or_store" })),
        )
            .into_response();
    };

    match mutate_and_persist_memory(&state, move |store| {
        *store = next_store;
        Ok(())
    }) {
        Ok((saved, md)) => {
            let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
            Json(memory_response_json(&saved, md, &cfg)).into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct UpsertExactRulePayload {
    from: String,
    to: String,
}

async fn handle_upsert_memory_rule(
    State(state): State<Arc<GatewayState>>,
    Json(body): Json<UpsertExactRulePayload>,
) -> Response {
    let from = body.from.trim().to_string();
    let to = body.to.trim().to_string();
    if from.is_empty() || to.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "invalid_rule" })),
        )
            .into_response();
    }
    match mutate_and_persist_memory(&state, move |store| {
        if let Some(existing) = store.exact_rules.iter_mut().find(|r| r.from == from) {
            existing.to = to;
        } else {
            store.exact_rules.push(ExactRule {
                from,
                to,
                abstain_if: Vec::new(),
            });
        }
        Ok(())
    }) {
        Ok((saved, md)) => {
            let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
            Json(memory_response_json(&saved, md, &cfg)).into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct DeleteExactRulePayload {
    from: String,
}

async fn handle_delete_memory_rule(
    State(state): State<Arc<GatewayState>>,
    Json(body): Json<DeleteExactRulePayload>,
) -> Response {
    let from = body.from.trim().to_string();
    match mutate_and_persist_memory(&state, move |store| {
        store.exact_rules.retain(|r| r.from != from);
        Ok(())
    }) {
        Ok((saved, md)) => {
            let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
            Json(memory_response_json(&saved, md, &cfg)).into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct AddSuggestionPayload {
    id: Option<String>,
    from: String,
    to: String,
    #[serde(default)]
    app: String,
    count: Option<u32>,
}

async fn handle_add_memory_suggestion(
    State(state): State<Arc<GatewayState>>,
    Json(body): Json<AddSuggestionPayload>,
) -> Response {
    let from = body.from.trim().to_string();
    let to = body.to.trim().to_string();
    if from.is_empty() || to.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "invalid_suggestion" })),
        )
            .into_response();
    }

    match mutate_and_persist_memory(&state, move |store| {
        if let Some(existing) = store
            .pending_suggestions
            .iter_mut()
            .find(|s| s.from == from && s.to == to)
        {
            existing.count = existing.count.saturating_add(body.count.unwrap_or(1));
            if !body.app.is_empty() {
                existing.app = body.app;
            }
        } else {
            let id = body
                .id
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("sug_{}", UTT_SEQ.fetch_add(1, Ordering::Relaxed)));
            store.pending_suggestions.push(PendingSuggestion {
                id,
                from,
                to,
                count: body.count.unwrap_or(1),
                app: body.app,
            });
        }
        Ok(())
    }) {
        Ok((saved, md)) => {
            let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
            (
                StatusCode::CREATED,
                Json(memory_response_json(&saved, md, &cfg)),
            )
                .into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn handle_approve_suggestion(
    State(state): State<Arc<GatewayState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match mutate_and_persist_memory(&state, move |store| {
        let Some(pos) = store.pending_suggestions.iter().position(|s| s.id == id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "suggestion_not_found",
            ));
        };
        let sug = store.pending_suggestions.remove(pos);
        if !store
            .exact_rules
            .iter()
            .any(|r| r.from == sug.from && r.to == sug.to)
        {
            store.exact_rules.push(ExactRule {
                from: sug.from,
                to: sug.to,
                abstain_if: Vec::new(),
            });
        }
        Ok(())
    }) {
        Ok((saved, md)) => {
            let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
            Json(memory_response_json(&saved, md, &cfg)).into_response()
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "suggestion_not_found" })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn handle_dismiss_suggestion(
    State(state): State<Arc<GatewayState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match mutate_and_persist_memory(&state, move |store| {
        let Some(pos) = store.pending_suggestions.iter().position(|s| s.id == id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "suggestion_not_found",
            ));
        };
        store.pending_suggestions.remove(pos);
        Ok(())
    }) {
        Ok((saved, md)) => {
            let cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
            Json(memory_response_json(&saved, md, &cfg)).into_response()
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "suggestion_not_found" })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

fn current_cli_path_string() -> String {
    std::env::current_exe()
        .ok()
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p))
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "doravoice".to_string())
}

async fn handle_skills_status(State(state): State<Arc<GatewayState>>) -> Response {
    let cached = state
        .skill_report
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(report) = cached {
        return Json(json!({ "ok": true, "report": report })).into_response();
    }
    let Some(skill_home) = resolve_safe_skill_home(&state.paths) else {
        return Json(json!({ "ok": true, "report": Value::Null, "skipped": "isolated_home" }))
            .into_response();
    };
    let report = dv_core::SkillSelfRegistrar::status(&dv_core::SkillSyncOptions {
        cli_path: current_cli_path_string(),
        version: dv_core::agent_cli::DORAVOICE_CLI_VERSION.to_string(),
        home_dir: Some(skill_home),
        skill_dirs: Vec::new(),
    });
    Json(json!({ "ok": true, "report": report })).into_response()
}

async fn handle_skills_sync(State(state): State<Arc<GatewayState>>) -> Response {
    let Some(skill_home) = resolve_safe_skill_home(&state.paths) else {
        return (
            StatusCode::OK,
            Json(json!({ "ok": false, "error": "隔离运行模式下已跳过修改全局 Skill" })),
        )
            .into_response();
    };
    let opts = dv_core::SkillSyncOptions {
        cli_path: current_cli_path_string(),
        version: dv_core::agent_cli::DORAVOICE_CLI_VERSION.to_string(),
        home_dir: Some(skill_home),
        skill_dirs: Vec::new(),
    };
    match dv_core::SkillSelfRegistrar::sync(&opts) {
        Ok(report) => {
            *state
                .skill_report
                .write()
                .unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
            Json(json!({ "ok": true, "report": report })).into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err })),
        )
            .into_response(),
    }
}

async fn handle_get_ui_settings(State(state): State<Arc<GatewayState>>) -> Json<Value> {
    let cfg = state.config.read().unwrap_or_else(|e| e.into_inner());
    Json(json!({
        "ok": true,
        "sound_feedback": cfg.ui.sound_feedback,
        "auto_stop_silence_secs": cfg.ui.auto_stop_silence_secs,
        "overlay_pos": cfg.ui.overlay_pos,
    }))
}

#[derive(Deserialize)]
struct PostUiSettingsBody {
    sound_feedback: Option<bool>,
    auto_stop_silence_secs: Option<u16>,
    overlay_pos: Option<dv_core::config::OverlayPosition>,
    reset_overlay_pos: Option<bool>,
}

async fn handle_post_ui_settings(
    State(state): State<Arc<GatewayState>>,
    Json(body): Json<PostUiSettingsBody>,
) -> Response {
    let saved_res = {
        let _w = state
            .config_write_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(enabled) = body.sound_feedback {
            cfg.ui.sound_feedback = enabled;
        }
        if let Some(secs) = body.auto_stop_silence_secs {
            if secs > 120 {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": "auto_stop_silence_secs must be 0..=120" })),
                )
                    .into_response();
            }
            cfg.ui.auto_stop_silence_secs = secs;
        }
        if body.reset_overlay_pos.unwrap_or(false) {
            cfg.ui.overlay_pos = None;
        } else if let Some(pos) = body.overlay_pos {
            cfg.ui.overlay_pos = Some(pos);
        }
        cfg.save(&state.paths).map(|saved| {
            *state.config.write().unwrap_or_else(|e| e.into_inner()) = saved.clone();
            saved
        })
    };
    match saved_res {
        Ok(saved) => {
            if let Some(enabled) = body.sound_feedback {
                if let Some(cues) = &state.audio_cues {
                    cues.set_enabled(enabled);
                }
                if let Some(sync_cb) = &state.tray_sound_sync {
                    sync_cb(enabled);
                }
            }
            Json(json!({
                "ok": true,
                "sound_feedback": saved.ui.sound_feedback,
                "auto_stop_silence_secs": saved.ui.auto_stop_silence_secs,
                "overlay_pos": saved.ui.overlay_pos,
            }))
            .into_response()
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn handle_post_ux_episode(
    State(state): State<Arc<GatewayState>>,
    Json(payload): Json<crate::ux_episodes::UxEpisodePayload>,
) -> Response {
    match crate::ux_episodes::append_ux_episode(&state.paths, &payload) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct WsQueryToken {
    token: Option<String>,
}

async fn handle_ws_upgrade(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(query): Query<WsQueryToken>,
    ws: WebSocketUpgrade,
) -> Response {
    let mut matched_subprotocol: Option<String> = None;
    if let Some(proto_hdr) = headers
        .get(header::SEC_WEBSOCKET_PROTOCOL)
        .and_then(|v| v.to_str().ok())
    {
        for raw_proto in proto_hdr.split(',') {
            let trimmed = raw_proto.trim();
            if let Some(candidate) = trimmed.strip_prefix(WS_BEARER_SUBPROTOCOL_PREFIX) {
                if constant_time_eq(candidate.trim(), &state.token) {
                    matched_subprotocol = Some(trimmed.to_string());
                    break;
                }
            }
        }
    }

    let query_ok = query
        .token
        .as_deref()
        .map(|t| constant_time_eq(t.trim(), &state.token))
        .unwrap_or(false);

    if matched_subprotocol.is_none() && !query_ok {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "unauthorized" })),
        )
            .into_response();
    }

    let upgrade = if let Some(proto) = matched_subprotocol {
        ws.protocols([proto])
    } else {
        ws
    };

    upgrade.on_upgrade(move |socket| handle_ws_socket(socket, state))
}

const MAX_WS_PCM_SAMPLES: usize = 16_000 * 300; // 5 minutes @ 16 kHz mono

struct WsActiveSession {
    utterance_id: String,
    t_start: String,
    device: Option<UtteranceDevice>,
    scene: UtteranceScene,
    pcm_samples: Vec<f32>,
    trailing_byte: Option<u8>,
    live_stream: Option<DashScopeStreamSession>,
    forward_task: Option<tokio::task::JoinHandle<()>>,
    cloud_epoch: u64,
    cloud_req_seq: u64,
    cloud_attempted_failed: bool,
    limit_hit: bool,
    last_local_preview_samples: usize,
    local_preview_in_flight: Arc<std::sync::atomic::AtomicBool>,
    local_preview_seq: Arc<AtomicU64>,
    local_preview_cancelled: Arc<std::sync::atomic::AtomicBool>,
}

fn append_pcm16_bytes(sess: &mut WsActiveSession, incoming: &[u8]) -> (Vec<u8>, bool) {
    let mut combined = Vec::with_capacity(incoming.len() + 1);
    if let Some(prev) = sess.trailing_byte.take() {
        combined.push(prev);
    }
    combined.extend_from_slice(incoming);
    if combined.len() % 2 == 1 {
        sess.trailing_byte = combined.pop();
    }
    let mut capped = false;
    let remaining = MAX_WS_PCM_SAMPLES.saturating_sub(sess.pcm_samples.len());
    let usable_bytes = remaining.saturating_mul(2).min(combined.len());
    if usable_bytes < combined.len() {
        capped = true;
    }
    let slice = &combined[..usable_bytes];
    for chunk in slice.chunks_exact(2) {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]);
        sess.pcm_samples.push(f32::from(s) / 32768.0);
    }
    (slice.to_vec(), capped)
}

fn maybe_spawn_ws_local_preview(
    sess: &mut WsActiveSession,
    state: &Arc<GatewayState>,
    sender: &Arc<tokio::sync::Mutex<futures_util::stream::SplitSink<WebSocket, Message>>>,
) {
    if sess.live_stream.is_some() {
        return;
    }
    let total = sess.pcm_samples.len();
    if total < 9_600 || total < sess.last_local_preview_samples + 8_000 {
        return;
    }
    if sess
        .local_preview_in_flight
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    sess.last_local_preview_samples = total;
    const MAX_PREVIEW_SAMPLES: usize = 16_000 * 12;
    let start_idx = total.saturating_sub(MAX_PREVIEW_SAMPLES);
    let snap = sess.pcm_samples[start_idx..].to_vec();

    let st = Arc::clone(state);
    let sender_bg = Arc::clone(sender);
    let uid_bg = sess.utterance_id.clone();
    let in_flight = Arc::clone(&sess.local_preview_in_flight);
    let seq_ctr = Arc::clone(&sess.local_preview_seq);
    let cancelled = Arc::clone(&sess.local_preview_cancelled);

    tokio::spawn(async move {
        let model_dir = st
            .local_model_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());
        let hotwords = st
            .memory
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .top_hotwords(32);
        let cpu_only = *st.cpu_only.read().unwrap_or_else(|e| e.into_inner());
        let engine = st.default_worker_engine;
        let sup = Arc::clone(&st.supervisor);
        let res = tokio::task::spawn_blocking(move || {
            sup.transcribe_preview(
                engine,
                model_dir,
                &snap,
                16_000,
                Some("zh".to_string()),
                hotwords,
                cpu_only,
            )
        })
        .await;
        if !cancelled.load(Ordering::Acquire) {
            if let Ok(Ok(resp)) = res {
                if resp.ok {
                    let text = resp.text.unwrap_or_default().trim().to_string();
                    if !text.is_empty() {
                        let seq_p = seq_ctr.fetch_add(1, Ordering::Relaxed) + 1;
                        let frame = json!({
                            "type": "provisional",
                            "utterance_id": uid_bg,
                            "seq": seq_p,
                            "provisional_text": text,
                            "committed_prefix": "",
                            "emitted_at_ms": Utc::now().timestamp_millis(),
                        });
                        let _ = sender_bg
                            .lock()
                            .await
                            .send(Message::Text(frame.to_string().into()))
                            .await;
                    }
                }
            }
        }
        in_flight.store(false, Ordering::Release);
    });
}

async fn handle_ws_socket(socket: WebSocket, state: Arc<GatewayState>) {
    let (sender, mut receiver) = socket.split();
    let sender = Arc::new(tokio::sync::Mutex::new(sender));

    let Ok(_ws_permit) = Arc::clone(&state.ws_semaphore).try_acquire_owned() else {
        let err = json!({
            "type": "error",
            "code": "too_many_sessions",
            "message": "并发录音会话已满，请稍后重试",
            "fatal": true,
        });
        let _ = sender
            .lock()
            .await
            .send(Message::Text(err.to_string().into()))
            .await;
        return;
    };

    let auth_ok = json!({
        "type": "auth_ok",
        "server_version": DORAVOICE_GATEWAY_VERSION,
        "asr_ready": true,
    });
    if sender
        .lock()
        .await
        .send(Message::Text(auth_ok.to_string().into()))
        .await
        .is_err()
    {
        return;
    }

    let mut active: Option<WsActiveSession> = None;

    while let Some(Ok(msg)) = receiver.next().await {
        match msg {
            Message::Binary(bin) => {
                if let Some(sess) = &mut active {
                    if sess.limit_hit {
                        continue;
                    }
                    let (aligned, capped) = append_pcm16_bytes(sess, &bin);
                    if capped {
                        sess.limit_hit = true;
                        let err = json!({
                            "type": "error",
                            "utterance_id": sess.utterance_id,
                            "code": "session_duration_limit",
                            "message": "单次录音已达 5 分钟上限，请结束当前录音",
                            "fatal": false,
                        });
                        let _ = sender
                            .lock()
                            .await
                            .send(Message::Text(err.to_string().into()))
                            .await;
                    }
                    if let Some(stream) = &mut sess.live_stream {
                        if let Err(err) = stream.send_pcm16_bytes(&aligned).await {
                            let safe = stream.sanitize_error(&err);
                            tracing::warn!("live DashScope chunk send failed: {safe}");
                            record_dashscope_failure(&state, sess.cloud_epoch, sess.cloud_req_seq, safe);
                            sess.cloud_attempted_failed = true;
                            if let Some(s) = sess.live_stream.take() {
                                s.cancel().await;
                            }
                            if let Some(ft) = sess.forward_task.take() {
                                ft.abort();
                            }
                        }
                    }
                    maybe_spawn_ws_local_preview(sess, &state, &sender);
                }
            }
            Message::Text(txt) => {
                let Ok(frame) = serde_json::from_str::<Value>(&txt) else {
                    let err = json!({
                        "type": "error",
                        "code": "invalid_json",
                        "message": "Malformed WebSocket JSON frame",
                        "fatal": false,
                    });
                    let _ = sender
                        .lock()
                        .await
                        .send(Message::Text(err.to_string().into()))
                        .await;
                    continue;
                };

                let frame_type = frame.get("type").and_then(Value::as_str).unwrap_or("");
                match frame_type {
                    "ping" => {
                        let ts_ms = frame.get("ts_ms").and_then(Value::as_u64).unwrap_or(0);
                        let server_ts_ms = Utc::now().timestamp_millis().max(0) as u64;
                        let pong = json!({
                            "type": "pong",
                            "ts_ms": ts_ms,
                            "server_ts_ms": server_ts_ms,
                        });
                        if sender
                            .lock()
                            .await
                            .send(Message::Text(pong.to_string().into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    "start" => {
                        if active.is_some() {
                            let err = json!({
                                "type": "error",
                                "code": "session_already_active",
                                "message": "已有进行中的录音会话",
                                "fatal": false,
                            });
                            let _ = sender
                                .lock()
                                .await
                                .send(Message::Text(err.to_string().into()))
                                .await;
                            continue;
                        }
                        if let Some(sr) = frame.get("sample_rate").and_then(Value::as_u64) {
                            if sr != 16_000 {
                                let err = json!({
                                    "type": "error",
                                    "code": "invalid_audio_format",
                                    "message": "WS streaming requires 16000 Hz sample_rate",
                                    "fatal": true,
                                });
                                let _ = sender
                                    .lock()
                                    .await
                                    .send(Message::Text(err.to_string().into()))
                                    .await;
                                continue;
                            }
                        }
                        if let Some(ch) = frame.get("channels").and_then(Value::as_u64) {
                            if ch != 1 {
                                let err = json!({
                                    "type": "error",
                                    "code": "invalid_audio_format",
                                    "message": "WS streaming requires mono (1 channel)",
                                    "fatal": true,
                                });
                                let _ = sender
                                    .lock()
                                    .await
                                    .send(Message::Text(err.to_string().into()))
                                    .await;
                                continue;
                            }
                        }
                        let uid = match frame.get("utterance_id").and_then(Value::as_str) {
                            Some(raw) if !raw.trim().is_empty() => {
                                let trimmed = raw.trim();
                                if !dv_core::utterance::is_valid_utterance_id(trimmed) {
                                    let err = json!({
                                        "type": "error",
                                        "utterance_id": trimmed,
                                        "code": "invalid_utterance_id",
                                        "message": "Invalid utterance_id format (expected utt_<12+ alnum>)",
                                        "fatal": true,
                                    });
                                    let _ = sender
                                        .lock()
                                        .await
                                        .send(Message::Text(err.to_string().into()))
                                        .await;
                                    continue;
                                }
                                trimmed.to_string()
                            }
                            _ => generate_utterance_id(),
                        };
                        let t_start = match frame.get("t_start").and_then(Value::as_str) {
                            Some(raw) if !raw.trim().is_empty() => {
                                match chrono::DateTime::parse_from_rfc3339(raw.trim()) {
                                    Ok(dt) => dt
                                        .with_timezone(&Utc)
                                        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                                    Err(_) => {
                                        let err = json!({
                                            "type": "error",
                                            "code": "invalid_timestamp",
                                            "message": "Invalid RFC3339 t_start",
                                            "fatal": true,
                                        });
                                        let _ = sender
                                            .lock()
                                            .await
                                            .send(Message::Text(err.to_string().into()))
                                            .await;
                                        continue;
                                    }
                                }
                            }
                            _ => Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                        };
                        let device = frame
                            .get("device")
                            .and_then(|d| serde_json::from_value::<UtteranceDevice>(d.clone()).ok());
                        let mut scene = UtteranceScene {
                            state: UtteranceSceneState::RemoteMobile,
                            app_id: String::new(),
                            app_name: String::new(),
                            window_title: String::new(),
                        };
                        if let Some(sc) = frame.get("scene") {
                            apply_partial_scene(&mut scene, sc);
                        }
                        if is_blacklisted_app(&scene.app_id, &scene.app_name) {
                            let err = json!({
                                "type": "error",
                                "code": "blacklisted_app",
                                "message": "敏感应用已屏蔽语音识别",
                                "fatal": true,
                            });
                            let _ = sender
                                .lock()
                                .await
                                .send(Message::Text(err.to_string().into()))
                                .await;
                            continue;
                        }

                        // True live streaming: open Bailian duplex WS right on `start` when cloud mode is active
                        // and the circuit breaker is not tripped.
                        let cloud_ctx = crate::asr_router::snapshot_cloud_request_context(&state);
                        let mut live_stream: Option<DashScopeStreamSession> = None;
                        let mut forward_task: Option<tokio::task::JoinHandle<()>> = None;
                        let mut cloud_attempted_failed = false;
                        if matches!(
                            cloud_ctx.cfg.asr.mode,
                            AsrMode::DashscopeQwen31 | AsrMode::Online
                        ) && !cloud_ctx.circuit_open
                        {
                            if let Some(api_key) = cloud_ctx.api_key {
                                match DashScopeClient::new_for_system_key(
                                    cloud_ctx.cfg.asr.dashscope_ws_url.as_deref(),
                                    cloud_ctx.cfg.asr.dashscope_model.as_deref(),
                                    api_key.clone(),
                                    state.allow_loopback_ws,
                                ) {
                                    Ok(client) => {
                                        let (ptx, mut prx) =
                                            tokio::sync::mpsc::unbounded_channel::<DashScopePartialEvent>();
                                        match client.start_stream(ptx).await {
                                            Ok(sess) => {
                                                let sender_bg = Arc::clone(&sender);
                                                let uid_bg = uid.clone();
                                                forward_task = Some(tokio::spawn(async move {
                                                    let mut seq_p: u64 = 0;
                                                    let mut committed_prefix = String::new();
                                                    while let Some(ev) = prx.recv().await {
                                                        seq_p += 1;
                                                        let out_frame = if ev.is_endpoint {
                                                            committed_prefix.push_str(&ev.text);
                                                            json!({
                                                                "type": "provisional",
                                                                "utterance_id": uid_bg,
                                                                "seq": seq_p,
                                                                "provisional_text": "",
                                                                "committed_prefix": committed_prefix,
                                                                "emitted_at_ms": Utc::now().timestamp_millis(),
                                                            })
                                                        } else {
                                                            json!({
                                                                "type": "provisional",
                                                                "utterance_id": uid_bg,
                                                                "seq": seq_p,
                                                                "provisional_text": ev.text,
                                                                "committed_prefix": committed_prefix,
                                                                "emitted_at_ms": Utc::now().timestamp_millis(),
                                                            })
                                                        };
                                                        if sender_bg
                                                            .lock()
                                                            .await
                                                            .send(Message::Text(out_frame.to_string().into()))
                                                            .await
                                                            .is_err()
                                                        {
                                                            break;
                                                        }
                                                    }
                                                }));
                                                live_stream = Some(sess);
                                            }
                                            Err(err) => {
                                                let safe = err.sanitized_message(&api_key);
                                                tracing::warn!(
                                                    "live DashScope start failed ({safe}); falling back to local streaming"
                                                );
                                                record_dashscope_failure(
                                                    &state,
                                                    cloud_ctx.epoch,
                                                    cloud_ctx.req_seq,
                                                    safe,
                                                );
                                                cloud_attempted_failed = true;
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        let safe = err.sanitized_message(&api_key);
                                        record_dashscope_failure(
                                            &state,
                                            cloud_ctx.epoch,
                                            cloud_ctx.req_seq,
                                            safe,
                                        );
                                        cloud_attempted_failed = true;
                                    }
                                }
                            }
                        }

                        let started_ack = json!({
                            "type": "session_started",
                            "utterance_id": uid,
                        });
                        let _ = sender
                            .lock()
                            .await
                            .send(Message::Text(started_ack.to_string().into()))
                            .await;

                        active = Some(WsActiveSession {
                            utterance_id: uid,
                            t_start,
                            device,
                            scene,
                            pcm_samples: Vec::new(),
                            trailing_byte: None,
                            live_stream,
                            forward_task,
                            cloud_epoch: cloud_ctx.epoch,
                            cloud_req_seq: cloud_ctx.req_seq,
                            cloud_attempted_failed,
                            limit_hit: false,
                            last_local_preview_samples: 0,
                            local_preview_in_flight: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                            local_preview_seq: Arc::new(AtomicU64::new(0)),
                            local_preview_cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                        });
                    }
                    "audio_chunk" => {
                        if let Some(sess) = &mut active {
                            if let Some(frame_uid) = frame.get("utterance_id").and_then(Value::as_str) {
                                if !frame_uid.is_empty() && frame_uid != sess.utterance_id {
                                    continue;
                                }
                            }
                            if sess.limit_hit {
                                continue;
                            }
                            if let Some(b64) = frame.get("pcm_base64").and_then(Value::as_str) {
                                if let Ok(bytes) = BASE64.decode(b64.trim()) {
                                    let (aligned, capped) = append_pcm16_bytes(sess, &bytes);
                                    if capped {
                                        sess.limit_hit = true;
                                        let err = json!({
                                            "type": "error",
                                            "utterance_id": sess.utterance_id,
                                            "code": "session_duration_limit",
                                            "message": "单次录音已达 5 分钟上限，请结束当前录音",
                                            "fatal": false,
                                        });
                                        let _ = sender
                                            .lock()
                                            .await
                                            .send(Message::Text(err.to_string().into()))
                                            .await;
                                    }
                                    if let Some(stream) = &mut sess.live_stream {
                                        if let Err(err) = stream.send_pcm16_bytes(&aligned).await {
                                            let safe = stream.sanitize_error(&err);
                                            tracing::warn!("live DashScope audio_chunk send failed: {safe}");
                                            record_dashscope_failure(&state, sess.cloud_epoch, sess.cloud_req_seq, safe);
                                            sess.cloud_attempted_failed = true;
                                            if let Some(s) = sess.live_stream.take() {
                                                s.cancel().await;
                                            }
                                            if let Some(ft) = sess.forward_task.take() {
                                                ft.abort();
                                            }
                                        }
                                    }
                                    maybe_spawn_ws_local_preview(sess, &state, &sender);
                                }
                            }
                        }
                    }
                    "cancel" => {
                        if let Some(frame_uid) = frame.get("utterance_id").and_then(Value::as_str) {
                            if let Some(sess) = &active {
                                if !frame_uid.is_empty() && frame_uid != sess.utterance_id {
                                    continue;
                                }
                            }
                        }
                        if let Some(sess) = active.take() {
                            sess.local_preview_cancelled.store(true, Ordering::Release);
                            if let Some(stream) = sess.live_stream {
                                stream.cancel().await;
                            }
                            if let Some(ft) = sess.forward_task {
                                ft.abort();
                            }
                            let cancelled = json!({
                                "type": "cancelled",
                                "utterance_id": sess.utterance_id,
                            });
                            let _ = sender
                                .lock()
                                .await
                                .send(Message::Text(cancelled.to_string().into()))
                                .await;
                        }
                    }
                    "stop" => {
                        if let Some(frame_uid) = frame.get("utterance_id").and_then(Value::as_str) {
                            if let Some(sess) = &active {
                                if !frame_uid.is_empty() && frame_uid != sess.utterance_id {
                                    continue;
                                }
                            }
                        }
                        if let Some(mut sess) = active.take() {
                            sess.local_preview_cancelled.store(true, Ordering::Release);
                            let t_end = frame
                                .get("t_end")
                                .and_then(Value::as_str)
                                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s.trim()).ok())
                                .map(|dt| {
                                    dt.with_timezone(&Utc)
                                        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                                })
                                .unwrap_or_else(|| {
                                    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                                });
                            let output_action = frame
                                .get("output_action")
                                .and_then(Value::as_str)
                                .map(parse_output_action)
                                .unwrap_or(UtteranceOutputAction::ArchivedWeb);

                            let duration_ms = (sess.pcm_samples.len() as u64 * 1000) / 16_000;
                            let mem_snapshot = state.memory.read().unwrap_or_else(|e| e.into_inner()).clone();
                            let cfg_snapshot = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
                            let hotwords = mem_snapshot.top_hotwords(32);

                            let (verbatim_raw, asr_model, degraded_to_local) =
                                if let Some(stream) = sess.live_stream.take() {
                                    match stream.finish().await {
                                        Ok(tr) => {
                                            if let Some(ft) = sess.forward_task.take() {
                                                let _ = ft.await;
                                            }
                                            clear_dashscope_failure(&state, sess.cloud_epoch, sess.cloud_req_seq);
                                            (tr.text, tr.model, false)
                                        }
                                        Err(err) => {
                                            if let Some(ft) = sess.forward_task.take() {
                                                ft.abort();
                                            }
                                            let key = resolve_dashscope_api_key(state.platform.as_ref()).unwrap_or_default();
                                            let safe = err.sanitized_message(&key);
                                            tracing::warn!(
                                                "live DashScope finish failed ({safe}); falling back to local"
                                            );
                                            record_dashscope_failure(&state, sess.cloud_epoch, sess.cloud_req_seq, safe);
                                            let (text, engine_used) = if state.local_asr_ready {
                                                crate::asr_router::run_local_worker(
                                                    &state,
                                                    state.default_worker_engine,
                                                    &sess.pcm_samples,
                                                    hotwords,
                                                )
                                                .await
                                            } else {
                                                (String::new(), "unavailable".to_string())
                                            };
                                            (text, engine_used, state.local_asr_ready)
                                        }
                                    }
                                } else if sess.cloud_attempted_failed {
                                    if let Some(ft) = sess.forward_task.take() {
                                        ft.abort();
                                    }
                                    let (text, engine_used) = if state.local_asr_ready {
                                        crate::asr_router::run_local_worker(
                                            &state,
                                            state.default_worker_engine,
                                            &sess.pcm_samples,
                                            hotwords,
                                        )
                                        .await
                                    } else {
                                        (String::new(), "unavailable".to_string())
                                    };
                                    (text, engine_used, state.local_asr_ready)
                                } else {
                                    if let Some(ft) = sess.forward_task.take() {
                                        ft.abort();
                                    }
                                    let routed = transcribe_routed(
                                        &state,
                                        &sess.pcm_samples,
                                        hotwords,
                                        None,
                                    )
                                    .await;
                                    (routed.text, routed.asr_model, routed.degraded_to_local)
                                };

                            let style_mode = cfg_snapshot
                                .styles
                                .app_overrides
                                .get(&sess.scene.app_id)
                                .copied()
                                .unwrap_or(cfg_snapshot.styles.default_mode);
                            let cleaned = clean_with_style(
                                &verbatim_raw,
                                style_mode,
                                &mem_snapshot,
                                &StyleOptions {
                                    simplified_chinese: cfg_snapshot.memory.simplified_chinese,
                                    is_terminal: is_terminal_app_id(&sess.scene.app_id),
                                    punctuation_mode: cfg_snapshot.styles.punctuation_mode,
                                },
                            );
                            let now_iso =
                                Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                            let utt = DoraVoiceUtterance {
                                schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
                                id: sess.utterance_id,
                                t_start: sess.t_start.clone(),
                                t_end: t_end.clone(),
                                ingested_at: now_iso.clone(),
                                duration_ms,
                                device: sess.device.unwrap_or(UtteranceDevice {
                                    kind: UtteranceDeviceKind::DesktopWeb,
                                    model: "WebSocket".to_string(),
                                    device_id: None,
                                }),
                                output_action,
                                scene: sess.scene,
                                verbatim_raw: verbatim_raw.clone(),
                                clean_text: cleaned.text.clone(),
                                removed_fillers: cleaned.removed_fillers,
                                cues: UtteranceCues::default(),
                                segments: if verbatim_raw.is_empty() {
                                    Vec::new()
                                } else {
                                    vec![UtteranceSegment {
                                        t0_ms: 0,
                                        t1_ms: duration_ms,
                                        t_abs_start: sess.t_start,
                                        t_abs_end: t_end,
                                        raw: verbatim_raw.clone(),
                                        clean: cleaned.text.clone(),
                                    }]
                                },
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
                                    capture_profile: None,
                                    is_preview_audio: true,
                                },
                                derivation: Some(UtteranceDerivation {
                                    asr_model,
                                    refine_model: "deterministic".to_string(),
                                    derived_at: now_iso,
                                    revision: 1,
                                }),
                                redacted_count: 0,
                                style_mode: Some(style_mode),
                                memory_replacements: cleaned.memory_replacements,
                            };

                            let ogg_opt = if !sess.pcm_samples.is_empty() {
                                encode_canonical_48k_ogg_opus(&sess.pcm_samples, 16_000).ok()
                            } else {
                                None
                            };
                            let uid_for_err = utt.id.clone();
                            match state.storage.insert_utterance(utt, ogg_opt.as_deref(), None) {
                                Ok(outcome) => {
                                    let _ = append_speech_event(&state.paths, &outcome.utterance);
                                    if let Ok(stats) = state.storage.get_stats() {
                                        let fin = json!({
                                            "type": "final",
                                            "utterance": redact_utterance(outcome.utterance, false),
                                            "stats": stats,
                                            "degraded_to_local": degraded_to_local,
                                            "emitted_at_ms": Utc::now().timestamp_millis(),
                                        });
                                        let _ = sender
                                            .lock()
                                            .await
                                            .send(Message::Text(fin.to_string().into()))
                                            .await;
                                    }
                                }
                                Err(err) => {
                                    tracing::error!("WS insert_utterance failed for {uid_for_err}: {err}");
                                    let err_frame = json!({
                                        "type": "error",
                                        "utterance_id": uid_for_err,
                                        "code": "storage_failed",
                                        "message": err.to_string(),
                                        "fatal": true,
                                    });
                                    let _ = sender
                                        .lock()
                                        .await
                                        .send(Message::Text(err_frame.to_string().into()))
                                        .await;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    // Structured cleanup on disconnect so orphaned cloud streams / forward tasks never leak.
    if let Some(sess) = active.take() {
        sess.local_preview_cancelled.store(true, Ordering::Release);
        if let Some(stream) = sess.live_stream {
            stream.cancel().await;
        }
        if let Some(ft) = sess.forward_task {
            ft.abort();
        }
    }
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

async fn handle_static_fallback(State(state): State<Arc<GatewayState>>, req: Request) -> Response {
    let req_path = req.uri().path();
    if req_path.starts_with("/api/") || req_path == "/ws" {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "not_found" })),
        )
            .into_response();
    }

    let Some(dist_dir) = &state.web_dist_dir else {
        return (StatusCode::OK, "DoraVoice Gateway Running").into_response();
    };
    let Ok(canon_dist) = fs::canonicalize(dist_dir) else {
        return (StatusCode::OK, "DoraVoice Gateway Running").into_response();
    };

    let rel = if req_path == "/" {
        "index.html"
    } else {
        req_path.trim_start_matches('/')
    };
    let candidate = canon_dist.join(rel);
    if let Ok(canon_file) = fs::canonicalize(&candidate) {
        if canon_file.starts_with(&canon_dist) && canon_file.is_file() {
            if let Ok(bytes) = fs::read(&canon_file) {
                return (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, mime_for_path(&canon_file))],
                    bytes,
                )
                    .into_response();
            }
        }
    }

    let index = canon_dist.join("index.html");
    if let Ok(bytes) = fs::read(&index) {
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            bytes,
        )
            .into_response();
    }

    (StatusCode::NOT_FOUND, "Not Found").into_response()
}

#[derive(Serialize, Deserialize)]
pub struct GatewayInfo {
    #[serde(rename = "baseUrl")]
    pub base_url: String,
    #[serde(rename = "wsUrl")]
    pub ws_url: String,
    pub token: String,
}
