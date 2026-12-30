// Contract aligned with soniqo/speech-swift (Apache-2.0)

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use dv_core::audio_archive::{encode_wav_pcm16, f32_to_i16_pcm};
use dv_core::engine::{
    validate_local_model_dir, AsrWorkerEngine, EngineError, SpeechSwiftConfig, TranscribeInput,
    TranscribeOutput,
};
use dv_core::protocol::{WorkerEngineKind, WorkerSegment};
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const SERVER_HEALTH_TIMEOUT: Duration = Duration::from_secs(12);
const SERVER_REQUEST_TIMEOUT: Duration = Duration::from_secs(90);
const DEFAULT_SERVER_MODEL_ALIAS: &str = "qwen3-asr-0.6b-mlx-int4";

static CACHE_SEQ: AtomicU64 = AtomicU64::new(1);

struct WarmSpeechServer {
    child: Child,
    port: u16,
    cache_root: PathBuf,
    model_dir: PathBuf,
    model_alias: String,
}

impl WarmSpeechServer {
    fn shutdown(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.cache_root);
    }
}

impl Drop for WarmSpeechServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Resolves the `speech-server` binary without triggering any downloads.
pub fn resolve_server_binary(explicit_cli_or_bin: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DORAVOICE_SPEECH_SERVER_BIN")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
    {
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(p) = explicit_cli_or_bin {
        if p.file_name().and_then(|n| n.to_str()) == Some("speech-server") && p.is_file() {
            return Some(p.to_path_buf());
        }
        if let Some(parent) = p.parent() {
            let sibling = parent.join("speech-server");
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let c1 = parent.join("speech-server");
            if c1.is_file() {
                return Some(c1);
            }
            let c2 = parent.join("vendor/speech-swift/speech-server");
            if c2.is_file() {
                return Some(c2);
            }
            let c3 = parent.join("../Resources/speech-swift/speech-server");
            if c3.is_file() {
                return Some(c3);
            }
        }
    }
    let repo_vendor = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/speech-swift/speech-server");
    if repo_vendor.is_file() {
        return Some(repo_vendor);
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let c = home.join(".doravoice/bin/speech-server");
        if c.is_file() {
            return Some(c);
        }
    }
    find_in_path("speech-server")
}

/// Resolves the `speech` CLI binary without triggering any downloads.
pub fn resolve_cli_binary(explicit_cli: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit_cli {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
        return None;
    }
    if let Some(p) = std::env::var_os("DORAVOICE_SPEECH_SWIFT_BIN")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
    {
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let c1 = parent.join("speech");
            if c1.is_file() {
                return Some(c1);
            }
            let c2 = parent.join("vendor/speech-swift/speech");
            if c2.is_file() {
                return Some(c2);
            }
            let c3 = parent.join("../Resources/speech-swift/speech");
            if c3.is_file() {
                return Some(c3);
            }
        }
    }
    let repo_vendor = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/speech-swift/speech");
    if repo_vendor.is_file() {
        return Some(repo_vendor);
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let c = home.join(".doravoice/bin/speech");
        if c.is_file() {
            return Some(c);
        }
    }
    find_in_path("speech").or_else(|| find_in_path("speech-swift"))
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Resolves a default verified local Qwen3-ASR model directory (no symlinks, no network fetch).
pub fn resolve_default_local_model_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DORAVOICE_LOCAL_MODEL_DIR")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
    {
        if validate_local_model_dir(&p).is_ok() {
            return Some(p);
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let candidates = [
        home.join("Library/Caches/qwen3-speech/models/mlx-community/Qwen3-ASR-0.6B-4bit"),
        home.join("Library/Caches/qwen3-speech/models/aufklarer/Qwen3-ASR-0.6B-MLX-4bit"),
        home.join("Library/Caches/qwen3-speech/models/mlx-community/Qwen3-ASR-0.6B-8bit"),
        home.join("Library/Caches/qwen3-speech/models/aufklarer/Qwen3-ASR-0.6B-MLX-8bit"),
    ];
    candidates
        .into_iter()
        .find(|p| validate_local_model_dir(p).is_ok())
}

/// Extracts `(cache_base_root, "<org>/<repo>")` from a model path structured as
/// `<base>/qwen3-speech/models/<org>/<repo>` or `<root>/<org>/<repo>`.
pub fn extract_model_id_and_cache_root(model_dir: &Path) -> (Option<PathBuf>, String) {
    let repo = model_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let org = model_dir
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let model_id = if !org.is_empty() && !repo.is_empty() {
        format!("{org}/{repo}")
    } else {
        repo
    };

    // Walk up past `<repo>` -> `<org>` -> `models` -> `qwen3-speech` -> `<base>`
    let cache_root = model_dir
        .parent()
        .and_then(Path::parent)
        .and_then(|models_dir| {
            if models_dir.file_name().and_then(|s| s.to_str()) == Some("models") {
                models_dir.parent().and_then(|qwen_dir| {
                    if qwen_dir.file_name().and_then(|s| s.to_str()) == Some("qwen3-speech") {
                        qwen_dir.parent().map(Path::to_path_buf)
                    } else {
                        None
                    }
                })
            } else {
                None
            }
        });

    (cache_root, model_id)
}

fn detect_quant_bits(model_dir: &Path, model_id: &str) -> u32 {
    let cfg_path = model_dir.join("config.json");
    if let Ok(raw) = fs::read_to_string(&cfg_path) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if let Some(bits) = val
                .pointer("/quantization/bits")
                .or_else(|| val.pointer("/quantization_config/bits"))
                .and_then(Value::as_u64)
            {
                return bits as u32;
            }
        }
    }
    if model_id.to_ascii_lowercase().contains("8bit") {
        8
    } else {
        4
    }
}

fn server_model_mapping(model_dir: &Path, model_id: &str) -> (&'static str, &'static str) {
    let lower = model_id.to_ascii_lowercase();
    let bits = detect_quant_bits(model_dir, model_id);
    if lower.contains("1.7b") {
        ("qwen3-asr-1.7b-mlx-int8", "aufklarer/Qwen3-ASR-1.7B-MLX-8bit")
    } else if bits >= 8 {
        ("qwen3-asr-0.6b-mlx-int4", "aufklarer/Qwen3-ASR-0.6B-MLX-8bit")
    } else {
        (DEFAULT_SERVER_MODEL_ALIAS, "aufklarer/Qwen3-ASR-0.6B-MLX-4bit")
    }
}

/// Builds a private real-directory hardlink cache tree matching
/// `HuggingFaceDownloader.resolveBaseCacheDir("qwen3-speech")` layout:
/// `<cache_root>/qwen3-speech/models/<org>/<repo>`.
/// Uses real directories + hardlinks (zero extra disk space, zero symlinks).
fn prepare_hardlinked_cache(model_dir: &Path, target_repo_id: &str) -> Result<PathBuf, EngineError> {
    let seq = CACHE_SEQ.fetch_add(1, Ordering::Relaxed);
    let cache_root = std::env::temp_dir().join(format!(
        "dv-speech-cache-{}-{seq}",
        std::process::id()
    ));
    let dest_dir = cache_root
        .join("qwen3-speech")
        .join("models")
        .join(target_repo_id);
    fs::create_dir_all(&dest_dir).map_err(|e| {
        EngineError::InferenceFailed(format!("failed creating speech-server cache dir: {e}"))
    })?;

    let entries = fs::read_dir(model_dir).map_err(|e| {
        let _ = fs::remove_dir_all(&cache_root);
        EngineError::InferenceFailed(format!("failed reading model_dir: {e}"))
    })?;

    for entry_res in entries {
        let entry = entry_res.map_err(|e| {
            let _ = fs::remove_dir_all(&cache_root);
            EngineError::InferenceFailed(format!("failed iterating model_dir: {e}"))
        })?;
        let src = entry.path();
        if !src.is_file() {
            continue;
        }
        let dst = dest_dir.join(entry.file_name());
        if fs::hard_link(&src, &dst).is_err() {
            fs::copy(&src, &dst).map_err(|e| {
                let _ = fs::remove_dir_all(&cache_root);
                EngineError::InferenceFailed(format!(
                    "failed linking model asset '{}': {e}",
                    src.display()
                ))
            })?;
        }
    }

    Ok(cache_root)
}

fn pick_ephemeral_port() -> Result<u16, EngineError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| EngineError::InferenceFailed(format!("failed allocating port: {e}")))?;
    Ok(listener
        .local_addr()
        .map_err(|e| EngineError::InferenceFailed(format!("failed reading port: {e}")))?
        .port())
}

fn decode_chunked_body(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < raw.len() {
        let Some(rel_end) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_line = String::from_utf8_lossy(&raw[pos..pos + rel_end]);
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let Ok(chunk_len) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        if chunk_len == 0 {
            break;
        }
        pos += rel_end + 2;
        if pos + chunk_len > raw.len() {
            out.extend_from_slice(&raw[pos..]);
            break;
        }
        out.extend_from_slice(&raw[pos..pos + chunk_len]);
        pos += chunk_len + 2;
    }
    out
}

fn http_request_local(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    req_timeout: Duration,
) -> Result<(u16, Vec<u8>), EngineError> {
    let addr = format!("127.0.0.1:{port}");
    let sock_addr: std::net::SocketAddr = addr
        .parse()
        .map_err(|e| EngineError::InferenceFailed(format!("invalid local addr: {e}")))?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, Duration::from_secs(2))
        .map_err(|e| EngineError::InferenceFailed(format!("speech-server connect failed: {e}")))?;
    let _ = stream.set_read_timeout(Some(req_timeout));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let body_bytes = body.unwrap_or(&[]);
    let mut req = if body.is_some() {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body_bytes.len()
        )
        .into_bytes()
    } else {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )
        .into_bytes()
    };
    req.extend_from_slice(body_bytes);

    stream
        .write_all(&req)
        .map_err(|e| EngineError::InferenceFailed(format!("speech-server write failed: {e}")))?;
    let _ = stream.flush();

    let mut resp = Vec::new();
    stream
        .read_to_end(&mut resp)
        .map_err(|e| EngineError::InferenceFailed(format!("speech-server read failed: {e}")))?;

    let Some(hdr_end) = resp.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err(EngineError::InferenceFailed(
            "malformed HTTP response from speech-server".to_string(),
        ));
    };
    let headers = String::from_utf8_lossy(&resp[..hdr_end]);
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(500);
    let raw_body = &resp[hdr_end + 4..];
    let is_chunked = headers
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked");
    let decoded_body = if is_chunked {
        decode_chunked_body(raw_body)
    } else {
        raw_body.to_vec()
    };
    Ok((status, decoded_body))
}

/// Parses the transcript text from `speech transcribe` CLI stdout.
/// `speech` prints progress lines followed by `Result: <transcript>`.
pub fn parse_speech_cli_stdout(stdout: &str) -> String {
    if let Some(line) = stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with("Result:"))
    {
        return line
            .trim_start()
            .strip_prefix("Result:")
            .unwrap_or("")
            .trim()
            .to_string();
    }
    stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| {
            !l.is_empty()
                && !l.starts_with("Loading ")
                && !l.starts_with("Loaded ")
                && !l.starts_with("Found ")
                && !l.starts_with("Applied ")
                && !l.starts_with("Transcribing")
                && !l.starts_with("Time:")
                && !l.starts_with('[')
        })
        .unwrap_or("")
        .to_string()
}

/// Local zero-Python MLX Swift `Qwen3-ASR` worker adapter.
///
/// Enforces ADR-001 safety invariants:
/// - Explicit local `model_dir` only (no `-m "0.6B"` silent network fetches).
/// - Rejects symlinked model directories (`ENOTDIR` guard in `speech-swift`).
/// - Always sets `HF_HUB_OFFLINE=1` so silent downloads cannot happen.
/// - Prefers persistent warm `speech-server` (`~280 ms` per 7.5s audio) via hardlinked
///   cache root; cleanly falls back to `speech transcribe` CLI if needed.
/// - Bounded MLX buffer cache (`512 MB` default) and clean process teardown on `Drop`.
pub struct SpeechSwiftEngine {
    config: Option<SpeechSwiftConfig>,
    explicit_bin: Option<PathBuf>,
    server: Option<WarmSpeechServer>,
}

impl Default for SpeechSwiftEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl SpeechSwiftEngine {
    pub fn new() -> Self {
        Self {
            config: None,
            explicit_bin: None,
            server: None,
        }
    }

    pub fn with_binary(binary_path: impl Into<PathBuf>) -> Self {
        Self {
            config: None,
            explicit_bin: Some(binary_path.into()),
            server: None,
        }
    }

    pub fn config(&self) -> Option<&SpeechSwiftConfig> {
        self.config.as_ref()
    }

    fn ensure_warm_server(
        &mut self,
        cfg: &SpeechSwiftConfig,
    ) -> Result<Option<(u16, String)>, EngineError> {
        if let Some(srv) = &mut self.server {
            let alive = srv.child.try_wait().ok().flatten().is_none();
            if alive && srv.model_dir == cfg.model_dir {
                return Ok(Some((srv.port, srv.model_alias.clone())));
            }
            srv.shutdown();
            self.server = None;
        }

        let Some(server_bin) = resolve_server_binary(self.explicit_bin.as_deref()) else {
            return Ok(None);
        };

        let (_, model_id) = extract_model_id_and_cache_root(&cfg.model_dir);
        let (model_alias, target_repo_id) = server_model_mapping(&cfg.model_dir, &model_id);
        let cache_root = prepare_hardlinked_cache(&cfg.model_dir, target_repo_id)?;
        let port = match pick_ephemeral_port() {
            Ok(p) => p,
            Err(e) => {
                let _ = fs::remove_dir_all(&cache_root);
                return Err(e);
            }
        };

        let mut cmd = Command::new(&server_bin);
        cmd.arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port.to_string())
            .env("HF_HUB_OFFLINE", "1")
            .env("QWEN3_CACHE_DIR", &cache_root)
            .env("QWEN3_ASR_CACHE_DIR", &cache_root)
            .env(
                "MLX_METAL_CACHE_LIMIT_MB",
                cfg.mlx_cache_limit_mb.to_string(),
            )
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = fs::remove_dir_all(&cache_root);
                return Err(EngineError::InferenceFailed(format!(
                    "failed spawning {}: {e}",
                    server_bin.display()
                )));
            }
        };

        let deadline = Instant::now() + SERVER_HEALTH_TIMEOUT;
        let mut healthy = false;
        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
            if let Ok((status, _)) =
                http_request_local(port, "GET", "/health", None, Duration::from_secs(1))
            {
                if status == 200 {
                    healthy = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        if !healthy {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&cache_root);
            return Err(EngineError::InferenceFailed(
                "speech-server failed health check before timeout".to_string(),
            ));
        }

        self.server = Some(WarmSpeechServer {
            child,
            port,
            cache_root,
            model_dir: cfg.model_dir.clone(),
            model_alias: model_alias.to_string(),
        });
        Ok(Some((port, model_alias.to_string())))
    }

    fn transcribe_via_cli(
        &self,
        cli_bin: &Path,
        cfg: &SpeechSwiftConfig,
        input: &TranscribeInput<'_>,
    ) -> Result<TranscribeOutput, EngineError> {
        let i16_samples = f32_to_i16_pcm(input.pcm_f32);
        let wav_bytes = encode_wav_pcm16(&i16_samples, input.sample_rate, 1);
        let tmp_wav = std::env::temp_dir().join(format!(
            "dv-speech-swift-{}-{}.wav",
            std::process::id(),
            input.pcm_f32.len()
        ));
        fs::write(&tmp_wav, &wav_bytes)
            .map_err(|e| EngineError::InferenceFailed(format!("wav scratch write failed: {e}")))?;

        let (cache_root, model_id) = extract_model_id_and_cache_root(&cfg.model_dir);

        let mut cmd = Command::new(cli_bin);
        cmd.arg("transcribe")
            .arg("--engine")
            .arg("qwen3")
            .arg("-m")
            .arg(&model_id);
        if let Some(lang) = input.language {
            cmd.arg("--language").arg(lang);
        }
        if !input.hotwords.is_empty() {
            cmd.arg("--context").arg(input.hotwords.join(", "));
        }
        cmd.arg(&tmp_wav)
            .env("HF_HUB_OFFLINE", "1")
            .env(
                "MLX_METAL_CACHE_LIMIT_MB",
                cfg.mlx_cache_limit_mb.to_string(),
            );
        if let Some(root) = cache_root {
            cmd.env("QWEN3_CACHE_DIR", &root);
            cmd.env("QWEN3_ASR_CACHE_DIR", &root);
        }

        let output = cmd.output();
        let _ = fs::remove_file(&tmp_wav);

        let out = output.map_err(|e| {
            EngineError::InferenceFailed(format!("failed to launch {}: {e}", cli_bin.display()))
        })?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Err(EngineError::InferenceFailed(format!(
                "speech CLI exited with {}: {stderr} {stdout}",
                out.status
            )));
        }

        let stdout = String::from_utf8_lossy(&out.stdout);
        let text = parse_speech_cli_stdout(&stdout);
        let dur_ms = (input.pcm_f32.len() as u64 * 1000) / 16_000;
        let segments = if text.is_empty() {
            Vec::new()
        } else {
            vec![WorkerSegment {
                start_ms: 0,
                end_ms: dur_ms,
                text: text.clone(),
            }]
        };

        Ok(TranscribeOutput {
            text,
            segments,
            engine_used: if cfg.cpu_only || input.cpu_only {
                "speech-swift-cpu".to_string()
            } else {
                "speech-swift-mlx".to_string()
            },
        })
    }
}

impl Drop for SpeechSwiftEngine {
    fn drop(&mut self) {
        if let Some(mut srv) = self.server.take() {
            srv.shutdown();
        }
    }
}

impl AsrWorkerEngine for SpeechSwiftEngine {
    fn kind(&self) -> WorkerEngineKind {
        WorkerEngineKind::SpeechSwift
    }

    fn name(&self) -> &'static str {
        "speech-swift"
    }

    fn supports_gpu(&self) -> bool {
        cfg!(all(target_os = "macos", target_arch = "aarch64"))
    }

    fn warmup(&mut self, model_dir: Option<&Path>, cpu_only: bool) -> Result<(), EngineError> {
        let dir = model_dir.ok_or(EngineError::MissingModelDir)?;
        let validated = validate_local_model_dir(dir)?;
        let cfg = SpeechSwiftConfig::new(validated, cpu_only)?;
        cfg.validate()?;
        if let Some(srv) = &mut self.server {
            if srv.model_dir != cfg.model_dir {
                srv.shutdown();
                self.server = None;
            }
        }
        // Actually preload weights into MLX memory when `speech-server` and local weights exist
        // (skip when only validating an empty temp directory in unit tests).
        let has_weights = cfg.model_dir.join("config.json").is_file();
        if has_weights {
            if let Ok(Some((port, model_alias))) = self.ensure_warm_server(&cfg) {
                let silence = vec![0i16; 1600]; // 100ms @ 16kHz
                let wav = encode_wav_pcm16(&silence, 16_000, 1);
                let payload = serde_json::to_vec(&json!({
                    "audio_base64": BASE64.encode(&wav),
                    "model": model_alias,
                    "language": "zh",
                }))
                .unwrap_or_default();
                let _ = http_request_local(
                    port,
                    "POST",
                    "/transcribe",
                    Some(&payload),
                    Duration::from_secs(30),
                );
            }
        }
        self.config = Some(cfg);
        Ok(())
    }

    fn transcribe(&mut self, input: &TranscribeInput<'_>) -> Result<TranscribeOutput, EngineError> {
        if input.sample_rate != 16_000 {
            return Err(EngineError::UnsupportedSampleRate(input.sample_rate));
        }
        if let Some(dir) = input.model_dir {
            let needs_reload = self
                .config
                .as_ref()
                .map(|c| c.model_dir != dir || c.cpu_only != input.cpu_only)
                .unwrap_or(true);
            if needs_reload {
                self.warmup(Some(dir), input.cpu_only)?;
            }
        }
        let cfg = self
            .config
            .clone()
            .ok_or(EngineError::MissingModelDir)?;
        cfg.validate()?;

        // Prefer persistent warm `speech-server` for ~280ms latency on repeated utterances
        let server_attempt = self.ensure_warm_server(&cfg);
        if let Ok(Some((port, model_alias))) = server_attempt {
            let i16_samples = f32_to_i16_pcm(input.pcm_f32);
            let wav_bytes = encode_wav_pcm16(&i16_samples, input.sample_rate, 1);
            let mut body_obj = json!({
                "audio_base64": BASE64.encode(&wav_bytes),
                "model": model_alias,
            });
            if let Some(lang) = input.language {
                body_obj["language"] = json!(lang);
            }
            let payload = serde_json::to_vec(&body_obj).map_err(|e| {
                EngineError::InferenceFailed(format!("failed serializing request: {e}"))
            })?;
            match http_request_local(
                port,
                "POST",
                "/transcribe",
                Some(&payload),
                SERVER_REQUEST_TIMEOUT,
            ) {
                Ok((200, resp_bytes)) => {
                    let parsed: Value = serde_json::from_slice(&resp_bytes).map_err(|e| {
                        EngineError::InferenceFailed(format!(
                            "invalid JSON from speech-server: {e}"
                        ))
                    })?;
                    let text = parsed
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let dur_ms = (input.pcm_f32.len() as u64 * 1000) / 16_000;
                    let segments = if text.is_empty() {
                        Vec::new()
                    } else {
                        vec![WorkerSegment {
                            start_ms: 0,
                            end_ms: dur_ms,
                            text: text.clone(),
                        }]
                    };
                    return Ok(TranscribeOutput {
                        text,
                        segments,
                        engine_used: "speech-swift-mlx".to_string(),
                    });
                }
                Ok((code, resp_bytes)) => {
                    tracing::warn!(
                        "speech-server HTTP {code}: {}",
                        String::from_utf8_lossy(&resp_bytes)
                    );
                }
                Err(err) => {
                    tracing::warn!("speech-server request failed ({err}); falling back to CLI");
                    if let Some(mut srv) = self.server.take() {
                        srv.shutdown();
                    }
                }
            }
        } else if let Err(err) = server_attempt {
            tracing::warn!("speech-server unavailable ({err}); falling back to CLI");
        }

        let cli_bin = resolve_cli_binary(self.explicit_bin.as_deref()).ok_or_else(|| {
            EngineError::InferenceFailed(
                "speech / speech-server binary not found; set DORAVOICE_SPEECH_SWIFT_BIN or DORAVOICE_SPEECH_SERVER_BIN".to_string(),
            )
        })?;
        self.transcribe_via_cli(&cli_bin, &cfg, input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_swift_validates_explicit_local_model_dir_and_rejects_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let real_dir = tmp.path().join("qwen3-asr-0.6b-4bit");
        fs::create_dir_all(&real_dir).unwrap();

        let mut engine = SpeechSwiftEngine::new();
        assert!(matches!(
            engine.warmup(None, false),
            Err(EngineError::MissingModelDir)
        ));
        assert!(matches!(
            engine.warmup(Some(Path::new("0.6B")), false),
            Err(EngineError::InvalidModelDir(_))
        ));

        #[cfg(unix)]
        {
            let link = tmp.path().join("model-link");
            std::os::unix::fs::symlink(&real_dir, &link).unwrap();
            assert!(matches!(
                engine.warmup(Some(&link), false),
                Err(EngineError::SymlinkModelDirRejected(_))
            ));
        }

        engine.warmup(Some(&real_dir), false).unwrap();
        assert_eq!(engine.config().unwrap().model_dir, real_dir);
        assert!(!engine.config().unwrap().allow_implicit_downloads);
    }

    #[test]
    fn speech_swift_extracts_model_id_and_parses_cli_stdout() {
        let path = Path::new("/Users/test/Library/Caches/qwen3-speech/models/mlx-community/Qwen3-ASR-0.6B-4bit");
        let (root, id) = extract_model_id_and_cache_root(path);
        assert_eq!(root, Some(PathBuf::from("/Users/test/Library/Caches")));
        assert_eq!(id, "mlx-community/Qwen3-ASR-0.6B-4bit");

        let cli_stdout = "\
Loading audio: /tmp/a.wav
  Loaded 180000 samples (7.50s)
Loading model (0.6B): mlx-community/Qwen3-ASR-0.6B-4bit
  [100%] Ready
Transcribing...
Result: 怎么才能知道用了本地的千问呢？
  Time: 1.02s, RTF: 0.136
";
        assert_eq!(
            parse_speech_cli_stdout(cli_stdout),
            "怎么才能知道用了本地的千问呢？"
        );
    }
}
