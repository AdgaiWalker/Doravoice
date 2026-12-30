// Adapted from cjpais/Handy (MIT) — isolated `--worker` child process loop.

use crate::engines::{SherpaOnnxEngine, SpeechSwiftEngine};
use dv_core::engine::{AsrWorkerEngine, TranscribeInput};
use dv_core::protocol::{
    read_frame, write_frame, WorkerEngineKind, WorkerRequest, WorkerResponse, WorkerSegment,
};
use std::io::{self, BufReader, BufWriter};
use std::path::Path;
use std::time::Instant;

struct StubEngine {
    cpu_only: bool,
    warmed: bool,
}

impl StubEngine {
    fn new() -> Self {
        Self {
            cpu_only: false,
            warmed: false,
        }
    }

    fn warmup(&mut self, cpu_only: bool) {
        self.cpu_only = cpu_only;
        self.warmed = true;
    }

    fn transcribe(
        &self,
        pcm_f32: &[f32],
        sample_rate: u32,
        language: Option<&str>,
        hotwords: &[String],
        cpu_only: bool,
    ) -> (String, Vec<WorkerSegment>, String) {
        let effective_cpu = self.cpu_only || cpu_only;
        let dur_ms = (pcm_f32.len() as u64 * 1000) / u64::from(sample_rate.max(1));
        let peak = pcm_f32
            .iter()
            .fold(0.0f32, |acc, &s| acc.max(s.abs()));

        let text = if pcm_f32.is_empty() {
            String::new()
        } else {
            let mut base = format!(
                "stub:{}:{}samples:{}ms:peak={:.2}",
                language.unwrap_or("auto"),
                pcm_f32.len(),
                dur_ms,
                peak
            );
            if !hotwords.is_empty() {
                base.push_str(&format!(":hw={}", hotwords.join(",")));
            }
            base
        };

        let segments = if text.is_empty() {
            Vec::new()
        } else {
            vec![WorkerSegment {
                start_ms: 0,
                end_ms: dur_ms,
                text: text.clone(),
            }]
        };
        let engine_used = if effective_cpu {
            "stub-cpu".to_string()
        } else {
            "stub".to_string()
        };
        (text, segments, engine_used)
    }
}

enum ActiveEngine {
    None,
    Stub(StubEngine),
    SpeechSwift(SpeechSwiftEngine),
    SherpaOnnx(SherpaOnnxEngine),
}

impl ActiveEngine {
    fn kind(&self) -> Option<WorkerEngineKind> {
        match self {
            Self::None => None,
            Self::Stub(_) => Some(WorkerEngineKind::Stub),
            Self::SpeechSwift(_) => Some(WorkerEngineKind::SpeechSwift),
            Self::SherpaOnnx(_) => Some(WorkerEngineKind::SherpaOnnx),
        }
    }
}

/// Entrypoint for `<current_exe> --worker [--cpu-only]`.
///
/// Protocol invariant:
/// - `stdin` carries framed binary `WorkerRequest` messages.
/// - `stdout` carries ONLY framed binary `WorkerResponse` messages.
/// - All logs/diagnostics go strictly to `stderr`.
pub fn run_worker_cli() -> i32 {
    let cpu_only_flag = std::env::args().any(|a| a == "--cpu-only");

    let _ = tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .try_init();

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());

    let res = run_worker_loop(&mut reader, &mut writer, cpu_only_flag);
    match res {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("doravoice --worker fatal protocol error: {err}");
            2
        }
    }
}

pub fn run_worker_loop<R: io::Read, W: io::Write>(
    reader: &mut R,
    writer: &mut W,
    cli_cpu_only: bool,
) -> Result<(), dv_core::protocol::ProtocolError> {
    let mut active = ActiveEngine::None;

    while let Some((req, pcm_f32)) = read_frame::<_, WorkerRequest>(reader)? {
        let t0 = Instant::now();
        let mut should_exit = false;

        let resp = match req {
            WorkerRequest::Ping { id } => WorkerResponse {
                id,
                ok: true,
                status: "ready".to_string(),
                text: None,
                segments: Vec::new(),
                latency_ms: t0.elapsed().as_millis() as u64,
                engine_used: if cli_cpu_only {
                    "worker-cpu".to_string()
                } else {
                    "worker".to_string()
                },
                error: None,
            },
            WorkerRequest::Warmup {
                id,
                engine,
                model_dir,
                cpu_only,
            } => {
                let effective_cpu = cli_cpu_only || cpu_only;
                if active.kind() != Some(engine) {
                    active = ActiveEngine::None;
                }
                let model_path = model_dir.as_deref().map(Path::new);
                match engine {
                    WorkerEngineKind::Stub => {
                        let mut stub = StubEngine::new();
                        stub.warmup(effective_cpu);
                        active = ActiveEngine::Stub(stub);
                        WorkerResponse {
                            id,
                            ok: true,
                            status: "ready".to_string(),
                            text: None,
                            segments: Vec::new(),
                            latency_ms: t0.elapsed().as_millis() as u64,
                            engine_used: if effective_cpu {
                                "stub-cpu".to_string()
                            } else {
                                "stub".to_string()
                            },
                            error: None,
                        }
                    }
                    WorkerEngineKind::SpeechSwift => {
                        let mut eng = match std::mem::replace(&mut active, ActiveEngine::None) {
                            ActiveEngine::SpeechSwift(e) => e,
                            _ => SpeechSwiftEngine::new(),
                        };
                        match eng.warmup(model_path, effective_cpu) {
                            Ok(()) => {
                                active = ActiveEngine::SpeechSwift(eng);
                                WorkerResponse {
                                    id,
                                    ok: true,
                                    status: "ready".to_string(),
                                    text: None,
                                    segments: Vec::new(),
                                    latency_ms: t0.elapsed().as_millis() as u64,
                                    engine_used: if effective_cpu {
                                        "speech-swift-cpu".to_string()
                                    } else {
                                        "speech-swift-mlx".to_string()
                                    },
                                    error: None,
                                }
                            }
                            Err(e) => WorkerResponse {
                                id,
                                ok: false,
                                status: "error".to_string(),
                                text: None,
                                segments: Vec::new(),
                                latency_ms: t0.elapsed().as_millis() as u64,
                                engine_used: "speech-swift".to_string(),
                                error: Some(e.to_string()),
                            },
                        }
                    }
                    WorkerEngineKind::SherpaOnnx => {
                        let mut eng = match std::mem::replace(&mut active, ActiveEngine::None) {
                            ActiveEngine::SherpaOnnx(e) => e,
                            _ => SherpaOnnxEngine::new(),
                        };
                        match eng.warmup(model_path, effective_cpu) {
                            Ok(()) => {
                                active = ActiveEngine::SherpaOnnx(eng);
                                WorkerResponse {
                                    id,
                                    ok: true,
                                    status: "ready".to_string(),
                                    text: None,
                                    segments: Vec::new(),
                                    latency_ms: t0.elapsed().as_millis() as u64,
                                    engine_used: "sherpa-onnx".to_string(),
                                    error: None,
                                }
                            }
                            Err(e) => WorkerResponse {
                                id,
                                ok: false,
                                status: "error".to_string(),
                                text: None,
                                segments: Vec::new(),
                                latency_ms: t0.elapsed().as_millis() as u64,
                                engine_used: "sherpa-onnx".to_string(),
                                error: Some(e.to_string()),
                            },
                        }
                    }
                }
            }
            WorkerRequest::Transcribe {
                id,
                engine,
                model_dir,
                sample_rate,
                language,
                hotwords,
                cpu_only,
            } => {
                let effective_cpu = cli_cpu_only || cpu_only;
                if active.kind() != Some(engine) {
                    active = ActiveEngine::None;
                }
                let model_path = model_dir.as_deref().map(Path::new);
                match engine {
                    WorkerEngineKind::Stub => {
                        let stub = match &mut active {
                            ActiveEngine::Stub(s) => s,
                            _ => {
                                let mut s = StubEngine::new();
                                s.warmup(effective_cpu);
                                active = ActiveEngine::Stub(s);
                                match &mut active {
                                    ActiveEngine::Stub(s) => s,
                                    _ => unreachable!(),
                                }
                            }
                        };
                        let (text, segments, engine_used) = stub.transcribe(
                            &pcm_f32,
                            sample_rate,
                            language.as_deref(),
                            &hotwords,
                            effective_cpu,
                        );
                        WorkerResponse {
                            id,
                            ok: true,
                            status: "ok".to_string(),
                            text: Some(text),
                            segments,
                            latency_ms: t0.elapsed().as_millis() as u64,
                            engine_used,
                            error: None,
                        }
                    }
                    WorkerEngineKind::SpeechSwift => {
                        let mut eng = match std::mem::replace(&mut active, ActiveEngine::None) {
                            ActiveEngine::SpeechSwift(e) => e,
                            _ => SpeechSwiftEngine::new(),
                        };
                        let input = TranscribeInput {
                            pcm_f32: &pcm_f32,
                            sample_rate,
                            language: language.as_deref(),
                            hotwords: &hotwords,
                            model_dir: model_path,
                            cpu_only: effective_cpu,
                        };
                        let r = eng.transcribe(&input);
                        active = ActiveEngine::SpeechSwift(eng);
                        match r {
                            Ok(out) => WorkerResponse {
                                id,
                                ok: true,
                                status: "ok".to_string(),
                                text: Some(out.text),
                                segments: out.segments,
                                latency_ms: t0.elapsed().as_millis() as u64,
                                engine_used: out.engine_used,
                                error: None,
                            },
                            Err(e) => WorkerResponse {
                                id,
                                ok: false,
                                status: "error".to_string(),
                                text: None,
                                segments: Vec::new(),
                                latency_ms: t0.elapsed().as_millis() as u64,
                                engine_used: "speech-swift".to_string(),
                                error: Some(e.to_string()),
                            },
                        }
                    }
                    WorkerEngineKind::SherpaOnnx => {
                        let mut eng = match std::mem::replace(&mut active, ActiveEngine::None) {
                            ActiveEngine::SherpaOnnx(e) => e,
                            _ => SherpaOnnxEngine::new(),
                        };
                        let input = TranscribeInput {
                            pcm_f32: &pcm_f32,
                            sample_rate,
                            language: language.as_deref(),
                            hotwords: &hotwords,
                            model_dir: model_path,
                            cpu_only: effective_cpu,
                        };
                        let r = eng.transcribe(&input);
                        active = ActiveEngine::SherpaOnnx(eng);
                        match r {
                            Ok(out) => WorkerResponse {
                                id,
                                ok: true,
                                status: "ok".to_string(),
                                text: Some(out.text),
                                segments: out.segments,
                                latency_ms: t0.elapsed().as_millis() as u64,
                                engine_used: out.engine_used,
                                error: None,
                            },
                            Err(e) => WorkerResponse {
                                id,
                                ok: false,
                                status: "error".to_string(),
                                text: None,
                                segments: Vec::new(),
                                latency_ms: t0.elapsed().as_millis() as u64,
                                engine_used: "sherpa-onnx".to_string(),
                                error: Some(e.to_string()),
                            },
                        }
                    }
                }
            }
            WorkerRequest::Shutdown { id } => {
                active = ActiveEngine::None;
                should_exit = true;
                WorkerResponse {
                    id,
                    ok: true,
                    status: "shutting_down".to_string(),
                    text: None,
                    segments: Vec::new(),
                    latency_ms: t0.elapsed().as_millis() as u64,
                    engine_used: "worker".to_string(),
                    error: None,
                }
            }
        };

        write_frame(writer, &resp, &[])?;
        if should_exit {
            break;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dv_core::protocol::encode_frame_bytes;
    use std::io::Cursor;

    #[test]
    fn worker_loop_handles_ping_warmup_transcribe_shutdown() {
        let mut wire = Vec::new();
        wire.extend_from_slice(
            &encode_frame_bytes(
                &WorkerRequest::Ping {
                    id: "1".to_string(),
                },
                &[],
            )
            .unwrap(),
        );
        wire.extend_from_slice(
            &encode_frame_bytes(
                &WorkerRequest::Warmup {
                    id: "2".to_string(),
                    engine: WorkerEngineKind::Stub,
                    model_dir: None,
                    cpu_only: false,
                },
                &[],
            )
            .unwrap(),
        );
        wire.extend_from_slice(
            &encode_frame_bytes(
                &WorkerRequest::Transcribe {
                    id: "3".to_string(),
                    engine: WorkerEngineKind::Stub,
                    model_dir: None,
                    sample_rate: 16_000,
                    language: Some("zh".to_string()),
                    hotwords: vec!["Qwen".to_string()],
                    cpu_only: false,
                },
                &[0.25f32; 1600],
            )
            .unwrap(),
        );
        wire.extend_from_slice(
            &encode_frame_bytes(
                &WorkerRequest::Shutdown {
                    id: "4".to_string(),
                },
                &[],
            )
            .unwrap(),
        );

        let mut out = Vec::new();
        run_worker_loop(&mut Cursor::new(wire), &mut out, false).unwrap();

        let mut cur = Cursor::new(out);
        let (r1, _): (WorkerResponse, _) = read_frame(&mut cur).unwrap().unwrap();
        assert!(r1.ok && r1.status == "ready");
        let (r2, _): (WorkerResponse, _) = read_frame(&mut cur).unwrap().unwrap();
        assert!(r2.ok && r2.status == "ready");
        let (r3, _): (WorkerResponse, _) = read_frame(&mut cur).unwrap().unwrap();
        assert!(r3.ok && r3.status == "ok");
        assert!(r3.text.unwrap().contains("Qwen"));
        let (r4, _): (WorkerResponse, _) = read_frame(&mut cur).unwrap().unwrap();
        assert!(r4.ok && r4.status == "shutting_down");
        assert!(read_frame::<_, WorkerResponse>(&mut cur).unwrap().is_none());
    }
}
