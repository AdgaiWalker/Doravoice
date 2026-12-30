// Contract aligned with soniqo/speech-swift (Apache-2.0) and k2-fsa/sherpa-onnx (Apache-2.0).

use crate::protocol::{WorkerEngineKind, WorkerSegment};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const DEFAULT_DASHSCOPE_WS_URL: &str = "wss://dashscope.aliyuncs.com/api-ws/v1/inference";
pub const DEFAULT_DASHSCOPE_MODEL: &str = "qwen3-asr-flash-realtime";
pub const DASHSCOPE_STREAM_CHUNK_BYTES: usize = 3200; // 100ms @ 16kHz PCM16 mono

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("explicit local model_dir is required; implicit network downloads are disabled")]
    MissingModelDir,
    #[error("model_dir '{0}' does not exist or is not a real directory")]
    InvalidModelDir(PathBuf),
    #[error("model_dir '{0}' is a symlink; speech-swift rejects symlinks with ENOTDIR")]
    SymlinkModelDirRejected(PathBuf),
    #[error("implicit network model download is forbidden for local engines")]
    ImplicitDownloadForbidden,
    #[error("invalid sample rate {0}, expected 16000 Hz")]
    UnsupportedSampleRate(u32),
    #[error("inference failed: {0}")]
    InferenceFailed(String),
}

/// Validates an explicit local model directory per ADR-001:
/// 1. Path must exist and be a real directory (not a file).
/// 2. Neither the directory itself nor its inspected entry may be a symlink (`ENOTDIR` guard).
/// 3. Bare model names (e.g. `"0.6B"`) that would trigger silent network fetches are rejected
///    unless they resolve to an existing local directory.
pub fn validate_local_model_dir(path: &Path) -> Result<PathBuf, EngineError> {
    if path.as_os_str().is_empty() {
        return Err(EngineError::MissingModelDir);
    }
    let meta = fs::symlink_metadata(path).map_err(|_| EngineError::InvalidModelDir(path.to_path_buf()))?;
    if meta.file_type().is_symlink() {
        return Err(EngineError::SymlinkModelDirRejected(path.to_path_buf()));
    }
    if !meta.is_dir() {
        return Err(EngineError::InvalidModelDir(path.to_path_buf()));
    }
    Ok(path.to_path_buf())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechSwiftConfig {
    pub model_dir: PathBuf,
    pub allow_implicit_downloads: bool,
    pub mlx_cache_limit_mb: usize,
    pub cpu_only: bool,
}

impl SpeechSwiftConfig {
    pub fn new(model_dir: impl AsRef<Path>, cpu_only: bool) -> Result<Self, EngineError> {
        let validated = validate_local_model_dir(model_dir.as_ref())?;
        Ok(Self {
            model_dir: validated,
            allow_implicit_downloads: false,
            mlx_cache_limit_mb: 512,
            cpu_only,
        })
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        if self.allow_implicit_downloads {
            return Err(EngineError::ImplicitDownloadForbidden);
        }
        validate_local_model_dir(&self.model_dir)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SherpaOnnxConfig {
    pub model_dir: PathBuf,
    pub allow_implicit_downloads: bool,
    pub num_threads: usize,
    pub provider: String,
    pub cpu_only: bool,
}

impl SherpaOnnxConfig {
    pub fn new(model_dir: impl AsRef<Path>, cpu_only: bool) -> Result<Self, EngineError> {
        let validated = validate_local_model_dir(model_dir.as_ref())?;
        Ok(Self {
            model_dir: validated,
            allow_implicit_downloads: false,
            num_threads: 4,
            provider: if cpu_only {
                "cpu".to_string()
            } else {
                "auto".to_string()
            },
            cpu_only,
        })
    }

    pub fn validate(&self) -> Result<(), EngineError> {
        if self.allow_implicit_downloads {
            return Err(EngineError::ImplicitDownloadForbidden);
        }
        validate_local_model_dir(&self.model_dir)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashScopeWsConfig {
    pub ws_url: String,
    pub model: String,
    pub sample_rate: u32,
    pub chunk_bytes: usize,
    pub bypass_proxy: bool,
}

impl Default for DashScopeWsConfig {
    fn default() -> Self {
        Self {
            ws_url: DEFAULT_DASHSCOPE_WS_URL.to_string(),
            model: DEFAULT_DASHSCOPE_MODEL.to_string(),
            sample_rate: 16_000,
            chunk_bytes: DASHSCOPE_STREAM_CHUNK_BYTES,
            bypass_proxy: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashScopePartialSentence {
    pub sentence_id: Option<u64>,
    pub text: Option<String>,
    pub begin_time: Option<u64>,
    pub end_time: Option<u64>,
    pub sentence_end: Option<bool>,
    pub heartbeat: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct TranscribeInput<'a> {
    pub pcm_f32: &'a [f32],
    pub sample_rate: u32,
    pub language: Option<&'a str>,
    pub hotwords: &'a [String],
    pub model_dir: Option<&'a Path>,
    pub cpu_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscribeOutput {
    pub text: String,
    pub segments: Vec<WorkerSegment>,
    pub engine_used: String,
}

pub trait AsrWorkerEngine: Send {
    fn kind(&self) -> WorkerEngineKind;
    fn name(&self) -> &'static str;
    fn supports_gpu(&self) -> bool;
    fn warmup(&mut self, model_dir: Option<&Path>, cpu_only: bool) -> Result<(), EngineError>;
    fn transcribe(&mut self, input: &TranscribeInput<'_>) -> Result<TranscribeOutput, EngineError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_model_dir_rejects_symlinks_missing_and_implicit_downloads() {
        let tmp = tempfile::tempdir().unwrap();
        let real_dir = tmp.path().join("qwen3-asr-0.6b-4bit");
        std::fs::create_dir_all(&real_dir).unwrap();

        let cfg = SpeechSwiftConfig::new(&real_dir, false).unwrap();
        assert!(!cfg.allow_implicit_downloads);
        cfg.validate().unwrap();

        let mut bad_cfg = cfg.clone();
        bad_cfg.allow_implicit_downloads = true;
        assert!(matches!(
            bad_cfg.validate(),
            Err(EngineError::ImplicitDownloadForbidden)
        ));

        // Bare model shorthand "0.6B" is rejected as non-existent local dir
        assert!(matches!(
            validate_local_model_dir(Path::new("0.6B")),
            Err(EngineError::InvalidModelDir(_))
        ));

        #[cfg(unix)]
        {
            let link_path = tmp.path().join("model-symlink");
            std::os::unix::fs::symlink(&real_dir, &link_path).unwrap();
            assert!(matches!(
                validate_local_model_dir(&link_path),
                Err(EngineError::SymlinkModelDirRejected(_))
            ));
        }
    }
}
