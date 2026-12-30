// Contract aligned with k2-fsa/sherpa-onnx (Apache-2.0)

use dv_core::engine::{
    validate_local_model_dir, AsrWorkerEngine, EngineError, SherpaOnnxConfig, TranscribeInput,
    TranscribeOutput,
};
use dv_core::protocol::WorkerEngineKind;
use std::path::Path;

/// Cross-platform `qwen3_asr` offline/streaming worker contract stub (Day-1 / Phase 4 Windows).
///
/// Validates explicit local `model_dir` (no implicit network downloads, no symlink caches)
/// while keeping `cmake` / C-sys ONNX dependencies decoupled from Stage 1 builds.
pub struct SherpaOnnxEngine {
    config: Option<SherpaOnnxConfig>,
}

impl Default for SherpaOnnxEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl SherpaOnnxEngine {
    pub fn new() -> Self {
        Self { config: None }
    }

    pub fn config(&self) -> Option<&SherpaOnnxConfig> {
        self.config.as_ref()
    }
}

impl AsrWorkerEngine for SherpaOnnxEngine {
    fn kind(&self) -> WorkerEngineKind {
        WorkerEngineKind::SherpaOnnx
    }

    fn name(&self) -> &'static str {
        "sherpa-onnx"
    }

    fn supports_gpu(&self) -> bool {
        false
    }

    fn warmup(&mut self, model_dir: Option<&Path>, cpu_only: bool) -> Result<(), EngineError> {
        let dir = model_dir.ok_or(EngineError::MissingModelDir)?;
        let validated = validate_local_model_dir(dir)?;
        let cfg = SherpaOnnxConfig::new(validated, cpu_only)?;
        cfg.validate()?;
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
        let cfg = self.config.as_ref().ok_or(EngineError::MissingModelDir)?;
        cfg.validate()?;

        Err(EngineError::InferenceFailed(
            "sherpa-onnx native inference runtime is deferred to Phase 4 Windows integration"
                .to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sherpa_onnx_validates_explicit_local_model_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let model_dir = tmp.path().join("sherpa-onnx-qwen3-asr-int8");
        std::fs::create_dir_all(&model_dir).unwrap();

        let mut engine = SherpaOnnxEngine::new();
        assert!(matches!(
            engine.warmup(None, true),
            Err(EngineError::MissingModelDir)
        ));
        engine.warmup(Some(&model_dir), true).unwrap();
        assert_eq!(engine.config().unwrap().provider, "cpu");
        assert!(!engine.config().unwrap().allow_implicit_downloads);
    }
}
