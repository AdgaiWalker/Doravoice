use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use doravoice_desktop::engine_supervisor::{EngineSupervisor, SupervisorConfig};
use doravoice_desktop::gateway::{build_router, start_gateway, GatewayState};
use doravoice_desktop::ipc::DesktopPlatform;
use dv_core::audio_archive::{encode_pcm_f32_to_ogg_opus, encode_wav_pcm16};
use dv_core::config::DoraVoiceConfig;
use dv_core::memory::MemoryStore;
use dv_core::paths::DoraVoicePaths;
use dv_core::protocol::WorkerEngineKind;
use dv_core::storage::{SqliteStorageEngine, StorageEngine};
use dv_core::utterance::{
    AudioTier, DoraVoiceUtterance, UtteranceAudioMeta, UtteranceCounts, UtteranceCues,
    UtteranceDevice, UtteranceDeviceKind, UtteranceOutputAction, UtteranceScene,
    UtteranceSceneState, DORAVOICE_UTTERANCE_SCHEMA,
};
use dv_os::{ActiveAppContext, AppAndVault, CaretBounds, InputAndPasteTx, PasteResult};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message as WsMsg;

struct MockTestPlatform {
    secrets: Mutex<HashMap<String, String>>,
}

impl MockTestPlatform {
    fn new() -> Self {
        Self {
            secrets: Mutex::new(HashMap::new()),
        }
    }
}

impl InputAndPasteTx for MockTestPlatform {
    fn is_secure_input_active(&self) -> bool {
        false
    }

    fn paste_with_receipt(&self, _text: &str, _timeout: Duration) -> Result<PasteResult, String> {
        Ok(PasteResult::ReceiptConfirmed { receipt_ms: 1.0 })
    }
}

impl AppAndVault for MockTestPlatform {
    fn frontmost_app(&self) -> Option<ActiveAppContext> {
        Some(ActiveAppContext {
            app_id: "com.google.antigravity".to_string(),
            app_name: "Antigravity".to_string(),
            window_title: "doravoice-rs".to_string(),
            ax_readable: true,
            ax_error: 0,
            probe_ms: 0.5,
        })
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

fn setup_isolated_state(tmp: &tempfile::TempDir) -> (DoraVoicePaths, Arc<GatewayState>) {
    let paths = DoraVoicePaths::for_isolated_dir(tmp.path());
    paths.ensure_layout().unwrap();
    let storage = Arc::new(SqliteStorageEngine::open(paths.clone()).unwrap());
    let config = Arc::new(RwLock::new(DoraVoiceConfig::default()));
    let memory = Arc::new(RwLock::new(MemoryStore::default_demo_memory()));
    let supervisor = Arc::new(EngineSupervisor::new(SupervisorConfig {
        worker_exe: PathBuf::from(env!("CARGO_BIN_EXE_doravoice")),
        extra_args: Vec::new(),
        idle_timeout: Duration::from_secs(60),
        max_active_workers: 1,
        auto_cpu_fallback: true,
    }));
    let platform: Arc<dyn DesktopPlatform> = Arc::new(MockTestPlatform::new());

    let state = Arc::new(GatewayState {
        paths: paths.clone(),
        storage,
        config,
        config_write_lock: Arc::new(Mutex::new(())),
        memory,
        memory_write_lock: Arc::new(Mutex::new(())),
        supervisor,
        platform: platform as Arc<dyn AppAndVault>,
        token: "test-secret-token-123".to_string(),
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
    });
    (paths, state)
}

#[tokio::test]
async fn gateway_http_auth_ingest_search_audio_and_memory_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let (paths, state) = setup_isolated_state(&tmp);

    // Bind to ephemeral 127.0.0.1:0 (NEVER :47820)
    let gw = start_gateway("127.0.0.1:0".parse().unwrap(), Arc::clone(&state))
        .await
        .unwrap();
    assert_ne!(gw.addr.port(), 47820);

    let app = build_router(Arc::clone(&state));
    use axum::body::to_bytes;

    // 1. Health endpoint open
    let health_resp = tower_oneshot(&app, Request::builder().uri("/healthz").body(Body::empty()).unwrap()).await;
    assert_eq!(health_resp.status(), StatusCode::OK);

    // 2. Unauthenticated /api/v1/stats rejected with 401
    let unauth_resp = tower_oneshot(
        &app,
        Request::builder()
            .uri("/api/v1/stats")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // 3. Ingest WAV with Idempotency-Key & blacklisted app guard
    let wav = encode_wav_pcm16(&[500i16; 1600], 16_000, 1);
    let wav_b64 = BASE64.encode(&wav);

    let blocked_req = Request::builder()
        .method("POST")
        .uri("/api/v1/ingest")
        .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "client_utterance_id": "cid-blocked",
                "audio_format": "wav",
                "audio_base64": wav_b64,
                "scene": { "app_id": "com.agilebits.onepassword7", "app_name": "1Password" }
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(
        tower_oneshot(&app, blocked_req).await.status(),
        StatusCode::FORBIDDEN
    );

    let ingest_body = json!({
        "client_utterance_id": "cid-wav-1",
        "t_start": "2026-12-29T07:00:00.000Z",
        "audio_format": "wav",
        "audio_base64": wav_b64,
        "device": { "kind": "mobile_web", "model": "iPhone Safari" },
        "scene": { "state": "remote_mobile", "app_id": "com.tencent.xinWeChat", "app_name": "微信", "window_title": "文件传输助手" }
    })
    .to_string();

    let ingest_resp = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/ingest")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(ingest_body.clone()))
            .unwrap(),
    )
    .await;
    assert_eq!(ingest_resp.status(), StatusCode::CREATED);
    let ingest_json: Value =
        serde_json::from_slice(&to_bytes(ingest_resp.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(ingest_json["ok"], true);
    assert_eq!(ingest_json["deduplicated"], false);

    // Deduplicated retry returns 200 deduplicated: true
    let dup_resp = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/ingest")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(ingest_body))
            .unwrap(),
    )
    .await;
    assert_eq!(dup_resp.status(), StatusCode::OK);
    let dup_json: Value =
        serde_json::from_slice(&to_bytes(dup_resp.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(dup_json["deduplicated"], true);

    // Regression: empty `"client_utterance_id": ""` in JSON MUST NOT override non-empty `Idempotency-Key`
    let empty_cid_retry_body = json!({
        "client_utterance_id": "",
        "t_start": "2026-12-29T07:00:00.000Z",
        "audio_format": "wav",
        "audio_base64": wav_b64,
        "device": { "kind": "mobile_web", "model": "iPhone Safari" },
        "scene": { "state": "remote_mobile", "app_id": "com.tencent.xinWeChat", "app_name": "微信", "window_title": "文件传输助手" }
    })
    .to_string();
    let header_dedup_resp = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/ingest")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
            .header(header::CONTENT_TYPE, "application/json")
            .header("Idempotency-Key", "cid-wav-1")
            .body(Body::from(empty_cid_retry_body))
            .unwrap(),
    )
    .await;
    assert_eq!(header_dedup_resp.status(), StatusCode::OK);
    let header_dedup_json: Value = serde_json::from_slice(
        &to_bytes(header_dedup_resp.into_body(), 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(header_dedup_json["deduplicated"], true);

    // 4. Search (>=3 char FTS5 trigram AND <3 char Chinese LIKE fallback)
    let search_3 = tower_oneshot(
        &app,
        Request::builder()
            .uri("/api/v1/search?q=1600samples")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(search_3.status(), StatusCode::OK);
    let s3_json: Value =
        serde_json::from_slice(&to_bytes(search_3.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(s3_json["count"], 1);

    let search_2_zh = tower_oneshot(
        &app,
        Request::builder()
            .uri("/api/v1/search?q=%E5%BE%AE%E4%BF%A1") // 微信
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(search_2_zh.status(), StatusCode::OK);
    let s2_json: Value =
        serde_json::from_slice(&to_bytes(search_2_zh.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(s2_json["count"], 1);

    // 5. Ingest real pure-Rust OggOpus and verify GET /api/v1/audio/:id + ?format=wav
    let tone_pcm: Vec<f32> = (0..16_000)
        .map(|i| 0.25 * (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 16_000.0).sin())
        .collect();
    let ogg_bytes = encode_pcm_f32_to_ogg_opus(&tone_pcm, 16_000, 48_000).unwrap();
    let ogg_resp = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/ingest")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "client_utterance_id": "cid-ogg-1",
                    "audio_format": "ogg_opus",
                    "audio_base64": BASE64.encode(&ogg_bytes),
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(ogg_resp.status(), StatusCode::CREATED);
    let ogg_json: Value =
        serde_json::from_slice(&to_bytes(ogg_resp.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    let ogg_id = ogg_json["utterance"]["id"].as_str().unwrap().to_string();

    let raw_audio_resp = tower_oneshot(
        &app,
        Request::builder()
            .uri(format!("/api/v1/audio/{ogg_id}"))
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(raw_audio_resp.status(), StatusCode::OK);
    let got_ogg = to_bytes(raw_audio_resp.into_body(), 1024 * 1024).await.unwrap();
    let (ogg_info, decoded) = dv_core::audio_archive::validate_playable_ogg_opus(&got_ogg)
        .expect("ingested OggOpus must be stored as canonical playable 48 kHz OggOpus");
    assert_eq!(ogg_info.channels, 1);
    assert!(!decoded.mono_f32.is_empty());
    assert_eq!(ogg_json["utterance"]["audio"]["is_preview_audio"], false);

    let ogg_as_wav_resp = tower_oneshot(
        &app,
        Request::builder()
            .uri(format!("/api/v1/audio/{ogg_id}?format=wav"))
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(ogg_as_wav_resp.status(), StatusCode::OK);
    let got_ogg_wav = to_bytes(ogg_as_wav_resp.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(&got_ogg_wav[0..4], b"RIFF");
    assert_eq!(&got_ogg_wav[8..12], b"WAVE");

    // Verify ?format=wav returns RIFF/WAVE PCM16 when stored file is Symphonia-decodable WAV
    let wav_utt_id = "utt_wavtest123456".to_string();
    let wav_rel = "hot-audio/2026-12-29/utt_wavtest123456.wav";
    let wav_abs = paths.home_dir.join(wav_rel);
    std::fs::create_dir_all(wav_abs.parent().unwrap()).unwrap();
    std::fs::write(&wav_abs, &wav).unwrap();
    let wav_utt = DoraVoiceUtterance {
        schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
        id: wav_utt_id.clone(),
        t_start: "2026-12-29T07:05:00.000Z".to_string(),
        t_end: "2026-12-29T07:05:01.000Z".to_string(),
        ingested_at: "2026-12-29T07:05:01.000Z".to_string(),
        duration_ms: 100,
        device: UtteranceDevice {
            kind: UtteranceDeviceKind::DesktopMac,
            model: "Mac".to_string(),
            device_id: None,
        },
        output_action: UtteranceOutputAction::ArchivedWeb,
        scene: UtteranceScene {
            state: UtteranceSceneState::Headless,
            app_id: String::new(),
            app_name: String::new(),
            window_title: String::new(),
        },
        verbatim_raw: "wav test".to_string(),
        clean_text: "wav test".to_string(),
        removed_fillers: vec![],
        cues: UtteranceCues::default(),
        segments: vec![],
        counts: UtteranceCounts {
            verbatim_chars: 8,
            clean_chars: 8,
        },
        audio: UtteranceAudioMeta {
            tier: AudioTier::HotLocal,
            local_rel_path: Some(wav_rel.to_string()),
            sha256: String::new(),
            bytes: wav.len() as u64,
            github_release_tag: None,
            github_asset_id: None,
            capture_profile: None,
            is_preview_audio: false,
        },
        derivation: None,
        redacted_count: 0,
        style_mode: None,
        memory_replacements: vec![],
    };
    state.storage.insert_utterance(wav_utt, None, None).unwrap();

    let wav_audio_resp = tower_oneshot(
        &app,
        Request::builder()
            .uri(format!("/api/v1/audio/{wav_utt_id}?format=wav"))
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(wav_audio_resp.status(), StatusCode::OK);
    assert_eq!(
        wav_audio_resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "audio/wav"
    );
    let wav_out = to_bytes(wav_audio_resp.into_body(), 1024 * 1024).await.unwrap();
    assert!(wav_out.starts_with(b"RIFF"));

    // 6. Memory APIs (GET, PUT with secret stripping, suggestion add/approve/dismiss)
    let put_mem = tower_oneshot(
        &app,
        Request::builder()
            .method("PUT")
            .uri("/api/v1/memory")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "markdown": "# DoraVoice Personal Memory (memory.md)\n\n## Hotwords\n- DoraVoice | aliases: 朵拉语音\n- sk-proj-secretshouldstrip\n\n## Pending Suggestions\n- [pending] \"星沉\" => \"星辰\" | count: 2 | app: chat_casual | id: sug_test1\n"
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(put_mem.status(), StatusCode::OK);
    let mem_json: Value =
        serde_json::from_slice(&to_bytes(put_mem.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert!(!mem_json["markdown"].as_str().unwrap().contains("sk-proj-"));
    assert_eq!(mem_json["store"]["pending_suggestions"].as_array().unwrap().len(), 1);

    let approve_resp = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/memory/suggestions/sug_test1/approve")
            .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(approve_resp.status(), StatusCode::OK);
    let app_json: Value =
        serde_json::from_slice(&to_bytes(approve_resp.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(app_json["store"]["pending_suggestions"].as_array().unwrap().len(), 0);
    assert_eq!(app_json["store"]["exact_rules"].as_array().unwrap().len(), 1);

    // 7. WebSocket auth rejection (401) & `doravoice.bearer.<token>` subprotocol handshake
    let unauth_ws_req = gw.ws_url.as_str().into_client_request().unwrap();
    let unauth_ws = tokio_tungstenite::connect_async(unauth_ws_req).await;
    match unauth_ws {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected 401 HTTP rejection on unauthenticated WS, got {other:?}"),
    }

    let mut auth_ws_req = gw.ws_url.as_str().into_client_request().unwrap();
    auth_ws_req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_static("doravoice.bearer.test-secret-token-123"),
    );
    let (mut ws_stream, ws_http_resp) = tokio_tungstenite::connect_async(auth_ws_req)
        .await
        .expect("authenticated WS handshake");
    assert_eq!(
        ws_http_resp
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok()),
        Some("doravoice.bearer.test-secret-token-123")
    );

    // Receive initial auth_ok
    let first_msg = ws_stream.next().await.unwrap().unwrap();
    let auth_ok_json: Value = serde_json::from_str(first_msg.to_text().unwrap()).unwrap();
    assert_eq!(auth_ok_json["type"], "auth_ok");

    // Ping -> Pong
    ws_stream
        .send(WsMsg::Text(json!({ "type": "ping", "ts_ms": 42 }).to_string().into()))
        .await
        .unwrap();
    let pong_msg = ws_stream.next().await.unwrap().unwrap();
    let pong_json: Value = serde_json::from_str(pong_msg.to_text().unwrap()).unwrap();
    assert_eq!(pong_json["type"], "pong");
    assert_eq!(pong_json["ts_ms"], 42);

    // Start -> AudioChunk -> Stop -> Final
    ws_stream
        .send(WsMsg::Text(
            json!({
                "type": "start",
                "t_start": "2026-12-29T07:10:00.000Z",
                "sample_rate": 16000,
                "channels": 1,
                "device": { "kind": "desktop_web", "model": "TestWS" },
                "scene": { "state": "remote_mobile", "app_id": "com.google.antigravity", "app_name": "Antigravity" }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

    let pcm_bytes: Vec<u8> = [1000i16; 1600]
        .iter()
        .flat_map(|s| s.to_le_bytes())
        .collect();
    ws_stream
        .send(WsMsg::Text(
            json!({
                "type": "audio_chunk",
                "seq": 1,
                "pcm_base64": BASE64.encode(&pcm_bytes),
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

    ws_stream
        .send(WsMsg::Text(
            json!({
                "type": "stop",
                "t_end": "2026-12-29T07:10:00.100Z",
                "output_action": "archived_web"
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let started_msg = ws_stream.next().await.unwrap().unwrap();
    let started_json: Value = serde_json::from_str(started_msg.to_text().unwrap()).unwrap();
    assert_eq!(started_json["type"], "session_started");
    let fin_msg = ws_stream.next().await.unwrap().unwrap();
    let fin_json: Value = serde_json::from_str(fin_msg.to_text().unwrap()).unwrap();
    assert_eq!(fin_json["type"], "final");
    assert!(fin_json["utterance"]["id"].as_str().unwrap().starts_with("utt_"));

    // Verify isolated events.jsonl received entries and real home was never touched
    let events_content = std::fs::read_to_string(paths.events_jsonl_path()).unwrap();
    assert!(events_content.lines().count() >= 2);

    gw.close().await;
}

async fn tower_oneshot(router: &axum::Router, req: Request<Body>) -> axum::response::Response {
    use tower::ServiceExt as _;
    router.clone().oneshot(req).await.unwrap()
}

#[tokio::test]
async fn data_compatibility_and_gateway_boundary_regressions() {
    use dv_core::config::{ConfigError, DoraVoiceConfig};
    use dv_core::events::{
        encode_bounded_event_line, DeicticFocusResult, PersonalContextEvent, PersonalContextScene,
        DORAVOICE_EVENT_MAX_BYTES, PERSONAL_CONTEXT_SCHEMA,
    };
    use dv_core::storage::{SearchOptions, StorageError};

    let tmp = tempfile::tempdir().unwrap();
    let (paths, state) = setup_isolated_state(&tmp);

    // 1. SqliteStorageEngine: <3 char Chinese, >=3 char Chinese, SQL LIKE wildcard escaping, fake .opus rejection
    let u_plain = DoraVoiceUtterance {
        schema: DORAVOICE_UTTERANCE_SCHEMA.to_string(),
        id: "utt_probe2plain001".to_string(),
        t_start: "2026-12-29T07:20:00.000Z".to_string(),
        t_end: "2026-12-29T07:20:01.000Z".to_string(),
        ingested_at: "2026-12-29T07:20:01.000Z".to_string(),
        duration_ms: 1000,
        device: UtteranceDevice {
            kind: UtteranceDeviceKind::DesktopMac,
            model: "Mac".to_string(),
            device_id: None,
        },
        output_action: UtteranceOutputAction::Pasted,
        scene: UtteranceScene {
            state: UtteranceSceneState::ActiveWindow,
            app_id: "com.tencent.xinWeChat".to_string(),
            app_name: "微信".to_string(),
            window_title: "普通对话".to_string(),
        },
        verbatim_raw: "小晚你好".to_string(),
        clean_text: "小晚你好".to_string(),
        removed_fillers: vec![],
        cues: UtteranceCues::default(),
        segments: vec![],
        counts: UtteranceCounts {
            verbatim_chars: 4,
            clean_chars: 4,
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
        memory_replacements: vec![],
    };
    let mut u_wildcard = u_plain.clone();
    u_wildcard.id = "utt_probe2wild0002".to_string();
    u_wildcard.verbatim_raw = "进度50%_ok".to_string();
    u_wildcard.clean_text = "进度50%_ok".to_string();
    u_wildcard.scene.app_name = "Terminal".to_string();
    u_wildcard.scene.window_title = "shell".to_string();

    state.storage.insert_utterance(u_plain, None, None).unwrap();
    state.storage.insert_utterance(u_wildcard, None, None).unwrap();

    // 1-char & 2-char Chinese LIKE fallback
    let h_1 = state
        .storage
        .search(&SearchOptions {
            query: "小".to_string(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(h_1.len(), 1);
    assert_eq!(h_1[0].id, "utt_probe2plain001");

    let h_2 = state
        .storage
        .search(&SearchOptions {
            query: "微信".to_string(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(h_2.len(), 1);
    assert_eq!(h_2[0].id, "utt_probe2plain001");

    // >=3-char Chinese FTS5 trigram
    let h_3 = state
        .storage
        .search(&SearchOptions {
            query: "小晚你".to_string(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(h_3.len(), 1);
    assert_eq!(h_3[0].id, "utt_probe2plain001");

    // SQL wildcard escaping: "%" and "_" must NOT match unrelated rows
    let h_pct = state
        .storage
        .search(&SearchOptions {
            query: "%".to_string(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(h_pct.len(), 1);
    assert_eq!(h_pct[0].id, "utt_probe2wild0002");

    let h_under = state
        .storage
        .search(&SearchOptions {
            query: "_".to_string(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(h_under.len(), 1);
    assert_eq!(h_under[0].id, "utt_probe2wild0002");

    // Fake non-Opus bytes rejected for hot-audio/YYYY-MM-DD/<id>.opus
    let mut u_fake_opus = DoraVoiceUtterance {
        id: "utt_probe2fakeopus".to_string(),
        ..state.storage.get_by_id("utt_probe2plain001").unwrap().unwrap()
    };
    u_fake_opus.clean_text = "fake opus".to_string();
    assert!(matches!(
        state
            .storage
            .insert_utterance(u_fake_opus, Some(b"NOT_AN_OPUS_STREAM"), None),
        Err(StorageError::Audio(_))
    ));
    assert!(!paths
        .hot_audio_path("2026-12-29", "utt_probe2fakeopus")
        .exists());

    // 2. events.jsonl multi-byte Chinese UTF-8 truncation <=3800B
    let long_zh = "中文边界测试🚀".repeat(500);
    let evt_normal = PersonalContextEvent {
        schema: PERSONAL_CONTEXT_SCHEMA.to_string(),
        id: "evt_probe2000001".to_string(),
        t_start: "2026-12-29T07:21:00.000Z".to_string(),
        t_end: "2026-12-29T07:21:02.000Z".to_string(),
        modality: "speech".to_string(),
        producer: "doravoice".to_string(),
        scene: PersonalContextScene {
            app_id: "com.tencent.xinWeChat".to_string(),
            app_name: "微信".to_string(),
            window_title: Some("标题".to_string()),
        },
        intent: "speech.dictate".to_string(),
        focus: DeicticFocusResult {
            emphasized_text: vec![long_zh],
            typed_notes: vec!["note1".to_string()],
            ..Default::default()
        },
        habit: None,
        redacted_count: 0,
        artifact_ref: None,
    };
    let line = encode_bounded_event_line(&evt_normal).unwrap();
    assert!(line.len() <= DORAVOICE_EVENT_MAX_BYTES);
    assert_eq!(line.matches('\n').count(), 1);
    let reparsed: PersonalContextEvent = serde_json::from_str(line.trim_end()).unwrap();
    assert!(!reparsed.focus.emphasized_text[0].is_empty());

    // 3. config.json nested secret key rejection
    let nested_secret =
        r#"{"schema":"doravoice-config/v1","asr":{"mode":"auto","nested":{"client_secret":"s"}}}"#;
    assert!(matches!(
        DoraVoiceConfig::from_json_str(nested_secret),
        Err(ConfigError::SecretKeyRejected(_))
    ));

    // 4. Gateway auth rejection (wrong WS subprotocol + wrong HTTP bearer) & Idempotency-Key header
    let gw = start_gateway("127.0.0.1:0".parse().unwrap(), Arc::clone(&state))
        .await
        .unwrap();
    let app = build_router(Arc::clone(&state));
    use axum::body::to_bytes;

    let mut wrong_ws_req = gw.ws_url.as_str().into_client_request().unwrap();
    wrong_ws_req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_static("doravoice.bearer.WRONG_TOKEN"),
    );
    match tokio_tungstenite::connect_async(wrong_ws_req).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected 401 on wrong WS subprotocol token, got {other:?}"),
    }

    let wrong_http = tower_oneshot(
        &app,
        Request::builder()
            .uri("/api/v1/stats")
            .header(header::AUTHORIZATION, "Bearer wrong-token")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(wrong_http.status(), StatusCode::UNAUTHORIZED);

    let wav = encode_wav_pcm16(&[200i16; 1600], 16_000, 1);
    let wav_b64 = BASE64.encode(&wav);
    let req_idem_1 = Request::builder()
        .method("POST")
        .uri("/api/v1/ingest")
        .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
        .header(header::CONTENT_TYPE, "application/json")
        .header("Idempotency-Key", "hdr-idem-1")
        .body(Body::from(
            json!({ "audio_format": "wav", "audio_base64": wav_b64 }).to_string(),
        ))
        .unwrap();
    assert_eq!(
        tower_oneshot(&app, req_idem_1).await.status(),
        StatusCode::CREATED
    );

    let req_idem_2 = Request::builder()
        .method("POST")
        .uri("/api/v1/ingest")
        .header(header::AUTHORIZATION, "Bearer test-secret-token-123")
        .header(header::CONTENT_TYPE, "application/json")
        .header("Idempotency-Key", "hdr-idem-1")
        .body(Body::from(
            json!({ "audio_format": "wav", "audio_base64": wav_b64 }).to_string(),
        ))
        .unwrap();
    let r2 = tower_oneshot(&app, req_idem_2).await;
    assert_eq!(r2.status(), StatusCode::OK);
    let r2_json: Value =
        serde_json::from_slice(&to_bytes(r2.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(r2_json["deduplicated"], true);

    gw.close().await;
}

#[tokio::test]
async fn gateway_cors_allows_local_and_tailscale_and_rejects_untrusted_origin() {
    let tmp = tempfile::tempdir().unwrap();
    let (_paths, state) = setup_isolated_state(&tmp);
    let app = build_router(state);

    for (origin, expected_allowed) in [
        ("http://127.0.0.1:5173", true),
        ("https://mac.tail1234.ts.net", true),
        ("https://evil.example.com", false),
    ] {
        let resp = tower_oneshot(
            &app,
            Request::builder()
                .method("OPTIONS")
                .uri("/api/v1/stats")
                .header(header::ORIGIN, origin)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let acao = resp
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok());
        if expected_allowed {
            assert_eq!(acao, Some(origin), "expected CORS allow for {origin}");
        } else {
            assert_eq!(acao, None, "expected CORS omit for {origin}");
        }
    }
}

#[tokio::test]
async fn ws_local_mode_emits_provisional_before_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let (_paths, state) = setup_isolated_state(&tmp);
    let gw = start_gateway("127.0.0.1:0".parse().unwrap(), Arc::clone(&state))
        .await
        .unwrap();

    let url = format!("{}?token=test-secret-token-123", gw.ws_url);
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let _auth_ok = ws.next().await.unwrap().unwrap();

    ws.send(WsMsg::Text(
        json!({
            "type": "start",
            "utterance_id": "utt_localstream001"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    // Stream 1.2s of PCM16 chunks WITHOUT sending stop.
    let pcm_chunk: Vec<u8> = [800i16; 3200]
        .iter()
        .flat_map(|s| s.to_le_bytes())
        .collect();
    for _ in 0..6 {
        ws.send(WsMsg::Binary(pcm_chunk.clone().into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    let started_raw = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .expect("expected session_started frame")
        .unwrap()
        .unwrap()
        .into_text()
        .unwrap();
    let started: Value = serde_json::from_str(&started_raw).unwrap();
    assert_eq!(started["type"], "session_started");
    assert_eq!(started["utterance_id"], "utt_localstream001");

    let prov_raw = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .expect("expected local provisional frame before stop")
        .unwrap()
        .unwrap()
        .into_text()
        .unwrap();
    let prov: Value = serde_json::from_str(&prov_raw).unwrap();
    assert_eq!(prov["type"], "provisional");
    assert_eq!(prov["utterance_id"], "utt_localstream001");
    assert!(
        !prov["provisional_text"].as_str().unwrap_or("").is_empty(),
        "expected non-empty local provisional text: {prov}"
    );

    ws.send(WsMsg::Text(json!({ "type": "stop" }).to_string().into()))
        .await
        .unwrap();
    let mut saw_final = false;
    while let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(3), ws.next()).await {
        if let WsMsg::Text(txt) = msg {
            let v: Value = serde_json::from_str(&txt).unwrap();
            if v["type"] == "final" {
                saw_final = true;
                break;
            }
        }
    }
    assert!(saw_final, "expected final frame after stop");
    gw.close().await;
}

#[tokio::test]
async fn phase15_atomic_rules_punctuation_and_ui_sync() {
    use doravoice_desktop::audio_cues::AudioCuePlayer;
    use std::sync::atomic::{AtomicBool, Ordering};

    let tmp = tempfile::tempdir().unwrap();
    let (paths, base_state) = setup_isolated_state(&tmp);
    let cues = Arc::new(AudioCuePlayer::new(true));
    let tray_state = Arc::new(AtomicBool::new(true));
    let tray_state_cb = Arc::clone(&tray_state);
    let state = Arc::new(GatewayState {
        paths: paths.clone(),
        storage: Arc::clone(&base_state.storage),
        config: Arc::clone(&base_state.config),
        config_write_lock: Arc::clone(&base_state.config_write_lock),
        memory: Arc::clone(&base_state.memory),
        memory_write_lock: Arc::clone(&base_state.memory_write_lock),
        supervisor: Arc::clone(&base_state.supervisor),
        platform: Arc::clone(&base_state.platform),
        token: base_state.token.clone(),
        web_dist_dir: None,
        default_worker_engine: base_state.default_worker_engine,
        local_model_dir: None,
        local_binary_ready: false,
        local_asr_ready: base_state.local_asr_ready,
        allow_loopback_ws: base_state.allow_loopback_ws,
        dashscope_circuit: Arc::clone(&base_state.dashscope_circuit),
        cpu_only: Arc::clone(&base_state.cpu_only),
        overlay_notifier: None,
        utterance_settled_notifier: None,
        audio_cues: Some(Arc::clone(&cues)),
        tray_sound_sync: Some(Arc::new(move |enabled| {
            tray_state_cb.store(enabled, Ordering::Release);
        })),
        skill_report: Arc::clone(&base_state.skill_report),
        ws_semaphore: Arc::clone(&base_state.ws_semaphore),
    });

    {
        let mut mem = state.memory.write().unwrap();
        mem.pending_suggestions.push(dv_core::memory::PendingSuggestion {
            id: "sug_keep_1".to_string(),
            from: "误识词".to_string(),
            to: "正确词".to_string(),
            count: 2,
            app: "微信".to_string(),
        });
    }
    let hotwords_before = state.memory.read().unwrap().hotwords.len();
    assert!(hotwords_before > 0);

    let app = build_router(Arc::clone(&state));
    let auth = "Bearer test-secret-token-123";

    let res = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/memory/rules")
            .header(header::AUTHORIZATION, auth)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"from":"多拉","to":"Dora"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(body["store"]["hotwords"].as_array().unwrap().len(), hotwords_before);
    assert_eq!(body["store"]["pending_suggestions"].as_array().unwrap().len(), 1);
    assert!(body["store"]["exact_rules"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["from"] == "多拉" && r["to"] == "Dora"));

    let del = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/memory/rules/delete")
            .header(header::AUTHORIZATION, auth)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"from":"多拉"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(del.status(), StatusCode::OK);
    let del_body: serde_json::Value =
        serde_json::from_slice(&axum::body::to_bytes(del.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(del_body["store"]["hotwords"].as_array().unwrap().len(), hotwords_before);
    assert_eq!(del_body["store"]["pending_suggestions"].as_array().unwrap().len(), 1);
    assert!(!del_body["store"]["exact_rules"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["from"] == "多拉"));

    let sty = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/settings/styles")
            .header(header::AUTHORIZATION, auth)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"punctuation_mode":"space_replace"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(sty.status(), StatusCode::OK);
    let sty_body: serde_json::Value =
        serde_json::from_slice(&axum::body::to_bytes(sty.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(sty_body["punctuation_mode"], "space_replace");

    let ui_set = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/settings/ui")
            .header(header::AUTHORIZATION, auth)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"sound_feedback":false,"overlay_pos":{"x":720,"y":650}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(ui_set.status(), StatusCode::OK);
    assert!(!cues.is_enabled());
    assert!(!tray_state.load(Ordering::Acquire));

    let ui_reset = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/settings/ui")
            .header(header::AUTHORIZATION, auth)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"reset_overlay_pos":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(ui_reset.status(), StatusCode::OK);
    let ui_body: serde_json::Value =
        serde_json::from_slice(&axum::body::to_bytes(ui_reset.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert!(ui_body["overlay_pos"].is_null());
}

#[tokio::test]
async fn gateway_ws_rejects_blacklisted_app_and_invalid_timestamp_and_audio_upgrade_returns_409() {
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::Message as TungMsg;

    let tmp = tempfile::tempdir().unwrap();
    let (_paths, state) = setup_isolated_state(&tmp);
    let gw = start_gateway("127.0.0.1:0".parse().unwrap(), Arc::clone(&state))
        .await
        .unwrap();
    let url = format!("{}?token={}", gw.ws_url, state.token);
    let (mut ws, _) = connect_async(url).await.unwrap();
    let _auth_ok = ws.next().await.unwrap().unwrap();

    // 1. WS start rejects blacklisted app
    ws.send(TungMsg::Text(
        json!({
            "type": "start",
            "utterance_id": "utt_blackws00001",
            "scene": { "state": "active_window", "app_id": "com.1password.1password", "app_name": "1Password" }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let err1: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(err1["type"], "error");
    assert_eq!(err1["code"], "blacklisted_app");

    // 2. WS start rejects path-traversal t_start
    ws.send(TungMsg::Text(
        json!({
            "type": "start",
            "utterance_id": "utt_badtsws00001",
            "t_start": "../../etc/passwd"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let err2: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
    assert_eq!(err2["type"], "error");
    assert_eq!(err2["code"], "invalid_timestamp");
    gw.close().await;

    // 3. /api/v1/audio/{id}/upgrade returns 409 Conflict for already-canonical audio
    let pcm_a: Vec<f32> = (0..16_000).map(|i| 0.2 * (i as f32 * 0.05).sin()).collect();
    let pcm_b: Vec<f32> = (0..16_000).map(|i| 0.3 * (i as f32 * 0.09).sin()).collect();
    let ogg_a = encode_pcm_f32_to_ogg_opus(&pcm_a, 48_000, 48_000).unwrap();
    let ogg_b = encode_pcm_f32_to_ogg_opus(&pcm_b, 48_000, 48_000).unwrap();
    let mut utt = dv_core::utterance::DoraVoiceUtterance {
        schema: dv_core::utterance::DORAVOICE_UTTERANCE_SCHEMA.to_string(),
        id: "utt_conflict0001".to_string(),
        t_start: "2026-12-29T07:30:00.000Z".to_string(),
        t_end: "2026-12-29T07:30:01.000Z".to_string(),
        ingested_at: "2026-12-29T07:30:01.000Z".to_string(),
        duration_ms: 1000,
        device: dv_core::utterance::UtteranceDevice {
            kind: dv_core::utterance::UtteranceDeviceKind::DesktopMac,
            model: "Mac".to_string(),
            device_id: None,
        },
        output_action: dv_core::utterance::UtteranceOutputAction::Pasted,
        scene: dv_core::utterance::UtteranceScene {
            state: dv_core::utterance::UtteranceSceneState::ActiveWindow,
            app_id: "com.tencent.xinWeChat".to_string(),
            app_name: "微信".to_string(),
            window_title: "Chat".to_string(),
        },
        verbatim_raw: "原声不可覆盖".to_string(),
        clean_text: "原声不可覆盖".to_string(),
        removed_fillers: vec![],
        cues: dv_core::utterance::UtteranceCues::default(),
        segments: vec![],
        counts: dv_core::utterance::UtteranceCounts::default(),
        audio: dv_core::utterance::UtteranceAudioMeta {
            tier: dv_core::utterance::AudioTier::HotLocal,
            local_rel_path: None,
            sha256: String::new(),
            bytes: 0,
            github_release_tag: None,
            github_asset_id: None,
            capture_profile: Some(dv_core::audio_archive::CaptureProfile::default()),
            is_preview_audio: false,
        },
        derivation: None,
        redacted_count: 0,
        style_mode: None,
        memory_replacements: vec![],
    };
    utt.counts.clean_chars = utt.clean_text.chars().count();
    state.storage.insert_utterance(utt, Some(&ogg_a), None).unwrap();

    let app = build_router(Arc::clone(&state));
    let conflict_resp = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/audio/utt_conflict0001/upgrade")
            .header(header::AUTHORIZATION, format!("Bearer {}", state.token))
            .header("x-audio-format", "ogg_opus")
            .body(Body::from(ogg_b))
            .unwrap(),
    )
    .await;
    assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn round2_ws_id_validation_ingest_wav_pcm_canonical_and_redaction() {
    let tmp = tempfile::tempdir().unwrap();
    let (_paths, state) = setup_isolated_state(&tmp);
    let gw = start_gateway("127.0.0.1:0".parse().unwrap(), Arc::clone(&state))
        .await
        .unwrap();

    // 1. Browser WS rejects underscore ID (`utt_web_...`) with explicit error frame,
    // and accepts strict alnum ID (`utt_web...`) with `session_started` + redacted `final`.
    let ws_url = format!("{}?token={}", gw.ws_url, gw.token);
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let _auth = ws.next().await.unwrap().unwrap();

    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        serde_json::json!({
            "type": "start",
            "utterance_id": "utt_web_bad12345",
            "t_start": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "sample_rate": 16000,
            "channels": 1,
            "device": { "kind": "desktop_web", "model": "Chrome sk-1234567890abcdef123456" },
            "scene": { "state": "remote_mobile", "app_id": "app-sk-1234567890abcdef123456", "app_name": "Web", "window_title": "" }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let bad_resp: serde_json::Value = match ws.next().await.unwrap().unwrap() {
        tokio_tungstenite::tungstenite::Message::Text(t) => serde_json::from_str(&t).unwrap(),
        other => panic!("expected error text frame, got {other:?}"),
    };
    assert_eq!(bad_resp["type"], "error");
    assert_eq!(bad_resp["code"], "invalid_utterance_id");

    let valid_uid = "utt_web1a2b3c4d5e";
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        serde_json::json!({
            "type": "start",
            "utterance_id": valid_uid,
            "t_start": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "sample_rate": 16000,
            "channels": 1,
            "device": { "kind": "desktop_web", "model": "Chrome sk-1234567890abcdef123456" },
            "scene": { "state": "remote_mobile", "app_id": "app-sk-1234567890abcdef123456", "app_name": "Web", "window_title": "" }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let started: serde_json::Value = match ws.next().await.unwrap().unwrap() {
        tokio_tungstenite::tungstenite::Message::Text(t) => serde_json::from_str(&t).unwrap(),
        other => panic!("expected session_started, got {other:?}"),
    };
    assert_eq!(started["type"], "session_started");
    assert_eq!(started["utterance_id"], valid_uid);

    let pcm_bytes: Vec<u8> = (0..16000)
        .flat_map(|i| {
            let s = ((i as f32 * 440.0 * std::f32::consts::TAU / 16000.0).sin() * 8000.0) as i16;
            s.to_le_bytes()
        })
        .collect();
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        serde_json::json!({
            "type": "audio_chunk",
            "utterance_id": valid_uid,
            "seq": 1,
            "pcm_base64": base64::engine::general_purpose::STANDARD.encode(&pcm_bytes)
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        serde_json::json!({
            "type": "stop",
            "utterance_id": valid_uid,
            "t_end": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "output_action": "archived_web"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let mut final_msg = None;
    for _ in 0..8 {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let tokio_tungstenite::tungstenite::Message::Text(t) = msg {
            let v: serde_json::Value = serde_json::from_str(&t).unwrap();
            if v["type"] == "final" {
                final_msg = Some(v);
                break;
            }
        }
    }
    let final_v = final_msg.expect("expected final frame for valid utt_web alnum id");
    assert_eq!(final_v["utterance"]["id"], valid_uid);
    assert!(!final_v.to_string().contains("sk-1234567890abcdef123456"));

    // 2. WAV ingest archives canonical playable 48 kHz OggOpus, rejects upgrade with 409, and redacts response.
    let pcm_f32: Vec<f32> = (0..16000)
        .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 16000.0).sin() * 0.25)
        .collect();
    let pcm_i16 = dv_core::audio_archive::f32_to_i16_pcm(&pcm_f32);
    let wav_bytes = dv_core::audio_archive::encode_wav_pcm16(&pcm_i16, 16000, 1);
    let secret = "sk-ingest9876543210abcdef123456";
    let app = build_router(Arc::clone(&state));
    let ingest_resp = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/ingest")
            .header(header::AUTHORIZATION, format!("Bearer {}", state.token))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({
                    "client_utterance_id": "cid_round2_wav_1",
                    "t_start": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                    "device": { "kind": "mobile_web", "model": format!("iPhone {secret}") },
                    "scene": { "state": "remote_mobile", "app_id": format!("app-{secret}"), "app_name": "Safari", "window_title": "" },
                    "audio_format": "wav",
                    "sample_rate": 16000,
                    "audio_base64": base64::engine::general_purpose::STANDARD.encode(&wav_bytes)
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert!(ingest_resp.status().is_success());
    let body_bytes = axum::body::to_bytes(ingest_resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body_str = String::from_utf8_lossy(&body_bytes);
    assert!(!body_str.contains(secret), "ingest response must redact secrets");
    let body_json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    let ingested_id = body_json["utterance"]["id"].as_str().unwrap().to_string();
    assert_eq!(body_json["utterance"]["audio"]["tier"], "hot_local");
    assert_eq!(body_json["utterance"]["audio"]["is_preview_audio"], false);

    let ogg_alt = dv_core::audio_archive::encode_canonical_48k_ogg_opus(&pcm_f32, 16000).unwrap();
    let upg_resp = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/audio/{ingested_id}/upgrade"))
            .header(header::AUTHORIZATION, format!("Bearer {}", state.token))
            .header("x-audio-format", "ogg_opus")
            .body(Body::from(ogg_alt))
            .unwrap(),
    )
    .await;
    assert_eq!(upg_resp.status(), StatusCode::CONFLICT);
    gw.close().await;
}

#[tokio::test]
async fn upgrade_audio_reencodes_non_48k_ogg_opus_to_canonical_mono_48k() {
    let tmp = tempfile::tempdir().unwrap();
    let (_paths, state) = setup_isolated_state(&tmp);

    let pcm_a: Vec<f32> = (0..16_000).map(|i| 0.2 * (i as f32 * 0.05).sin()).collect();
    let pcm_b: Vec<f32> = (0..16_000).map(|i| 0.3 * (i as f32 * 0.09).sin()).collect();
    let preview_ogg = encode_pcm_f32_to_ogg_opus(&pcm_a, 16_000, 48_000).unwrap();
    let upgrade_16k_ogg = encode_pcm_f32_to_ogg_opus(&pcm_b, 16_000, 48_000).unwrap();
    let (up_info, _) = dv_core::audio_archive::validate_playable_ogg_opus(&upgrade_16k_ogg).unwrap();
    assert_eq!(up_info.input_sample_rate, 16_000);

    let mut utt = dv_core::utterance::DoraVoiceUtterance {
        schema: dv_core::utterance::DORAVOICE_UTTERANCE_SCHEMA.to_string(),
        id: "utt_upgradereenc01".to_string(),
        t_start: "2026-12-29T07:35:00.000Z".to_string(),
        t_end: "2026-12-29T07:35:01.000Z".to_string(),
        ingested_at: "2026-12-29T07:35:01.000Z".to_string(),
        duration_ms: 1000,
        device: dv_core::utterance::UtteranceDevice {
            kind: dv_core::utterance::UtteranceDeviceKind::MobileWeb,
            model: "iPhone".to_string(),
            device_id: None,
        },
        output_action: dv_core::utterance::UtteranceOutputAction::ArchivedWeb,
        scene: dv_core::utterance::UtteranceScene {
            state: dv_core::utterance::UtteranceSceneState::RemoteMobile,
            app_id: String::new(),
            app_name: String::new(),
            window_title: String::new(),
        },
        verbatim_raw: "预览音频升级".to_string(),
        clean_text: "预览音频升级".to_string(),
        removed_fillers: vec![],
        cues: dv_core::utterance::UtteranceCues::default(),
        segments: vec![],
        counts: dv_core::utterance::UtteranceCounts {
            verbatim_chars: 6,
            clean_chars: 6,
        },
        audio: dv_core::utterance::UtteranceAudioMeta {
            tier: dv_core::utterance::AudioTier::HotLocal,
            local_rel_path: None,
            sha256: String::new(),
            bytes: 0,
            github_release_tag: None,
            github_asset_id: None,
            capture_profile: None,
            is_preview_audio: true,
        },
        derivation: None,
        redacted_count: 0,
        style_mode: None,
        memory_replacements: vec![],
    };
    utt.counts.clean_chars = utt.clean_text.chars().count();
    state
        .storage
        .insert_utterance(utt, Some(&preview_ogg), None)
        .unwrap();

    let app = build_router(Arc::clone(&state));
    let upg_resp = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/audio/utt_upgradereenc01/upgrade")
            .header(header::AUTHORIZATION, format!("Bearer {}", state.token))
            .header("x-audio-format", "ogg_opus")
            .body(Body::from(upgrade_16k_ogg))
            .unwrap(),
    )
    .await;
    assert_eq!(upg_resp.status(), StatusCode::OK);

    let audio_resp = tower_oneshot(
        &app,
        Request::builder()
            .uri("/api/v1/audio/utt_upgradereenc01")
            .header(header::AUTHORIZATION, format!("Bearer {}", state.token))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(audio_resp.status(), StatusCode::OK);
    let got_bytes = axum::body::to_bytes(audio_resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let (stored_info, _) = dv_core::audio_archive::validate_playable_ogg_opus(&got_bytes).unwrap();
    assert_eq!(stored_info.channels, 1);
    assert_eq!(stored_info.input_sample_rate, 48_000);
    let updated = state
        .storage
        .get_by_id("utt_upgradereenc01")
        .unwrap()
        .unwrap();
    assert!(!updated.audio.is_preview_audio);
    assert_eq!(
        updated
            .audio
            .capture_profile
            .and_then(|p| p.source_sample_rate),
        Some(16_000)
    );
}

#[tokio::test]
async fn post_asr_settings_rolls_back_keychain_on_save_failure_and_notifies_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tmp = tempfile::tempdir().unwrap();
    let (paths, base_state) = setup_isolated_state(&tmp);
    let notify_count = Arc::new(AtomicUsize::new(0));
    let notify_cb = Arc::clone(&notify_count);
    let state = Arc::new(GatewayState {
        paths: paths.clone(),
        storage: Arc::clone(&base_state.storage),
        config: Arc::clone(&base_state.config),
        config_write_lock: Arc::clone(&base_state.config_write_lock),
        memory: Arc::clone(&base_state.memory),
        memory_write_lock: Arc::clone(&base_state.memory_write_lock),
        supervisor: Arc::clone(&base_state.supervisor),
        platform: Arc::clone(&base_state.platform),
        token: base_state.token.clone(),
        web_dist_dir: None,
        default_worker_engine: base_state.default_worker_engine,
        local_model_dir: None,
        local_binary_ready: false,
        local_asr_ready: base_state.local_asr_ready,
        allow_loopback_ws: base_state.allow_loopback_ws,
        dashscope_circuit: Arc::clone(&base_state.dashscope_circuit),
        cpu_only: Arc::clone(&base_state.cpu_only),
        overlay_notifier: Some(Arc::new(move || {
            notify_cb.fetch_add(1, Ordering::AcqRel);
        })),
        utterance_settled_notifier: None,
        audio_cues: None,
        tray_sound_sync: None,
        skill_report: Arc::clone(&base_state.skill_report),
        ws_semaphore: Arc::clone(&base_state.ws_semaphore),
    });

    // Seed original key and confirm a normal save notifies exactly once.
    let app = build_router(Arc::clone(&state));
    let ok_resp = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/settings/asr")
            .header(header::AUTHORIZATION, format!("Bearer {}", state.token))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "dashscope_api_key": "sk-original-123" }).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(ok_resp.status(), StatusCode::OK);
    assert_eq!(notify_count.load(Ordering::Acquire), 1);
    assert_eq!(
        state.platform.read_secret("dashscope_api_key").unwrap(),
        Some("sk-original-123".to_string())
    );
    let epoch_before =
        doravoice_desktop::asr_router::dashscope_circuit_epoch(&state.dashscope_circuit);

    // Replace config.json with a directory so next_cfg.save() fails after Keychain mutation.
    let cfg_path = paths.config_path();
    let _ = std::fs::remove_file(&cfg_path);
    std::fs::create_dir_all(&cfg_path).unwrap();

    let fail_resp = tower_oneshot(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/settings/asr")
            .header(header::AUTHORIZATION, format!("Bearer {}", state.token))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "dashscope_api_key": "sk-new-should-rollback" }).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(fail_resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        state.platform.read_secret("dashscope_api_key").unwrap(),
        Some("sk-original-123".to_string())
    );
    let epoch_after =
        doravoice_desktop::asr_router::dashscope_circuit_epoch(&state.dashscope_circuit);
    assert_eq!(epoch_after, epoch_before + 1);
    assert_eq!(notify_count.load(Ordering::Acquire), 2);
}
