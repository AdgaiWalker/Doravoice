// Pure-Rust Alibaba Cloud Bailian (DashScope) WebSocket duplex ASR client.
// Protocol aligned with doravoice/packages/core/src/asr/dashscopeProvider.ts
// and DashScope /api-ws/v1/inference specification.
// TLS uses rustls + ring + webpki-roots ONLY (no aws-lc-rs, no openssl-sys).

use axum::http::header::HeaderName;
use axum::http::{header, HeaderValue, Uri};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use dv_core::audio_archive::f32_to_i16_pcm;
use dv_core::engine::{
    DASHSCOPE_STREAM_CHUNK_BYTES, DEFAULT_DASHSCOPE_MODEL, DEFAULT_DASHSCOPE_WS_URL,
};
use dv_core::protocol::WorkerSegment;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::timeout;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::Message as WsMessage;
use tokio_tungstenite::{client_async, WebSocketStream};

pub const TASK_START_TIMEOUT: Duration = Duration::from_secs(6);
pub const TASK_FINISH_TIMEOUT: Duration = Duration::from_secs(8);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Debug, Error)]
pub enum DashScopeError {
    #[error("missing DashScope API key")]
    MissingApiKey,
    #[error("invalid WebSocket URL: {0}")]
    InvalidUrl(String),
    #[error("connection failed: {0}")]
    Connect(String),
    #[error("task start timed out")]
    StartTimeout,
    #[error("task finish timed out")]
    FinishTimeout,
    #[error("task failed ({code}): {message}")]
    TaskFailed { code: String, message: String },
    #[error("websocket closed before completion")]
    ClosedEarly,
    #[error("protocol error: {0}")]
    Protocol(String),
}

impl DashScopeError {
    pub fn sanitized_message(&self, api_key: &str) -> String {
        sanitize_secret(&self.to_string(), api_key)
    }
}

pub fn sanitize_secret(raw: &str, api_key: &str) -> String {
    let mut out = raw.to_string();
    let trimmed_key = api_key.trim();
    if !trimmed_key.is_empty() {
        out = out.replace(trimmed_key, "[REDACTED]");
    }
    // Redact any accidental sk-... tokens (including Alibaba Bailian dotted workspace keys)
    let mut masked = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(idx) = rest.find("sk-") {
        masked.push_str(&rest[..idx]);
        let after = &rest[idx + 3..];
        let mut token_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_' || *b == b'.')
            .count();
        // Do not eat trailing sentence punctuation dots.
        while token_len > 0 && after.as_bytes()[token_len - 1] == b'.' {
            token_len -= 1;
        }
        if token_len >= 6 {
            masked.push_str("sk-[REDACTED]");
            rest = &after[token_len..];
        } else {
            masked.push_str("sk-");
            rest = after;
        }
    }
    masked.push_str(rest);
    // Redact Bearer header values if echoed back
    if let Some(pos) = masked.to_ascii_lowercase().find("bearer ") {
        let prefix_end = pos + 7;
        let tail = &masked[prefix_end..];
        let tok_len = tail
            .bytes()
            .take_while(|b| !b.is_ascii_whitespace() && *b != b'"' && *b != b'\'')
            .count();
        if tok_len >= 6 {
            let mut s = String::with_capacity(masked.len());
            s.push_str(&masked[..prefix_end]);
            s.push_str("[REDACTED]");
            s.push_str(&tail[tok_len..]);
            return s;
        }
    }
    masked
}

enum MaybeTlsStream {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl AsyncRead for MaybeTlsStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for MaybeTlsStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashScopePartialEvent {
    pub text: String,
    pub is_endpoint: bool,
    pub start_ms: u64,
    pub end_ms: u64,
    pub already_polished: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashScopeTranscript {
    pub text: String,
    pub segments: Vec<WorkerSegment>,
    pub latency_ms: u64,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashScopeConnectionCheck {
    pub model: String,
    pub ws_url: String,
    pub latency_ms: u64,
}

#[derive(Debug, Clone)]
pub struct DashScopeClient {
    pub ws_url: String,
    pub model: String,
    api_key: String,
}

/// Active live-streaming Bailian WebSocket session.
/// Audio chunks pushed via `send_pcm16_bytes` stream immediately to the server,
/// while the background reader task forwards `result-generated` partial/final frames
/// to `on_partial` in real time.
pub fn is_hard_cloud_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    [
        "arrearage",
        "access denied",
        "invalidapikey",
        "invalid_api_key",
        "unauthorized",
        "forbidden",
        "quota",
        "insufficient",
        "good standing",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DashScopeProtocol {
    DuplexInference,
    Realtime,
}

fn is_realtime_model(model: &str) -> bool {
    model.trim().to_ascii_lowercase().starts_with("qwen3-asr-")
}

fn percent_encode_query_value(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    for b in val.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}

fn resolve_dashscope_endpoint(ws_url: &str, model: &str) -> (String, DashScopeProtocol) {
    let trimmed = ws_url.trim();
    let protocol = if is_realtime_model(model) {
        DashScopeProtocol::Realtime
    } else {
        DashScopeProtocol::DuplexInference
    };

    let Ok(uri) = trimmed.parse::<Uri>() else {
        return (trimmed.to_string(), protocol);
    };
    let Some(scheme) = uri.scheme_str() else {
        return (trimmed.to_string(), protocol);
    };
    let Some(authority) = uri.authority() else {
        return (trimmed.to_string(), protocol);
    };
    let path = uri.path();
    let query_params: Vec<&str> = uri
        .query()
        .map(|q| {
            q.split('&')
                .filter(|p| !p.is_empty())
                .filter(|p| p.split('=').next() != Some("model"))
                .collect()
        })
        .unwrap_or_default();

    match protocol {
        DashScopeProtocol::Realtime => {
            let next_path = if path.is_empty() || path == "/" || path == "/api-ws/v1/inference" {
                "/api-ws/v1/realtime"
            } else {
                path
            };
            let mut next_params: Vec<String> =
                query_params.into_iter().map(ToString::to_string).collect();
            next_params.push(format!("model={}", percent_encode_query_value(model.trim())));
            let url = format!(
                "{scheme}://{authority}{next_path}?{}",
                next_params.join("&")
            );
            (url, protocol)
        }
        DashScopeProtocol::DuplexInference => {
            if path == "/api-ws/v1/realtime" {
                let mut url = format!("{scheme}://{authority}/api-ws/v1/inference");
                if !query_params.is_empty() {
                    url.push('?');
                    url.push_str(&query_params.join("&"));
                }
                (url, protocol)
            } else {
                (trimmed.to_string(), protocol)
            }
        }
    }
}

pub struct DashScopeStreamSession {
    task_id: String,
    protocol: DashScopeProtocol,
    api_key: String,
    model: String,
    started_at: Instant,
    fatal_error: Arc<std::sync::Mutex<Option<String>>>,
    sink: futures_util::stream::SplitSink<WebSocketStream<MaybeTlsStream>, WsMessage>,
    reader_task: tokio::task::JoinHandle<Result<(String, Vec<WorkerSegment>), DashScopeError>>,
}

impl Drop for DashScopeStreamSession {
    fn drop(&mut self) {
        self.reader_task.abort();
    }
}

impl DashScopeStreamSession {
    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn sanitize_error(&self, err: &DashScopeError) -> String {
        err.sanitized_message(&self.api_key)
    }

    pub fn fatal_error(&self) -> Option<String> {
        self.fatal_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub async fn send_pcm16_bytes(&mut self, bytes: &[u8]) -> Result<(), DashScopeError> {
        if let Some(msg) = self.fatal_error() {
            return Err(DashScopeError::TaskFailed {
                code: "stream_failed".to_string(),
                message: msg,
            });
        }
        if bytes.is_empty() {
            return Ok(());
        }
        for chunk in bytes.chunks(DASHSCOPE_STREAM_CHUNK_BYTES.max(2)) {
            if let Some(msg) = self.fatal_error() {
                return Err(DashScopeError::TaskFailed {
                    code: "stream_failed".to_string(),
                    message: msg,
                });
            }
            let frame = match self.protocol {
                DashScopeProtocol::Realtime => {
                    WsMessage::Text(build_realtime_audio_append_json(chunk).into())
                }
                DashScopeProtocol::DuplexInference => WsMessage::Binary(chunk.to_vec().into()),
            };
            let send_res = timeout(Duration::from_secs(4), self.sink.send(frame)).await;
            match send_res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    if let Some(msg) = self.fatal_error() {
                        return Err(DashScopeError::TaskFailed {
                            code: "stream_failed".to_string(),
                            message: msg,
                        });
                    }
                    return Err(DashScopeError::Protocol(sanitize_secret(
                        &e.to_string(),
                        &self.api_key,
                    )));
                }
                Err(_) => {
                    self.reader_task.abort();
                    return Err(DashScopeError::Protocol("stream_send_timeout".to_string()));
                }
            }
        }
        Ok(())
    }

    pub async fn finish(mut self) -> Result<DashScopeTranscript, DashScopeError> {
        let frames: Vec<String> = match self.protocol {
            DashScopeProtocol::Realtime => vec![
                build_realtime_commit_json(),
                build_realtime_finish_json(),
            ],
            DashScopeProtocol::DuplexInference => vec![build_finish_task_json(&self.task_id)],
        };
        for frame in frames {
            let send_res = timeout(
                Duration::from_secs(2),
                self.sink.send(WsMessage::Text(frame.into())),
            )
            .await;
            match send_res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    self.reader_task.abort();
                    let _ = timeout(Duration::from_secs(1), self.sink.close()).await;
                    return Err(DashScopeError::Protocol(sanitize_secret(
                        &e.to_string(),
                        &self.api_key,
                    )));
                }
                Err(_) => {
                    self.reader_task.abort();
                    let _ = timeout(Duration::from_secs(1), self.sink.close()).await;
                    return Err(DashScopeError::FinishTimeout);
                }
            }
        }

        let recv_res = timeout(TASK_FINISH_TIMEOUT, &mut self.reader_task).await;
        if recv_res.is_err() {
            self.reader_task.abort();
        }
        let _ = timeout(Duration::from_secs(1), self.sink.close()).await;

        match recv_res {
            Ok(Ok(Ok((text, segments)))) => Ok(DashScopeTranscript {
                text,
                segments,
                latency_ms: self.started_at.elapsed().as_millis() as u64,
                model: self.model.clone(),
            }),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(join_err)) => Err(DashScopeError::Protocol(format!(
                "stream reader task panicked: {join_err}"
            ))),
            Err(_) => Err(DashScopeError::FinishTimeout),
        }
    }

    pub async fn cancel(mut self) {
        self.reader_task.abort();
        let _ = timeout(Duration::from_secs(1), self.sink.close()).await;
    }
}

fn generate_task_id() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    // RFC 4122 v4 formatting
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{}-{}-{}-{}-{}",
        hex::encode(&b[0..4]),
        hex::encode(&b[4..6]),
        hex::encode(&b[6..8]),
        hex::encode(&b[8..10]),
        hex::encode(&b[10..16])
    )
}

fn build_tls_connector() -> Result<TlsConnector, DashScopeError> {
    let mut root_store = RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| DashScopeError::Connect(format!("tls config failed: {e}")))?
        .with_root_certificates(root_store)
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

fn is_valid_dns_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn is_official_dashscope_wss_url(ws_url: &str) -> bool {
    let Ok(uri) = ws_url.trim().parse::<Uri>() else {
        return false;
    };
    let scheme = uri.scheme_str().unwrap_or("").to_ascii_lowercase();
    let host = uri.host().unwrap_or("").to_ascii_lowercase();
    let port_ok = matches!(uri.port_u16(), None | Some(443));
    if scheme != "wss" || !port_ok {
        return false;
    }
    if matches!(
        host.as_str(),
        "dashscope.aliyuncs.com"
            | "dashscope-intl.aliyuncs.com"
            | "dashscope-us.aliyuncs.com"
    ) {
        return true;
    }
    let labels: Vec<&str> = host.split('.').collect();
    matches!(
        labels.as_slice(),
        [workspace, region, "maas", "aliyuncs", "com"]
            if is_valid_dns_label(workspace) && is_valid_dns_label(region)
    )
}

pub fn is_loopback_ws_url(ws_url: &str) -> bool {
    let Ok(uri) = ws_url.trim().parse::<Uri>() else {
        return false;
    };
    let host = uri.host().unwrap_or("").to_ascii_lowercase();
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

async fn connect_ws_direct(
    ws_url: &str,
    api_key: &str,
    realtime_beta: bool,
) -> Result<WebSocketStream<MaybeTlsStream>, DashScopeError> {
    let uri: Uri = ws_url
        .parse()
        .map_err(|e| DashScopeError::InvalidUrl(format!("{e}")))?;
    let scheme = uri
        .scheme_str()
        .ok_or_else(|| DashScopeError::InvalidUrl("missing ws:// or wss:// scheme".to_string()))?
        .to_ascii_lowercase();
    let host = uri
        .host()
        .ok_or_else(|| DashScopeError::InvalidUrl("missing host".to_string()))?
        .to_string();
    let is_loopback = matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "[::1]" | "::1"
    );
    let use_tls = match scheme.as_str() {
        "wss" => true,
        "ws" if is_loopback => false,
        "ws" => {
            return Err(DashScopeError::InvalidUrl(
                "plaintext ws:// is only allowed for loopback endpoints".to_string(),
            ));
        }
        other => {
            return Err(DashScopeError::InvalidUrl(format!(
                "unsupported scheme '{other}'"
            )));
        }
    };
    let port = uri.port_u16().unwrap_or(if use_tls { 443 } else { 80 });
    let addr = format!("{host}:{port}");

    // Connect directly via TcpStream (naturally bypasses HTTP/HTTPS env proxies).
    let tcp = timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| DashScopeError::Connect(format!("tcp connect timeout to {host}:{port}")))?
        .map_err(|e| DashScopeError::Connect(sanitize_secret(&e.to_string(), api_key)))?;
    let _ = tcp.set_nodelay(true);

    let io = if use_tls {
        let connector = build_tls_connector()?;
        let server_name = ServerName::try_from(host.clone())
            .map_err(|e| DashScopeError::InvalidUrl(format!("invalid TLS server name: {e}")))?;
        let tls = timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| DashScopeError::Connect(format!("tls handshake timeout to {host}")))?
            .map_err(|e| DashScopeError::Connect(sanitize_secret(&e.to_string(), api_key)))?;
        MaybeTlsStream::Tls(Box::new(tls))
    } else {
        MaybeTlsStream::Plain(tcp)
    };

    let mut req = ws_url
        .into_client_request()
        .map_err(|e| DashScopeError::InvalidUrl(format!("{e}")))?;
    let auth_val = HeaderValue::from_str(&format!("Bearer {api_key}"))
        .map_err(|_| DashScopeError::InvalidUrl("invalid Authorization header".to_string()))?;
    req.headers_mut().insert(header::AUTHORIZATION, auth_val);
    if realtime_beta {
        req.headers_mut().insert(
            HeaderName::from_static("openai-beta"),
            HeaderValue::from_static("realtime=v1"),
        );
    }

    let (ws_stream, _resp) = timeout(CONNECT_TIMEOUT, client_async(req, io))
        .await
        .map_err(|_| DashScopeError::Connect("websocket handshake timeout".to_string()))?
        .map_err(|e| DashScopeError::Connect(sanitize_secret(&e.to_string(), api_key)))?;

    Ok(ws_stream)
}

fn build_realtime_session_update_json() -> String {
    json!({
        "type": "session.update",
        "session": {
            "modalities": ["text"],
            "input_audio_format": "pcm",
            "sample_rate": 16000,
            "input_audio_transcription": { "language": "zh" },
            "turn_detection": null
        }
    })
    .to_string()
}

fn build_realtime_audio_append_json(chunk: &[u8]) -> String {
    json!({
        "type": "input_audio_buffer.append",
        "audio": BASE64.encode(chunk)
    })
    .to_string()
}

fn build_realtime_commit_json() -> String {
    json!({ "type": "input_audio_buffer.commit" }).to_string()
}

fn build_realtime_finish_json() -> String {
    json!({ "type": "session.finish" }).to_string()
}

fn parse_realtime_error(val: &Value, api_key: &str) -> DashScopeError {
    let code = sanitize_secret(
        val.pointer("/error/code")
            .or_else(|| val.pointer("/error/type"))
            .and_then(Value::as_str)
            .unwrap_or("realtime_error"),
        api_key,
    );
    let raw_msg = val
        .pointer("/error/message")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            let compact = val.to_string();
            compact.chars().take(320).collect()
        });
    DashScopeError::TaskFailed {
        code,
        message: sanitize_secret(&raw_msg, api_key),
    }
}

async fn realtime_handshake(
    sink: &mut futures_util::stream::SplitSink<WebSocketStream<MaybeTlsStream>, WsMessage>,
    stream: &mut futures_util::stream::SplitStream<WebSocketStream<MaybeTlsStream>>,
    api_key: &str,
) -> Result<(), DashScopeError> {
    let wait_created = timeout(TASK_START_TIMEOUT, async {
        while let Some(msg_res) = stream.next().await {
            let msg = msg_res.map_err(|e| {
                DashScopeError::Protocol(sanitize_secret(&e.to_string(), api_key))
            })?;
            match msg {
                WsMessage::Text(txt) => {
                    let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                        continue;
                    };
                    match val.get("type").and_then(Value::as_str).unwrap_or("") {
                        "session.created" => return Ok(()),
                        "error" => return Err(parse_realtime_error(&val, api_key)),
                        _ => {}
                    }
                }
                WsMessage::Close(_) => return Err(DashScopeError::ClosedEarly),
                _ => {}
            }
        }
        Err(DashScopeError::ClosedEarly)
    })
    .await;

    match wait_created {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err(DashScopeError::StartTimeout),
    }

    sink.send(WsMessage::Text(build_realtime_session_update_json().into()))
        .await
        .map_err(|e| DashScopeError::Protocol(sanitize_secret(&e.to_string(), api_key)))?;

    let wait_updated = timeout(TASK_START_TIMEOUT, async {
        while let Some(msg_res) = stream.next().await {
            let msg = msg_res.map_err(|e| {
                DashScopeError::Protocol(sanitize_secret(&e.to_string(), api_key))
            })?;
            match msg {
                WsMessage::Text(txt) => {
                    let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                        continue;
                    };
                    match val.get("type").and_then(Value::as_str).unwrap_or("") {
                        "session.updated" => return Ok(()),
                        "error" => return Err(parse_realtime_error(&val, api_key)),
                        _ => {}
                    }
                }
                WsMessage::Close(_) => return Err(DashScopeError::ClosedEarly),
                _ => {}
            }
        }
        Err(DashScopeError::ClosedEarly)
    })
    .await;

    match wait_updated {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(DashScopeError::StartTimeout),
    }
}

fn build_run_task_json(task_id: &str, model: &str) -> String {
    json!({
        "header": {
            "action": "run-task",
            "task_id": task_id,
            "streaming": "duplex",
        },
        "payload": {
            "task_group": "audio",
            "task": "asr",
            "function": "recognition",
            "model": model,
            "input": {},
            "parameters": {
                "format": "pcm",
                "sample_rate": 16000,
                "intermediate_result_enabled": true,
                "enable_punctuation_prediction": true,
                "enable_disfluency_removal": true,
                "enable_normalization": true,
            }
        }
    })
    .to_string()
}

fn build_finish_task_json(task_id: &str) -> String {
    json!({
        "header": {
            "action": "finish-task",
            "task_id": task_id,
            "streaming": "duplex",
        },
        "payload": {
            "input": {}
        }
    })
    .to_string()
}

fn parse_task_failed(val: &Value, api_key: &str) -> DashScopeError {
    let code = sanitize_secret(
        val.pointer("/header/error_code")
            .or_else(|| val.pointer("/payload/code"))
            .and_then(Value::as_str)
            .unwrap_or("task_failed"),
        api_key,
    );
    let raw_msg = val
        .pointer("/header/error_message")
        .or_else(|| val.pointer("/payload/message"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            // Fall back to sanitized compact JSON so unexpected error schemas stay diagnosable.
            let compact = val.to_string();
            compact.chars().take(320).collect()
        });
    DashScopeError::TaskFailed {
        code,
        message: sanitize_secret(&raw_msg, api_key),
    }
}

impl DashScopeClient {
    pub fn new(
        ws_url: Option<&str>,
        model: Option<&str>,
        api_key: impl Into<String>,
    ) -> Result<Self, DashScopeError> {
        Self::new_with_policy(ws_url, model, api_key, true)
    }

    /// Strict constructor for desktop Keychain/env credentials: allows ONLY exact
    /// official DashScope `wss://` endpoints (plus loopback when explicitly enabled in tests).
    pub fn sanitize_error(&self, err: &DashScopeError) -> String {
        err.sanitized_message(&self.api_key)
    }

    pub fn new_for_system_key(
        ws_url: Option<&str>,
        model: Option<&str>,
        api_key: impl Into<String>,
        allow_loopback: bool,
    ) -> Result<Self, DashScopeError> {
        let client = Self::new_with_policy(ws_url, model, api_key, false)?;
        let ok_official = is_official_dashscope_wss_url(&client.ws_url);
        let ok_loopback = allow_loopback && is_loopback_ws_url(&client.ws_url);
        if !ok_official && !ok_loopback {
            return Err(DashScopeError::InvalidUrl(
                "system_api_key_restricted_to_official_dashscope_wss".to_string(),
            ));
        }
        Ok(client)
    }

    pub fn new_with_policy(
        ws_url: Option<&str>,
        model: Option<&str>,
        api_key: impl Into<String>,
        allow_custom_wss: bool,
    ) -> Result<Self, DashScopeError> {
        let key = api_key.into().trim().to_string();
        if key.is_empty() {
            return Err(DashScopeError::MissingApiKey);
        }
        let url = ws_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_DASHSCOPE_WS_URL)
            .to_string();
        if allow_custom_wss {
            let Ok(uri) = url.parse::<Uri>() else {
                return Err(DashScopeError::InvalidUrl("malformed ws url".to_string()));
            };
            let scheme = uri.scheme_str().unwrap_or("").to_ascii_lowercase();
            let is_loopback = is_loopback_ws_url(&url);
            if !(scheme == "wss" || (scheme == "ws" && is_loopback)) {
                return Err(DashScopeError::InvalidUrl(
                    "plaintext ws:// is only allowed for loopback endpoints".to_string(),
                ));
            }
        }
        let model = model
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_DASHSCOPE_MODEL)
            .to_string();
        Ok(Self {
            ws_url: url,
            model,
            api_key: key,
        })
    }

    pub async fn test_connection(&self) -> Result<DashScopeConnectionCheck, DashScopeError> {
        let t0 = Instant::now();
        let (effective_url, protocol) = resolve_dashscope_endpoint(&self.ws_url, &self.model);

        if protocol == DashScopeProtocol::Realtime {
            let ws = connect_ws_direct(&effective_url, &self.api_key, true).await?;
            let (mut sink, mut stream) = ws.split();
            let hs = realtime_handshake(&mut sink, &mut stream, &self.api_key).await;
            let _ = sink
                .send(WsMessage::Text(build_realtime_finish_json().into()))
                .await;
            let _ = sink.close().await;
            return match hs {
                Ok(()) => Ok(DashScopeConnectionCheck {
                    model: self.model.clone(),
                    ws_url: effective_url,
                    latency_ms: t0.elapsed().as_millis() as u64,
                }),
                Err(e) => Err(e),
            };
        }

        let task_id = generate_task_id();
        let mut ws = connect_ws_direct(&effective_url, &self.api_key, false).await?;

        let run_task = build_run_task_json(&task_id, &self.model);
        ws.send(WsMessage::Text(run_task.into()))
            .await
            .map_err(|e| DashScopeError::Protocol(sanitize_secret(&e.to_string(), &self.api_key)))?;

        let started_res = timeout(TASK_START_TIMEOUT, async {
            while let Some(msg_res) = ws.next().await {
                let msg = msg_res.map_err(|e| {
                    DashScopeError::Protocol(sanitize_secret(&e.to_string(), &self.api_key))
                })?;
                match msg {
                    WsMessage::Text(txt) => {
                        let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                            continue;
                        };
                        let ev = val
                            .pointer("/header/event")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if ev == "task-started" {
                            return Ok(());
                        }
                        if ev == "task-failed" {
                            return Err(parse_task_failed(&val, &self.api_key));
                        }
                    }
                    WsMessage::Close(_) => return Err(DashScopeError::ClosedEarly),
                    _ => {}
                }
            }
            Err(DashScopeError::ClosedEarly)
        })
        .await;

        let _ = ws
            .send(WsMessage::Text(build_finish_task_json(&task_id).into()))
            .await;
        let _ = ws.close(None).await;

        match started_res {
            Ok(Ok(())) => Ok(DashScopeConnectionCheck {
                model: self.model.clone(),
                ws_url: effective_url,
                latency_ms: t0.elapsed().as_millis() as u64,
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(DashScopeError::StartTimeout),
        }
    }

    /// Opens a live duplex WebSocket session and awaits `task-started` (or `session.updated`
    /// for Realtime models). Callers stream PCM16 chunks with `send_pcm16_bytes` and receive
    /// real-time partials through `on_partial` BEFORE calling `finish()`.
    pub async fn start_stream(
        &self,
        on_partial: UnboundedSender<DashScopePartialEvent>,
    ) -> Result<DashScopeStreamSession, DashScopeError> {
        let started_at = Instant::now();
        let (effective_url, protocol) = resolve_dashscope_endpoint(&self.ws_url, &self.model);

        if protocol == DashScopeProtocol::Realtime {
            let ws = connect_ws_direct(&effective_url, &self.api_key, true).await?;
            let (mut sink, mut stream) = ws.split();
            if let Err(err) = realtime_handshake(&mut sink, &mut stream, &self.api_key).await {
                let _ = sink.close().await;
                return Err(err);
            }

            let api_key_for_recv = self.api_key.clone();
            let fatal_error: Arc<std::sync::Mutex<Option<String>>> =
                Arc::new(std::sync::Mutex::new(None));
            let fatal_for_recv = Arc::clone(&fatal_error);
            let reader_task = tokio::spawn(async move {
                let mut finals: Vec<String> = Vec::new();
                let mut segments: Vec<WorkerSegment> = Vec::new();
                let mut last_committed = String::new();
                let mut last_provisional = String::new();
                let mut finished = false;

                while let Some(msg_res) = stream.next().await {
                    let msg = match msg_res {
                        Ok(m) => m,
                        Err(e) => {
                            let err = DashScopeError::Protocol(sanitize_secret(
                                &e.to_string(),
                                &api_key_for_recv,
                            ));
                            *fatal_for_recv.lock().unwrap_or_else(|e| e.into_inner()) =
                                Some(err.sanitized_message(&api_key_for_recv));
                            return Err(err);
                        }
                    };
                    match msg {
                        WsMessage::Text(txt) => {
                            let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                                continue;
                            };
                            match val.get("type").and_then(Value::as_str).unwrap_or("") {
                                "conversation.item.input_audio_transcription.text" => {
                                    let text = val
                                        .get("text")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    let stash = val
                                        .get("stash")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    let combined = format!("{text}{stash}").trim().to_string();
                                    if combined.is_empty() {
                                        continue;
                                    }
                                    last_provisional = combined.clone();
                                    let _ = on_partial.send(DashScopePartialEvent {
                                        text: combined,
                                        is_endpoint: false,
                                        start_ms: 0,
                                        end_ms: 0,
                                        already_polished: false,
                                    });
                                }
                                "conversation.item.input_audio_transcription.completed" => {
                                    let transcript = val
                                        .get("transcript")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .trim()
                                        .to_string();
                                    if transcript.is_empty() {
                                        continue;
                                    }
                                    last_committed = transcript.clone();
                                    last_provisional.clear();
                                    finals.push(transcript.clone());
                                    segments.push(WorkerSegment {
                                        start_ms: 0,
                                        end_ms: 0,
                                        text: transcript.clone(),
                                    });
                                    let _ = on_partial.send(DashScopePartialEvent {
                                        text: transcript,
                                        is_endpoint: true,
                                        start_ms: 0,
                                        end_ms: 0,
                                        already_polished: true,
                                    });
                                }
                                "session.finished" => {
                                    finished = true;
                                    break;
                                }
                                "error" => {
                                    let err = parse_realtime_error(&val, &api_key_for_recv);
                                    *fatal_for_recv.lock().unwrap_or_else(|e| e.into_inner()) =
                                        Some(err.sanitized_message(&api_key_for_recv));
                                    return Err(err);
                                }
                                _ => {}
                            }
                        }
                        WsMessage::Close(_) => break,
                        _ => {}
                    }
                }

                if !finished {
                    let err = DashScopeError::ClosedEarly;
                    *fatal_for_recv.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(err.sanitized_message(&api_key_for_recv));
                    return Err(err);
                }

                if !last_provisional.is_empty() && last_provisional != last_committed {
                    finals.push(last_provisional.clone());
                    segments.push(WorkerSegment {
                        start_ms: 0,
                        end_ms: 0,
                        text: last_provisional,
                    });
                }

                Ok((finals.join("").trim().to_string(), segments))
            });

            return Ok(DashScopeStreamSession {
                task_id: String::new(),
                protocol,
                api_key: self.api_key.clone(),
                model: self.model.clone(),
                started_at,
                fatal_error,
                sink,
                reader_task,
            });
        }

        let task_id = generate_task_id();
        let ws = connect_ws_direct(&effective_url, &self.api_key, false).await?;
        let (mut sink, mut stream) = ws.split();

        let run_task = build_run_task_json(&task_id, &self.model);
        sink.send(WsMessage::Text(run_task.into()))
            .await
            .map_err(|e| DashScopeError::Protocol(sanitize_secret(&e.to_string(), &self.api_key)))?;

        let wait_start = timeout(TASK_START_TIMEOUT, async {
            while let Some(msg_res) = stream.next().await {
                let msg = msg_res.map_err(|e| {
                    DashScopeError::Protocol(sanitize_secret(&e.to_string(), &self.api_key))
                })?;
                match msg {
                    WsMessage::Text(txt) => {
                        let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                            continue;
                        };
                        if let Some(frame_tid) = val
                            .pointer("/header/task_id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            if frame_tid != task_id {
                                continue;
                            }
                        }
                        let ev = val
                            .pointer("/header/event")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if ev == "task-started" {
                            return Ok(());
                        }
                        if ev == "task-failed" {
                            return Err(parse_task_failed(&val, &self.api_key));
                        }
                    }
                    WsMessage::Close(_) => return Err(DashScopeError::ClosedEarly),
                    _ => {}
                }
            }
            Err(DashScopeError::ClosedEarly)
        })
        .await;

        match wait_start {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = sink.close().await;
                return Err(e);
            }
            Err(_) => {
                let _ = sink.close().await;
                return Err(DashScopeError::StartTimeout);
            }
        }

        let model_for_flag = self.model.clone();
        let api_key_for_recv = self.api_key.clone();
        let task_id_for_recv = task_id.clone();
        let fatal_error: Arc<std::sync::Mutex<Option<String>>> =
            Arc::new(std::sync::Mutex::new(None));
        let fatal_for_recv = Arc::clone(&fatal_error);
        let reader_task = tokio::spawn(async move {
            let mut finals: Vec<String> = Vec::new();
            let mut segments: Vec<WorkerSegment> = Vec::new();
            let mut last_committed = String::new();
            let mut last_provisional = String::new();
            let mut finished = false;

            while let Some(msg_res) = stream.next().await {
                let msg = match msg_res {
                    Ok(m) => m,
                    Err(e) => {
                        let err = DashScopeError::Protocol(sanitize_secret(
                            &e.to_string(),
                            &api_key_for_recv,
                        ));
                        *fatal_for_recv.lock().unwrap_or_else(|e| e.into_inner()) =
                            Some(err.sanitized_message(&api_key_for_recv));
                        return Err(err);
                    }
                };
                match msg {
                    WsMessage::Text(txt) => {
                        let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                            continue;
                        };
                        if let Some(frame_tid) = val
                            .pointer("/header/task_id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            if frame_tid != task_id_for_recv {
                                continue;
                            }
                        }
                        let ev = val
                            .pointer("/header/event")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        match ev {
                            "result-generated" => {
                                let Some(sentence) = val.pointer("/payload/output/sentence") else {
                                    continue;
                                };
                                if sentence
                                    .get("heartbeat")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false)
                                {
                                    continue;
                                }
                                let out_text = sentence
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim()
                                    .to_string();
                                if out_text.is_empty() {
                                    continue;
                                }
                                let is_end = sentence
                                    .get("sentence_end")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                let start_ms = sentence
                                    .get("begin_time")
                                    .or_else(|| sentence.get("start_time"))
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0);
                                let end_ms = sentence
                                    .get("end_time")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(start_ms)
                                    .max(start_ms);

                                if is_end {
                                    last_committed = out_text.clone();
                                    last_provisional.clear();
                                    finals.push(out_text.clone());
                                    segments.push(WorkerSegment {
                                        start_ms,
                                        end_ms,
                                        text: out_text.clone(),
                                    });
                                } else {
                                    last_provisional = out_text.clone();
                                }

                                let _ = on_partial.send(DashScopePartialEvent {
                                    text: out_text,
                                    is_endpoint: is_end,
                                    start_ms,
                                    end_ms,
                                    already_polished: is_end
                                        && model_for_flag.contains("message"),
                                });
                            }
                            "task-finished" => {
                                finished = true;
                                break;
                            }
                            "task-failed" => {
                                let err = parse_task_failed(&val, &api_key_for_recv);
                                *fatal_for_recv.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some(err.sanitized_message(&api_key_for_recv));
                                return Err(err);
                            }
                            _ => {}
                        }
                    }
                    WsMessage::Close(_) => break,
                    _ => {}
                }
            }

            if !finished {
                let err = DashScopeError::ClosedEarly;
                *fatal_for_recv.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(err.sanitized_message(&api_key_for_recv));
                return Err(err);
            }

            if !last_provisional.is_empty() && last_provisional != last_committed {
                finals.push(last_provisional.clone());
                segments.push(WorkerSegment {
                    start_ms: 0,
                    end_ms: 0,
                    text: last_provisional,
                });
            }

            Ok((finals.join("").trim().to_string(), segments))
        });

        Ok(DashScopeStreamSession {
            task_id,
            protocol,
            api_key: self.api_key.clone(),
            model: self.model.clone(),
            started_at,
            fatal_error,
            sink,
            reader_task,
        })
    }

    pub async fn transcribe_pcm(
        &self,
        pcm_f32: &[f32],
        on_partial: Option<UnboundedSender<DashScopePartialEvent>>,
    ) -> Result<DashScopeTranscript, DashScopeError> {
        let t0 = Instant::now();
        let dur_ms = (pcm_f32.len() as u64 * 1000) / 16_000;
        if pcm_f32.len() < 1600 {
            return Ok(DashScopeTranscript {
                text: String::new(),
                segments: Vec::new(),
                latency_ms: 0,
                model: self.model.clone(),
            });
        }

        let pcm_i16 = f32_to_i16_pcm(pcm_f32);
        let mut pcm_bytes = Vec::with_capacity(pcm_i16.len() * 2);
        for s in pcm_i16 {
            pcm_bytes.extend_from_slice(&s.to_le_bytes());
        }

        let (effective_url, protocol) = resolve_dashscope_endpoint(&self.ws_url, &self.model);

        if protocol == DashScopeProtocol::Realtime {
            let ws = connect_ws_direct(&effective_url, &self.api_key, true).await?;
            let (mut sink, mut stream) = ws.split();
            if let Err(err) = realtime_handshake(&mut sink, &mut stream, &self.api_key).await {
                let _ = sink.close().await;
                return Err(err);
            }

            let api_key_for_send = self.api_key.clone();
            let send_fut = async move {
                for chunk in pcm_bytes.chunks(DASHSCOPE_STREAM_CHUNK_BYTES.max(2)) {
                    sink.send(WsMessage::Text(
                        build_realtime_audio_append_json(chunk).into(),
                    ))
                    .await
                    .map_err(|e| {
                        DashScopeError::Protocol(sanitize_secret(&e.to_string(), &api_key_for_send))
                    })?;
                }
                sink.send(WsMessage::Text(build_realtime_commit_json().into()))
                    .await
                    .map_err(|e| {
                        DashScopeError::Protocol(sanitize_secret(&e.to_string(), &api_key_for_send))
                    })?;
                sink.send(WsMessage::Text(build_realtime_finish_json().into()))
                    .await
                    .map_err(|e| {
                        DashScopeError::Protocol(sanitize_secret(&e.to_string(), &api_key_for_send))
                    })?;
                Ok::<_, DashScopeError>(sink)
            };

            let api_key_for_recv = self.api_key.clone();
            let recv_fut = async move {
                let mut finals: Vec<String> = Vec::new();
                let mut segments: Vec<WorkerSegment> = Vec::new();
                let mut last_committed = String::new();
                let mut last_provisional = String::new();
                let mut finished = false;

                while let Some(msg_res) = stream.next().await {
                    let msg = msg_res.map_err(|e| {
                        DashScopeError::Protocol(sanitize_secret(&e.to_string(), &api_key_for_recv))
                    })?;
                    match msg {
                        WsMessage::Text(txt) => {
                            let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                                continue;
                            };
                            match val.get("type").and_then(Value::as_str).unwrap_or("") {
                                "conversation.item.input_audio_transcription.text" => {
                                    let text = val
                                        .get("text")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    let stash = val
                                        .get("stash")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    let combined = format!("{text}{stash}").trim().to_string();
                                    if combined.is_empty() {
                                        continue;
                                    }
                                    last_provisional = combined.clone();
                                    if let Some(tx) = &on_partial {
                                        let _ = tx.send(DashScopePartialEvent {
                                            text: combined,
                                            is_endpoint: false,
                                            start_ms: 0,
                                            end_ms: dur_ms,
                                            already_polished: false,
                                        });
                                    }
                                }
                                "conversation.item.input_audio_transcription.completed" => {
                                    let transcript = val
                                        .get("transcript")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .trim()
                                        .to_string();
                                    if transcript.is_empty() {
                                        continue;
                                    }
                                    last_committed = transcript.clone();
                                    last_provisional.clear();
                                    finals.push(transcript.clone());
                                    segments.push(WorkerSegment {
                                        start_ms: 0,
                                        end_ms: dur_ms,
                                        text: transcript.clone(),
                                    });
                                    if let Some(tx) = &on_partial {
                                        let _ = tx.send(DashScopePartialEvent {
                                            text: transcript,
                                            is_endpoint: true,
                                            start_ms: 0,
                                            end_ms: dur_ms,
                                            already_polished: true,
                                        });
                                    }
                                }
                                "session.finished" => {
                                    finished = true;
                                    break;
                                }
                                "error" => {
                                    return Err(parse_realtime_error(&val, &api_key_for_recv));
                                }
                                _ => {}
                            }
                        }
                        WsMessage::Close(_) => break,
                        _ => {}
                    }
                }

                if !finished {
                    return Err(DashScopeError::ClosedEarly);
                }

                if !last_provisional.is_empty() && last_provisional != last_committed {
                    finals.push(last_provisional.clone());
                    segments.push(WorkerSegment {
                        start_ms: 0,
                        end_ms: dur_ms,
                        text: last_provisional,
                    });
                }

                Ok((finals.join("").trim().to_string(), segments))
            };

            let mut send_handle = tokio::spawn(send_fut);
            let recv_res = timeout(TASK_FINISH_TIMEOUT, recv_fut).await;
            let send_ok = if !matches!(recv_res, Ok(Ok(_))) {
                send_handle.abort();
                false
            } else {
                match timeout(Duration::from_secs(2), &mut send_handle).await {
                    Ok(Ok(Ok(mut sink))) => {
                        let _ = timeout(Duration::from_secs(1), sink.close()).await;
                        true
                    }
                    Ok(Ok(Err(send_err))) => {
                        return Err(send_err);
                    }
                    _ => {
                        send_handle.abort();
                        false
                    }
                }
            };

            return match recv_res {
                Ok(Ok((text, segments))) if send_ok => Ok(DashScopeTranscript {
                    text,
                    segments,
                    latency_ms: t0.elapsed().as_millis() as u64,
                    model: self.model.clone(),
                }),
                Ok(Ok(_)) => Err(DashScopeError::Protocol(
                    "stream_send_incomplete".to_string(),
                )),
                Ok(Err(e)) => Err(e),
                Err(_) => Err(DashScopeError::FinishTimeout),
            };
        }

        let task_id = generate_task_id();
        let ws = connect_ws_direct(&effective_url, &self.api_key, false).await?;
        let (mut sink, mut stream) = ws.split();

        let run_task = build_run_task_json(&task_id, &self.model);
        sink.send(WsMessage::Text(run_task.into()))
            .await
            .map_err(|e| DashScopeError::Protocol(sanitize_secret(&e.to_string(), &self.api_key)))?;

        // Phase 1: wait for task-started
        let wait_start = timeout(TASK_START_TIMEOUT, async {
            while let Some(msg_res) = stream.next().await {
                let msg = msg_res.map_err(|e| {
                    DashScopeError::Protocol(sanitize_secret(&e.to_string(), &self.api_key))
                })?;
                match msg {
                    WsMessage::Text(txt) => {
                        let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                            continue;
                        };
                        if let Some(frame_tid) = val
                            .pointer("/header/task_id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            if frame_tid != task_id {
                                continue;
                            }
                        }
                        let ev = val
                            .pointer("/header/event")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if ev == "task-started" {
                            return Ok(());
                        }
                        if ev == "task-failed" {
                            return Err(parse_task_failed(&val, &self.api_key));
                        }
                    }
                    WsMessage::Close(_) => return Err(DashScopeError::ClosedEarly),
                    _ => {}
                }
            }
            Err(DashScopeError::ClosedEarly)
        })
        .await;

        match wait_start {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = sink.close().await;
                return Err(e);
            }
            Err(_) => {
                let _ = sink.close().await;
                return Err(DashScopeError::StartTimeout);
            }
        }

        // Phase 2: stream binary PCM16 chunks + finish-task concurrently while reading events
        let model_for_flag = self.model.clone();
        let api_key_for_send = self.api_key.clone();
        let task_id_for_send = task_id.clone();

        let send_fut = async move {
            for chunk in pcm_bytes.chunks(DASHSCOPE_STREAM_CHUNK_BYTES.max(2)) {
                sink.send(WsMessage::Binary(chunk.to_vec().into()))
                    .await
                    .map_err(|e| {
                        DashScopeError::Protocol(sanitize_secret(&e.to_string(), &api_key_for_send))
                    })?;
            }
            sink.send(WsMessage::Text(
                build_finish_task_json(&task_id_for_send).into(),
            ))
            .await
            .map_err(|e| {
                DashScopeError::Protocol(sanitize_secret(&e.to_string(), &api_key_for_send))
            })?;
            Ok::<_, DashScopeError>(sink)
        };

        let api_key_for_recv = self.api_key.clone();
        let task_id_for_recv = task_id.clone();
        let recv_fut = async move {
            let mut finals: Vec<String> = Vec::new();
            let mut segments: Vec<WorkerSegment> = Vec::new();
            let mut last_committed = String::new();
            let mut last_provisional = String::new();
            let mut finished = false;

            while let Some(msg_res) = stream.next().await {
                let msg = msg_res.map_err(|e| {
                    DashScopeError::Protocol(sanitize_secret(&e.to_string(), &api_key_for_recv))
                })?;
                match msg {
                    WsMessage::Text(txt) => {
                        let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                            continue;
                        };
                        if let Some(frame_tid) = val
                            .pointer("/header/task_id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        {
                            if frame_tid != task_id_for_recv {
                                continue;
                            }
                        }
                        let ev = val
                            .pointer("/header/event")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        match ev {
                            "result-generated" => {
                                let Some(sentence) = val.pointer("/payload/output/sentence") else {
                                    continue;
                                };
                                if sentence
                                    .get("heartbeat")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false)
                                {
                                    continue;
                                }
                                let out_text = sentence
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim()
                                    .to_string();
                                if out_text.is_empty() {
                                    continue;
                                }
                                let is_end = sentence
                                    .get("sentence_end")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                let start_ms = sentence
                                    .get("begin_time")
                                    .or_else(|| sentence.get("start_time"))
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0);
                                let end_ms = sentence
                                    .get("end_time")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(dur_ms)
                                    .max(start_ms);

                                if is_end {
                                    last_committed = out_text.clone();
                                    last_provisional.clear();
                                    finals.push(out_text.clone());
                                    segments.push(WorkerSegment {
                                        start_ms,
                                        end_ms,
                                        text: out_text.clone(),
                                    });
                                } else {
                                    last_provisional = out_text.clone();
                                }

                                if let Some(tx) = &on_partial {
                                    let _ = tx.send(DashScopePartialEvent {
                                        text: out_text,
                                        is_endpoint: is_end,
                                        start_ms,
                                        end_ms,
                                        already_polished: is_end
                                            && model_for_flag.contains("message"),
                                    });
                                }
                            }
                            "task-finished" => {
                                finished = true;
                                break;
                            }
                            "task-failed" => {
                                return Err(parse_task_failed(&val, &api_key_for_recv));
                            }
                            _ => {}
                        }
                    }
                    WsMessage::Close(_) => break,
                    _ => {}
                }
            }

            if !finished {
                return Err(DashScopeError::ClosedEarly);
            }

            if !last_provisional.is_empty() && last_provisional != last_committed {
                finals.push(last_provisional.clone());
                segments.push(WorkerSegment {
                    start_ms: 0,
                    end_ms: dur_ms,
                    text: last_provisional,
                });
            }

            Ok((finals.join("").trim().to_string(), segments))
        };

        let mut send_handle = tokio::spawn(send_fut);
        let recv_res = timeout(TASK_FINISH_TIMEOUT, recv_fut).await;
        let send_ok = if !matches!(recv_res, Ok(Ok(_))) {
            send_handle.abort();
            false
        } else {
            match timeout(Duration::from_secs(2), &mut send_handle).await {
                Ok(Ok(Ok(mut sink))) => {
                    let _ = timeout(Duration::from_secs(1), sink.close()).await;
                    true
                }
                Ok(Ok(Err(send_err))) => {
                    return Err(send_err);
                }
                _ => {
                    send_handle.abort();
                    false
                }
            }
        };

        match recv_res {
            Ok(Ok((text, segments))) if send_ok => Ok(DashScopeTranscript {
                text,
                segments,
                latency_ms: t0.elapsed().as_millis() as u64,
                model: self.model.clone(),
            }),
            Ok(Ok(_)) => Err(DashScopeError::Protocol(
                "stream_send_incomplete".to_string(),
            )),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(DashScopeError::FinishTimeout),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_secret_redacts_api_keys_and_bearer_tokens() {
        let key = "sk-abc123def456xyz789";
        let msg = format!("upstream rejected Authorization: Bearer {key} for {key}");
        let cleaned = sanitize_secret(&msg, key);
        assert!(!cleaned.contains(key));
        assert!(cleaned.contains("[REDACTED]"));

        let other = "unexpected error with sk-deadbeef123456 in body";
        let cleaned2 = sanitize_secret(other, "different-key");
        assert!(!cleaned2.contains("deadbeef123456"));
        assert!(cleaned2.contains("sk-[REDACTED]"));

        // 117-char dotted Alibaba Bailian workspace key
        let dotted = format!("sk-sp.{}", "A".repeat(42) + "." + &"z9_0".repeat(16) + "QWE");
        let cleaned3 = sanitize_secret(&format!("failed with {dotted}."), "different");
        assert!(!cleaned3.contains("z9_0"));
        assert!(!cleaned3.contains("QWE"));
        assert!(cleaned3.ends_with("sk-[REDACTED]."));
    }
}
