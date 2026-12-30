use axum::body::{to_bytes, Body};
use axum::extract::ws::{Message as AxumWsMsg, WebSocket, WebSocketUpgrade};
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::routing::get;
use axum::Router;
use doravoice_desktop::asr_router::transcribe_routed;
use doravoice_desktop::engine_supervisor::{EngineSupervisor, SupervisorConfig};
use doravoice_desktop::engines::{DashScopeClient, DashScopePartialEvent};
use doravoice_desktop::gateway::{build_router, GatewayState};
use doravoice_desktop::ipc::DesktopPlatform;
use dv_core::config::{AsrMode, DoraVoiceConfig};
use dv_core::memory::MemoryStore;
use dv_core::paths::DoraVoicePaths;
use dv_core::protocol::WorkerEngineKind;
use dv_core::storage::SqliteStorageEngine;
use dv_os::{ActiveAppContext, AppAndVault, CaretBounds, InputAndPasteTx, PasteResult};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tower::ServiceExt;

struct MockPlatform {
    secrets: Mutex<HashMap<String, String>>,
}

impl MockPlatform {
    fn new(initial_key: Option<&str>) -> Self {
        let mut map = HashMap::new();
        if let Some(k) = initial_key {
            map.insert("dashscope_api_key".to_string(), k.to_string());
        }
        Self {
            secrets: Mutex::new(map),
        }
    }
}

impl InputAndPasteTx for MockPlatform {
    fn is_secure_input_active(&self) -> bool {
        false
    }
    fn paste_with_receipt(&self, _text: &str, _timeout: Duration) -> Result<PasteResult, String> {
        Ok(PasteResult::ReceiptConfirmed { receipt_ms: 1.0 })
    }
}

impl AppAndVault for MockPlatform {
    fn frontmost_app(&self) -> Option<ActiveAppContext> {
        None
    }
    fn caret_bounds(&self) -> Option<CaretBounds> {
        None
    }
    fn write_secret(&self, key: &str, value: &str) -> Result<(), String> {
        self.secrets
            .lock()
            .unwrap()
            .insert(key.to_string(), value.to_string());
        Ok(())
    }
    fn read_secret(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.secrets.lock().unwrap().get(key).cloned())
    }
}

async fn spawn_mock_dashscope_ws(
    expected_token: String,
    fail_mode: bool,
) -> (String, Arc<AtomicBool>, tokio::task::JoinHandle<()>) {
    let saw_auth = Arc::new(AtomicBool::new(false));
    let saw_auth_srv = Arc::clone(&saw_auth);

    let router = Router::new().route(
        "/api-ws/v1/inference",
        get(move |headers: HeaderMap, ws: WebSocketUpgrade| {
            let saw_auth_srv = Arc::clone(&saw_auth_srv);
            let expected_token = expected_token.clone();
            async move {
                let auth_ok = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s == format!("Bearer {expected_token}"))
                    .unwrap_or(false);
                saw_auth_srv.store(auth_ok, Ordering::Release);
                ws.on_upgrade(move |socket| mock_dashscope_session(socket, fail_mode))
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (
        format!("ws://{addr}/api-ws/v1/inference"),
        saw_auth,
        handle,
    )
}

async fn mock_dashscope_session(socket: WebSocket, fail_mode: bool) {
    let (mut tx, mut rx) = socket.split();
    let mut pcm_bytes_received = 0usize;
    let mut task_id = String::new();

    while let Some(Ok(msg)) = rx.next().await {
        match msg {
            AxumWsMsg::Text(txt) => {
                let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                    continue;
                };
                let action = val
                    .pointer("/header/action")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if action == "run-task" {
                    task_id = val
                        .pointer("/header/task_id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if fail_mode {
                        let fail = json!({
                            "header": { "event": "task-failed", "task_id": task_id },
                            "payload": { "code": "InvalidApiKey", "message": "bad key sk-secretleak999" }
                        });
                        let _ = tx.send(AxumWsMsg::Text(fail.to_string().into())).await;
                        break;
                    }
                    let started = json!({
                        "header": { "event": "task-started", "task_id": task_id },
                        "payload": {}
                    });
                    let _ = tx.send(AxumWsMsg::Text(started.to_string().into())).await;
                } else if action == "finish-task" {
                    let partial = json!({
                        "header": { "event": "result-generated", "task_id": task_id },
                        "payload": {
                            "output": {
                                "sentence": {
                                    "sentence_id": 1,
                                    "text": "你好百炼",
                                    "begin_time": 0,
                                    "end_time": 200,
                                    "sentence_end": false
                                }
                            }
                        }
                    });
                    let _ = tx.send(AxumWsMsg::Text(partial.to_string().into())).await;

                    let final_text = format!("你好阿里云百炼({}B)", pcm_bytes_received);
                    let final_ev = json!({
                        "header": { "event": "result-generated", "task_id": task_id },
                        "payload": {
                            "output": {
                                "sentence": {
                                    "sentence_id": 1,
                                    "text": final_text,
                                    "begin_time": 0,
                                    "end_time": 500,
                                    "sentence_end": true
                                }
                            }
                        }
                    });
                    let _ = tx.send(AxumWsMsg::Text(final_ev.to_string().into())).await;

                    let done = json!({
                        "header": { "event": "task-finished", "task_id": task_id },
                        "payload": {}
                    });
                    let _ = tx.send(AxumWsMsg::Text(done.to_string().into())).await;
                    break;
                }
            }
            AxumWsMsg::Binary(bin) => {
                pcm_bytes_received += bin.len();
                // Emit a live partial immediately upon receiving audio (before finish-task!)
                if !fail_mode && !task_id.is_empty() {
                    let live_partial = json!({
                        "header": { "event": "result-generated", "task_id": task_id },
                        "payload": {
                            "output": {
                                "sentence": {
                                    "sentence_id": 1,
                                    "text": format!("流式识别中({pcm_bytes_received}B)"),
                                    "begin_time": 0,
                                    "end_time": 120,
                                    "sentence_end": false
                                }
                            }
                        }
                    });
                    let _ = tx.send(AxumWsMsg::Text(live_partial.to_string().into())).await;
                }
            }
            AxumWsMsg::Close(_) => break,
            _ => {}
        }
    }
}

fn build_test_state(
    tmp: &tempfile::TempDir,
    ws_url: &str,
    api_key: Option<&str>,
    mode: AsrMode,
) -> Arc<GatewayState> {
    let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
    paths.ensure_layout().unwrap();
    let storage = Arc::new(SqliteStorageEngine::open(paths.clone()).unwrap());
    let mut cfg = DoraVoiceConfig::default();
    cfg.asr.mode = mode;
    cfg.asr.dashscope_ws_url = Some(ws_url.to_string());
    cfg.asr.dashscope_model = Some("qwen-audio-3.1-asr-flash-message".to_string());
    let supervisor = Arc::new(EngineSupervisor::new(SupervisorConfig {
        worker_exe: PathBuf::from(env!("CARGO_BIN_EXE_doravoice")),
        extra_args: Vec::new(),
        idle_timeout: Duration::from_secs(60),
        max_active_workers: 1,
        auto_cpu_fallback: true,
    }));
    let platform: Arc<dyn DesktopPlatform> = Arc::new(MockPlatform::new(api_key));

    Arc::new(GatewayState {
        paths,
        storage,
        config: Arc::new(RwLock::new(cfg)),
        config_write_lock: Arc::new(Mutex::new(())),
        memory: Arc::new(RwLock::new(MemoryStore::default_demo_memory())),
        memory_write_lock: Arc::new(Mutex::new(())),
        supervisor,
        platform: platform as Arc<dyn AppAndVault>,
        token: "gw-test-tok".to_string(),
        web_dist_dir: None,
        default_worker_engine: WorkerEngineKind::Stub,
        local_model_dir: None,
        local_binary_ready: false,
        local_asr_ready: true,
        allow_loopback_ws: true,
        dashscope_circuit: Arc::new(RwLock::new(
            doravoice_desktop::asr_router::DashScopeCircuitState::default(),
        )),
        cpu_only: Arc::new(RwLock::new(false)),
        overlay_notifier: None,
        utterance_settled_notifier: None,
        audio_cues: None,
        tray_sound_sync: None,
        skill_report: Arc::new(RwLock::new(None)),
        ws_semaphore: Arc::new(tokio::sync::Semaphore::new(4)),
    })
}

#[tokio::test]
async fn dashscope_roundtrip_streams_chunks_and_partials() {
    let key = "sk-test-bailian-123456";
    let (ws_url, saw_auth, _srv) = spawn_mock_dashscope_ws(key.to_string(), false).await;

    let client = DashScopeClient::new(
        Some(&ws_url),
        Some("qwen-audio-3.1-asr-flash-message"),
        key,
    )
    .unwrap();

    // 200ms @ 16kHz = 3200 f32 samples = 6400 PCM16 bytes
    let pcm = vec![0.1f32; 3200];
    let (tx, mut rx) = mpsc::unbounded_channel::<DashScopePartialEvent>();
    let out = client.transcribe_pcm(&pcm, Some(tx)).await.unwrap();

    assert!(saw_auth.load(Ordering::Acquire));
    assert_eq!(out.text, "你好阿里云百炼(6400B)");
    assert_eq!(out.segments.len(), 1);
    assert_eq!(out.model, "qwen-audio-3.1-asr-flash-message");

    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(
        events
            .iter()
            .any(|e| !e.is_endpoint && e.text.contains("流式识别中(")),
        "expected live streaming partial before finish-task, got: {events:?}"
    );
    assert!(
        events.iter().any(|e| !e.is_endpoint && e.text == "你好百炼"),
        "expected intermediate partial '你好百炼', got: {events:?}"
    );
    let last = events.last().expect("at least one final event");
    assert!(last.is_endpoint);
    assert!(last.already_polished);
}

#[tokio::test]
async fn dashscope_failure_sanitizes_secret_and_falls_back_to_local_worker() {
    let key = "sk-test-fail-999999";
    let (ws_url, _saw_auth, _srv) = spawn_mock_dashscope_ws(key.to_string(), true).await;
    let tmp = tempfile::tempdir().unwrap();
    let state = build_test_state(&tmp, &ws_url, Some(key), AsrMode::DashscopeQwen31);

    let pcm = vec![0.2f32; 3200];
    let routed = transcribe_routed(&state, &pcm, vec!["Qwen".to_string()], None).await;

    assert!(routed.degraded_to_local);
    assert!(routed.asr_model.contains("stub"));
    assert!(routed.text.contains("stub:zh:3200samples"));
    let reason = routed.fallback_reason.unwrap_or_default();
    assert!(!reason.contains("sk-secretleak999"));
    assert!(reason.contains("InvalidApiKey"));

    let last_err = doravoice_desktop::asr_router::dashscope_circuit_snapshot(
        &state.dashscope_circuit,
    )
    .1
    .unwrap();
    assert!(!last_err.contains("sk-secretleak999"));
}

#[tokio::test]
async fn dashscope_stream_surfaces_task_failed_immediately() {
    let key = "sk-test-arrearage-123456";
    let (mock_ws_url, _saw_auth, _srv) = spawn_mock_dashscope_ws(key.to_string(), true).await;
    let client = DashScopeClient::new(
        Some(&mock_ws_url),
        Some("qwen-audio-3.1-asr-flash-message"),
        key,
    )
    .unwrap();

    // Create a mock WS that accepts run-task with task-started then immediately emits Arrearage + close.
    let ws_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let ws_hits_cb = Arc::clone(&ws_hits);
    let router = Router::new().route(
        "/api-ws/v1/inference",
        get(move |ws: WebSocketUpgrade| {
            let hits = Arc::clone(&ws_hits_cb);
            async move {
                hits.fetch_add(1, Ordering::AcqRel);
                ws.on_upgrade(|socket| async move {
                let (mut tx, mut rx) = socket.split();
                while let Some(Ok(msg)) = rx.next().await {
                    if let AxumWsMsg::Text(txt) = msg {
                        let v: Value = serde_json::from_str(&txt).unwrap_or_default();
                        if v.pointer("/header/action").and_then(Value::as_str) == Some("run-task") {
                            let tid = v
                                .pointer("/header/task_id")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let started = json!({ "header": { "event": "task-started", "task_id": tid }, "payload": {} });
                            let _ = tx.send(AxumWsMsg::Text(started.to_string().into())).await;
                            let fail = json!({
                                "header": {
                                    "event": "task-failed",
                                    "task_id": tid,
                                    "error_code": "Arrearage",
                                    "error_message": "Access denied, please make sure your account is in good standing."
                                },
                                "payload": {}
                            });
                            let _ = tx.send(AxumWsMsg::Text(fail.to_string().into())).await;
                            let _ = tx.close().await;
                            break;
                        }
                    }
                }
            })
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _arr_srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let arr_url = format!("ws://{addr}/api-ws/v1/inference");
    let arr_client = DashScopeClient::new(
        Some(&arr_url),
        Some("qwen-audio-3.1-asr-flash-message"),
        key,
    )
    .unwrap();
    let (ptx, _prx) = mpsc::unbounded_channel();
    let mut sess = arr_client.start_stream(ptx).await.unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let t0 = std::time::Instant::now();
    let err = sess.send_pcm16_bytes(&vec![0u8; 3200]).await.unwrap_err();
    let msg = err.sanitized_message(key);
    assert!(
        t0.elapsed() < Duration::from_millis(500),
        "expected fast fail < 500ms, got {:?}",
        t0.elapsed()
    );
    assert!(msg.contains("Arrearage"), "expected Arrearage error, got: {msg}");
    assert!(
        doravoice_desktop::engines::is_hard_cloud_error(&msg),
        "Arrearage must trip circuit breaker"
    );

    // Also verify circuit breaker skips a second cloud attempt immediately.
    let tmp = tempfile::tempdir().unwrap();
    let state = build_test_state(&tmp, &arr_url, Some(key), AsrMode::DashscopeQwen31);
    let epoch = doravoice_desktop::asr_router::dashscope_circuit_epoch(&state.dashscope_circuit);
    let seq = doravoice_desktop::asr_router::next_cloud_req_seq();
    doravoice_desktop::asr_router::record_dashscope_failure(&state, epoch, seq, msg);
    assert!(doravoice_desktop::asr_router::is_dashscope_circuit_open(
        &state.dashscope_circuit
    ));
    let t1 = std::time::Instant::now();
    let routed = transcribe_routed(&state, &vec![0.1f32; 3200], vec![], None).await;
    assert!(routed.degraded_to_local);
    assert!(routed.asr_model.contains("stub"));
    assert_eq!(
        ws_hits.load(Ordering::Acquire),
        1,
        "circuit breaker must skip second cloud connection"
    );
    assert!(t1.elapsed() < Duration::from_secs(5));
    drop(client);
}

#[tokio::test]
async fn gateway_settings_asr_test_endpoint_verifies_mock_ws() {
    let key = "sk-test-conn-abcdef";
    let (ws_url, saw_auth, _srv) = spawn_mock_dashscope_ws(key.to_string(), false).await;
    let tmp = tempfile::tempdir().unwrap();
    let state = build_test_state(&tmp, &ws_url, Some(key), AsrMode::DashscopeQwen31);
    let app = build_router(state);

    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/settings/asr/test")
        .header(header::AUTHORIZATION, "Bearer gw-test-tok")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["ok"], true);
    assert_eq!(json["provider"], "dashscope");
    assert_eq!(json["model"], "qwen-audio-3.1-asr-flash-message");
    assert!(saw_auth.load(Ordering::Acquire));
}

#[tokio::test]
async fn gateway_ws_emits_live_dashscope_provisional_before_stop() {
    use doravoice_desktop::gateway::start_gateway;
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::Message as TungMsg;

    let key = "sk-test-live-stream-123456";
    let (mock_ws_url, _saw_auth, _srv) = spawn_mock_dashscope_ws(key.to_string(), false).await;
    let tmp = tempfile::tempdir().unwrap();
    let state = build_test_state(&tmp, &mock_ws_url, Some(key), AsrMode::DashscopeQwen31);
    let gw = start_gateway("127.0.0.1:0".parse().unwrap(), Arc::clone(&state))
        .await
        .unwrap();

    let url = format!("{}?token=gw-test-tok", gw.ws_url);
    let (mut ws, _) = connect_async(url).await.unwrap();

    // 1. Expect auth_ok
    let auth_txt = ws.next().await.unwrap().unwrap().into_text().unwrap();
    let auth_val: Value = serde_json::from_str(&auth_txt).unwrap();
    assert_eq!(auth_val["type"], "auth_ok");

    // 2. Send start, then binary PCM chunk (WITHOUT sending stop!)
    let start = json!({
        "type": "start",
        "utterance_id": "utt_livestream0001"
    });
    ws.send(TungMsg::Text(start.to_string().into())).await.unwrap();
    // Wait briefly so the live Bailian session completes run-task handshake, then send audio
    tokio::time::sleep(Duration::from_millis(80)).await;
    ws.send(TungMsg::Binary(vec![0u8; 3200].into())).await.unwrap();

    // 3. Assert session_started arrives first, then provisional frame arrives BEFORE stop is ever sent!
    let started_raw = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .expect("timed out waiting for session_started")
        .unwrap()
        .unwrap()
        .into_text()
        .unwrap();
    let started_val: Value = serde_json::from_str(&started_raw).unwrap();
    assert_eq!(started_val["type"], "session_started");
    assert_eq!(started_val["utterance_id"], "utt_livestream0001");

    let prov_raw = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .expect("timed out waiting for live provisional before stop")
        .unwrap()
        .unwrap()
        .into_text()
        .unwrap();
    let prov_val: Value = serde_json::from_str(&prov_raw).unwrap();
    assert_eq!(prov_val["type"], "provisional");
    assert!(
        prov_val["provisional_text"]
            .as_str()
            .unwrap_or("")
            .contains("流式识别中(3200B)"),
        "unexpected provisional frame: {prov_val}"
    );

    // 4. Now send stop and expect final frame
    let stop = json!({ "type": "stop" });
    ws.send(TungMsg::Text(stop.to_string().into())).await.unwrap();

    let mut saw_final = false;
    while let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(3), ws.next()).await {
        if let TungMsg::Text(txt) = msg {
            let v: Value = serde_json::from_str(&txt).unwrap();
            if v["type"] == "final" {
                assert_eq!(v["utterance"]["id"], "utt_livestream0001");
                assert!(v["utterance"]["audio"]["bytes"].as_u64().unwrap_or(0) > 0);
                saw_final = true;
                break;
            }
        }
    }
    assert!(saw_final, "expected final frame after stop");
}

#[tokio::test]
async fn custom_ws_url_without_explicit_key_refuses_desktop_keychain_key() {
    let key = "sk-desktop-secret-do-not-leak";
    let (mock_ws_url, saw_auth, _srv) = spawn_mock_dashscope_ws(key.to_string(), false).await;
    let tmp = tempfile::tempdir().unwrap();
    // Save official/empty ws_url so mock_ws_url is treated as an unapproved override
    let state = build_test_state(
        &tmp,
        "wss://dashscope.aliyuncs.com/api-ws/v1/inference",
        Some(key),
        AsrMode::DashscopeQwen31,
    );
    let app = build_router(state);

    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/settings/asr/test")
        .header(header::AUTHORIZATION, "Bearer gw-test-tok")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "dashscope_ws_url": mock_ws_url }).to_string(),
        ))
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["error"], "custom_ws_url_requires_explicit_api_key");
    assert!(!saw_auth.load(Ordering::Acquire));
}

#[tokio::test]
async fn draft_override_connection_test_does_not_clear_open_production_circuit() {
    let prod_key = "sk-prod-arrearage-key";
    let draft_key = "sk-draft-working-key";
    let (mock_ws_url, _saw_auth, _srv) = spawn_mock_dashscope_ws(draft_key.to_string(), false).await;
    let tmp = tempfile::tempdir().unwrap();
    let state = build_test_state(&tmp, &mock_ws_url, Some(prod_key), AsrMode::DashscopeQwen31);
    let epoch = doravoice_desktop::asr_router::dashscope_circuit_epoch(&state.dashscope_circuit);
    let seq = doravoice_desktop::asr_router::next_cloud_req_seq();
    doravoice_desktop::asr_router::record_dashscope_failure(
        &state,
        epoch,
        seq,
        "Arrearage: account overdue".to_string(),
    );
    assert!(doravoice_desktop::asr_router::is_dashscope_circuit_open(
        &state.dashscope_circuit
    ));

    let app = build_router(Arc::clone(&state));
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/settings/asr/test")
        .header(header::AUTHORIZATION, "Bearer gw-test-tok")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "dashscope_api_key": draft_key, "dashscope_ws_url": mock_ws_url }).to_string(),
        ))
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    // Production circuit MUST remain open after a draft test
    assert!(doravoice_desktop::asr_router::is_dashscope_circuit_open(
        &state.dashscope_circuit
    ));
}

#[tokio::test]
async fn dashscope_close_after_partial_without_task_finished_returns_closed_early() {
    let key = "sk-test-early-close-123";
    let router = Router::new().route(
        "/api-ws/v1/inference",
        get(|ws: WebSocketUpgrade| async move {
            ws.on_upgrade(|socket| async move {
                let (mut tx, mut rx) = socket.split();
                while let Some(Ok(msg)) = rx.next().await {
                    if let AxumWsMsg::Text(txt) = msg {
                        let v: Value = serde_json::from_str(&txt).unwrap_or_default();
                        match v.pointer("/header/action").and_then(Value::as_str) {
                            Some("run-task") => {
                                let tid = v.pointer("/header/task_id").and_then(Value::as_str).unwrap_or("");
                                let _ = tx
                                    .send(AxumWsMsg::Text(
                                        json!({ "header": { "event": "task-started", "task_id": tid }, "payload": {} }).to_string().into(),
                                    ))
                                    .await;
                            }
                            Some("finish-task") => {
                                let tid = v.pointer("/header/task_id").and_then(Value::as_str).unwrap_or("");
                                let _ = tx
                                    .send(AxumWsMsg::Text(
                                        json!({
                                            "header": { "event": "result-generated", "task_id": tid },
                                            "payload": { "output": { "sentence": { "text": "前半句未完成", "sentence_end": false } } }
                                        }).to_string().into(),
                                    ))
                                    .await;
                                // Close WITHOUT sending task-finished!
                                let _ = tx.close().await;
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            })
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let ws_url = format!("ws://{addr}/api-ws/v1/inference");
    let client = DashScopeClient::new(Some(&ws_url), Some("qwen-audio-3.1-asr-flash-message"), key).unwrap();
    let (ptx, _prx) = mpsc::unbounded_channel();
    let mut sess = client.start_stream(ptx).await.unwrap();
    sess.send_pcm16_bytes(&vec![0u8; 3200]).await.unwrap();
    let err = sess.finish().await.unwrap_err();
    assert!(
        err.to_string().to_lowercase().contains("closed") || err.to_string().contains("提前关闭"),
        "expected ClosedEarly error when task-finished is missing, got: {err}"
    );
}

#[tokio::test]
async fn round2_dashscope_url_policy_req_seq_and_task_id_mismatch() {
    use doravoice_desktop::engines::is_official_dashscope_wss_url;

    // 1. Strict exact official host + Bailian MaaS workspace host + port 443 policy
    assert!(is_official_dashscope_wss_url(
        "wss://dashscope.aliyuncs.com/api-ws/v1/inference"
    ));
    assert!(is_official_dashscope_wss_url(
        "wss://dashscope-intl.aliyuncs.com:443/api-ws/v1/inference"
    ));
    assert!(is_official_dashscope_wss_url(
        "wss://llm-exampleworkspace.cn-beijing.maas.aliyuncs.com/api-ws/v1/inference"
    ));
    assert!(is_official_dashscope_wss_url(
        "wss://llm-exampleworkspace.cn-beijing.maas.aliyuncs.com/api-ws/v1/realtime"
    ));
    assert!(is_official_dashscope_wss_url(
        "wss://llm-exampleworkspace.cn-beijing.maas.aliyuncs.com:443/api-ws/v1/realtime"
    ));
    assert!(!is_official_dashscope_wss_url(
        "wss://evil.aliyuncs.com/api-ws/v1/inference"
    ));
    assert!(!is_official_dashscope_wss_url(
        "wss://dashscope.aliyuncs.com:8443/api-ws/v1/inference"
    ));
    assert!(!is_official_dashscope_wss_url(
        "wss://a.b.c.maas.aliyuncs.com/api-ws/v1/realtime"
    ));
    assert!(!is_official_dashscope_wss_url(
        "wss://maas.aliyuncs.com/api-ws/v1/realtime"
    ));
    assert!(!is_official_dashscope_wss_url(
        "wss://-bad.cn-beijing.maas.aliyuncs.com/api-ws/v1/realtime"
    ));
    assert!(!is_official_dashscope_wss_url(
        "wss://llm-exampleworkspace.cn-beijing.maas.aliyuncs.com:8443/api-ws/v1/realtime"
    ));
    assert!(DashScopeClient::new_for_system_key(
        Some("ws://127.0.0.1:12345/ws"),
        None,
        "sk-system",
        false,
    )
    .is_err());

    // 2. Stale req_seq clear cannot wipe a newer hard failure in the same epoch
    let tmp = tempfile::tempdir().unwrap();
    let state = build_test_state(
        &tmp,
        "ws://127.0.0.1:12345/ws",
        Some("sk-prod"),
        AsrMode::DashscopeQwen31,
    );
    let epoch = doravoice_desktop::asr_router::dashscope_circuit_epoch(&state.dashscope_circuit);
    let old_seq = doravoice_desktop::asr_router::next_cloud_req_seq();
    let new_seq = doravoice_desktop::asr_router::next_cloud_req_seq();
    doravoice_desktop::asr_router::record_dashscope_failure(
        &state,
        epoch,
        new_seq,
        "Arrearage: overdue".to_string(),
    );
    doravoice_desktop::asr_router::clear_dashscope_failure(&state, epoch, old_seq);
    assert!(doravoice_desktop::asr_router::is_dashscope_circuit_open(
        &state.dashscope_circuit
    ));

    // 3. Mismatched task_id from server fails transcribe_pcm
    let key = "sk-mismatch-key";
    let router = Router::new().route(
        "/api-ws/v1/inference",
        get(move |ws: WebSocketUpgrade| async move {
            ws.on_upgrade(|socket| async move {
                let (mut tx, mut rx) = socket.split();
                while let Some(Ok(msg)) = rx.next().await {
                    if let AxumWsMsg::Text(txt) = msg {
                        let v: Value = serde_json::from_str(&txt).unwrap_or_default();
                        match v.pointer("/header/action").and_then(Value::as_str) {
                            Some("run-task") => {
                                let tid = v.pointer("/header/task_id").and_then(Value::as_str).unwrap_or("");
                                let _ = tx
                                    .send(AxumWsMsg::Text(
                                        json!({ "header": { "event": "task-started", "task_id": tid }, "payload": {} })
                                            .to_string()
                                            .into(),
                                    ))
                                    .await;
                            }
                            Some("finish-task") => {
                                let _ = tx
                                    .send(AxumWsMsg::Text(
                                        json!({
                                            "header": { "event": "task-finished", "task_id": "wrong-task-id" },
                                            "payload": { "output": { "sentence": { "text": "spoofed", "sentence_end": true } } }
                                        })
                                        .to_string()
                                        .into(),
                                    ))
                                    .await;
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            })
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let ws_url = format!("ws://{addr}/api-ws/v1/inference");
    let client =
        DashScopeClient::new(Some(&ws_url), Some("qwen-audio-3.1-asr-flash-message"), key).unwrap();
    let err = client
        .transcribe_pcm(&vec![0.1f32; 3200], None)
        .await
        .expect_err("mismatched task_id must fail");
    assert!(matches!(
        err,
        doravoice_desktop::engines::DashScopeError::Protocol(_)
    ));
}

#[tokio::test]
async fn dashscope_phase1_ignores_mismatched_task_id_frames() {
    let key = "sk-phase1-mismatch-key";
    let router = Router::new().route(
        "/api-ws/v1/inference",
        get(move |ws: WebSocketUpgrade| async move {
            ws.on_upgrade(|socket| async move {
                let (mut tx, mut rx) = socket.split();
                let mut active_tid = String::new();
                while let Some(Ok(msg)) = rx.next().await {
                    if let AxumWsMsg::Text(txt) = msg {
                        let v: Value = serde_json::from_str(&txt).unwrap_or_default();
                        match v.pointer("/header/action").and_then(Value::as_str) {
                            Some("run-task") => {
                                active_tid = v
                                    .pointer("/header/task_id")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                // Send spoofed task-failed with mismatched task_id first!
                                let spoof = json!({
                                    "header": {
                                        "event": "task-failed",
                                        "task_id": "wrong-phase1-task-id",
                                        "error_code": "Spoofed",
                                        "error_message": "should be ignored"
                                    },
                                    "payload": {}
                                });
                                let _ = tx.send(AxumWsMsg::Text(spoof.to_string().into())).await;
                                let started = json!({
                                    "header": { "event": "task-started", "task_id": active_tid },
                                    "payload": {}
                                });
                                let _ = tx.send(AxumWsMsg::Text(started.to_string().into())).await;
                            }
                            Some("finish-task") => {
                                let final_ev = json!({
                                    "header": { "event": "result-generated", "task_id": active_tid },
                                    "payload": {
                                        "output": {
                                            "sentence": {
                                                "text": "ok-after-spoof",
                                                "begin_time": 0,
                                                "end_time": 200,
                                                "sentence_end": true
                                            }
                                        }
                                    }
                                });
                                let _ = tx.send(AxumWsMsg::Text(final_ev.to_string().into())).await;
                                let done = json!({
                                    "header": { "event": "task-finished", "task_id": active_tid },
                                    "payload": {}
                                });
                                let _ = tx.send(AxumWsMsg::Text(done.to_string().into())).await;
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            })
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let ws_url = format!("ws://{addr}/api-ws/v1/inference");
    let client =
        DashScopeClient::new(Some(&ws_url), Some("qwen-audio-3.1-asr-flash-message"), key).unwrap();

    // 1. transcribe_pcm ignores mismatched Phase 1 task-failed
    let out = client.transcribe_pcm(&vec![0.1f32; 3200], None).await.unwrap();
    assert_eq!(out.text, "ok-after-spoof");

    // 2. start_stream ignores mismatched Phase 1 task-failed
    let (ptx, _prx) = mpsc::unbounded_channel();
    let sess = client.start_stream(ptx).await.unwrap();
    let stream_out = sess.finish().await.unwrap();
    assert_eq!(stream_out.text, "ok-after-spoof");
}

#[tokio::test]
async fn dashscope_realtime_protocol_roundtrip_and_error_handling() {
    use axum::extract::Query;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;

    let key = "sk-test-realtime-123456";
    let saw_auth = Arc::new(AtomicBool::new(false));
    let saw_beta = Arc::new(AtomicBool::new(false));
    let saw_model = Arc::new(AtomicBool::new(false));
    let saw_commit_then_finish = Arc::new(AtomicBool::new(false));
    let fail_mode = Arc::new(AtomicBool::new(false));

    let saw_auth_srv = Arc::clone(&saw_auth);
    let saw_beta_srv = Arc::clone(&saw_beta);
    let saw_model_srv = Arc::clone(&saw_model);
    let saw_ctf_srv = Arc::clone(&saw_commit_then_finish);
    let fail_mode_srv = Arc::clone(&fail_mode);

    let router = Router::new().route(
        "/api-ws/v1/realtime",
        get(
            move |headers: HeaderMap,
                  Query(q): Query<HashMap<String, String>>,
                  ws: WebSocketUpgrade| {
                let saw_auth_srv = Arc::clone(&saw_auth_srv);
                let saw_beta_srv = Arc::clone(&saw_beta_srv);
                let saw_model_srv = Arc::clone(&saw_model_srv);
                let saw_ctf_srv = Arc::clone(&saw_ctf_srv);
                let fail_mode_srv = Arc::clone(&fail_mode_srv);
                async move {
                    if headers
                        .get(header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        == Some(&format!("Bearer {key}"))
                    {
                        saw_auth_srv.store(true, Ordering::Release);
                    }
                    if headers
                        .get("openai-beta")
                        .and_then(|v| v.to_str().ok())
                        == Some("realtime=v1")
                    {
                        saw_beta_srv.store(true, Ordering::Release);
                    }
                    if q.get("model").map(String::as_str) == Some("qwen3-asr-flash-realtime") {
                        saw_model_srv.store(true, Ordering::Release);
                    }
                    let should_fail = fail_mode_srv.load(Ordering::Acquire);
                    ws.on_upgrade(move |socket| async move {
                        let (mut tx, mut rx) = socket.split();
                        let created = json!({ "type": "session.created", "session": {} });
                        let _ = tx.send(AxumWsMsg::Text(created.to_string().into())).await;

                        let mut pcm_bytes_received = 0usize;
                        let mut saw_commit = false;

                        while let Some(Ok(msg)) = rx.next().await {
                            let AxumWsMsg::Text(txt) = msg else {
                                continue;
                            };
                            let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                                continue;
                            };
                            match val.get("type").and_then(Value::as_str).unwrap_or("") {
                                "session.update" => {
                                    if should_fail {
                                        let err_ev = json!({
                                            "type": "error",
                                            "error": {
                                                "code": "Arrearage",
                                                "message": format!("Access denied for {key}")
                                            }
                                        });
                                        let _ = tx
                                            .send(AxumWsMsg::Text(err_ev.to_string().into()))
                                            .await;
                                        let _ = tx.close().await;
                                        break;
                                    }
                                    let updated = json!({ "type": "session.updated", "session": {} });
                                    let _ = tx
                                        .send(AxumWsMsg::Text(updated.to_string().into()))
                                        .await;
                                }
                                "input_audio_buffer.append" => {
                                    if let Some(b64) = val.get("audio").and_then(Value::as_str) {
                                        if let Ok(decoded) = BASE64.decode(b64) {
                                            pcm_bytes_received += decoded.len();
                                        }
                                    }
                                    let partial = json!({
                                        "type": "conversation.item.input_audio_transcription.text",
                                        "text": "哦，",
                                        "stash": format!("repo({pcm_bytes_received}B)")
                                    });
                                    let _ = tx
                                        .send(AxumWsMsg::Text(partial.to_string().into()))
                                        .await;
                                }
                                "input_audio_buffer.commit" => {
                                    saw_commit = true;
                                }
                                "session.finish" => {
                                    if saw_commit {
                                        saw_ctf_srv.store(true, Ordering::Release);
                                        let done_txt = json!({
                                            "type": "conversation.item.input_audio_transcription.completed",
                                            "transcript": format!("哦，repo OK({pcm_bytes_received}B)")
                                        });
                                        let _ = tx
                                            .send(AxumWsMsg::Text(done_txt.to_string().into()))
                                            .await;
                                    }
                                    let fin = json!({ "type": "session.finished" });
                                    let _ = tx.send(AxumWsMsg::Text(fin.to_string().into())).await;
                                    break;
                                }
                                _ => {}
                            }
                        }
                    })
                }
            },
        ),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let _srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // Pass /api-ws/v1/inference intentionally to verify automatic rewrite to /api-ws/v1/realtime?model=...
    let inference_url = format!("ws://{addr}/api-ws/v1/inference");
    let client =
        DashScopeClient::new(Some(&inference_url), Some("qwen3-asr-flash-realtime"), key).unwrap();

    // 1. test_connection
    let check = client.test_connection().await.unwrap();
    assert_eq!(check.model, "qwen3-asr-flash-realtime");
    assert!(check.ws_url.contains("/api-ws/v1/realtime?model=qwen3-asr-flash-realtime"));
    assert!(saw_auth.load(Ordering::Acquire));
    assert!(saw_beta.load(Ordering::Acquire));
    assert!(saw_model.load(Ordering::Acquire));

    // 2. start_stream + send_pcm16_bytes + live partial + finish
    let (ptx, mut prx) = mpsc::unbounded_channel::<DashScopePartialEvent>();
    let mut sess = client.start_stream(ptx).await.unwrap();
    sess.send_pcm16_bytes(&vec![0u8; 6400]).await.unwrap();
    let partial = tokio::time::timeout(Duration::from_secs(2), prx.recv())
        .await
        .expect("timed out waiting for realtime partial")
        .expect("partial channel closed");
    assert!(!partial.is_endpoint);
    assert!(partial.text.contains("哦，repo("));
    let stream_out = sess.finish().await.unwrap();
    assert_eq!(stream_out.text, "哦，repo OK(6400B)");
    assert!(saw_commit_then_finish.load(Ordering::Acquire));

    // 3. transcribe_pcm
    let (ptx2, mut prx2) = mpsc::unbounded_channel::<DashScopePartialEvent>();
    let out = client
        .transcribe_pcm(&vec![0.1f32; 3200], Some(ptx2))
        .await
        .unwrap();
    assert_eq!(out.text, "哦，repo OK(6400B)");
    assert_eq!(out.model, "qwen3-asr-flash-realtime");
    let mut saw_completed = false;
    while let Ok(ev) = prx2.try_recv() {
        if ev.is_endpoint && ev.text == "哦，repo OK(6400B)" {
            saw_completed = true;
        }
    }
    assert!(saw_completed);

    // 4. Realtime Arrearage error is sanitized and triggers circuit breaker
    fail_mode.store(true, Ordering::Release);
    let err = client.test_connection().await.unwrap_err();
    let safe = err.sanitized_message(key);
    assert!(!safe.contains(key));
    assert!(safe.contains("Arrearage"), "expected Arrearage, got: {safe}");
    assert!(doravoice_desktop::engines::is_hard_cloud_error(&safe));
}
