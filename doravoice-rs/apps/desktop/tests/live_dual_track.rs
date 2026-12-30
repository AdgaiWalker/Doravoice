use doravoice_desktop::engine_supervisor::{EngineSupervisor, SupervisorConfig};
use doravoice_desktop::engines::DashScopeClient;
use dv_core::audio_archive::decode_wav_pcm16;
use dv_core::memory::MemoryStore;
use dv_core::protocol::WorkerEngineKind;
use dv_core::styles::{clean_with_style, StyleMode, StyleOptions};
use dv_os::AppAndVault;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn load_real_pcm_16k() -> Vec<f32> {
    let wav_path = std::env::var("DORAVOICE_LIVE_WAV_PATH")
        .expect("set DORAVOICE_LIVE_WAV_PATH to a 16kHz PCM16 wav file");
    let bytes = fs::read(&wav_path).expect("real spike wav exists");
    let (samples_i16, sr, ch) = decode_wav_pcm16(&bytes).expect("valid PCM16 wav");
    assert_eq!(sr, 16_000, "expected 16kHz wav");
    let ch_usize = usize::from(ch.max(1));
    samples_i16
        .chunks_exact(ch_usize)
        .map(|f| {
            let sum: f32 = f.iter().map(|&s| f32::from(s) / 32768.0).sum();
            sum / (ch_usize as f32)
        })
        .collect()
}

#[tokio::test]
#[ignore]
async fn live_bailian_qwen31_real_audio() {
    #[cfg(not(target_os = "macos"))]
    panic!("macOS keychain required for this live check");

    let platform = dv_os::MacOsPlatform;
    let api_key = platform
        .read_secret("dashscope_api_key")
        .expect("read keychain")
        .expect("dashscope_api_key must be present in macOS Keychain");
    assert!(!api_key.trim().is_empty(), "empty dashscope_api_key");

    let pcm = load_real_pcm_16k();
    let mem = MemoryStore::default_demo_memory();

    let model = std::env::var("DORAVOICE_LIVE_DASHSCOPE_MODEL")
        .unwrap_or_else(|_| "qwen-audio-3.1-asr-flash-message".to_string());

    let mut candidates = Vec::new();
    if let Ok(explicit) = std::env::var("DORAVOICE_LIVE_WS_URL") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            candidates.push(trimmed.to_string());
        }
    }
    candidates.push("wss://dashscope.aliyuncs.com/api-ws/v1/inference".to_string());

    let mut any_ok = false;
    for ws_url in &candidates {
        println!("[LIVE BAILIAN] trying endpoint={ws_url} model={model}");
        let client = DashScopeClient::new(Some(ws_url), Some(&model), api_key.clone()).unwrap();

        match client.test_connection().await {
            Ok(check) => {
                println!(
                    "[LIVE BAILIAN] test_connection OK latency_ms={} model={}",
                    check.latency_ms, check.model
                );
            }
            Err(err) => {
                println!(
                    "[LIVE BAILIAN] test_connection ERR={}",
                    err.sanitized_message(&api_key)
                );
                continue;
            }
        }

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let t0 = Instant::now();
        match client.transcribe_pcm(&pcm, Some(tx)).await {
            Ok(out) => {
                let mut partials = 0usize;
                while rx.try_recv().is_ok() {
                    partials += 1;
                }
                let cleaned = clean_with_style(
                    &out.text,
                    StyleMode::AgentCode,
                    &mem,
                    &StyleOptions {
                        simplified_chinese: true,
                        is_terminal: false,
                        ..StyleOptions::default()
                    },
                );
                println!(
                    "[LIVE BAILIAN] transcribe OK endpoint={ws_url} wall_ms={} reported_ms={} partials={} raw={:?} cleaned={:?}",
                    t0.elapsed().as_millis(),
                    out.latency_ms,
                    partials,
                    out.text,
                    cleaned.text
                );
                assert!(!out.text.trim().is_empty(), "empty transcript from Bailian");
                any_ok = true;
                break;
            }
            Err(err) => {
                println!(
                    "[LIVE BAILIAN] transcribe ERR={}",
                    err.sanitized_message(&api_key)
                );
            }
        }
    }

    assert!(any_ok, "no Bailian WebSocket endpoint succeeded");
}

#[test]
#[ignore]
fn live_local_speech_swift_real_audio() {
    let home = std::env::var("HOME").expect("HOME set");
    let model_dir = PathBuf::from(&home)
        .join("Library/Caches/qwen3-speech/models/mlx-community/Qwen3-ASR-0.6B-4bit");
    assert!(model_dir.is_dir(), "local model dir missing: {model_dir:?}");

    let pcm = load_real_pcm_16k();
    let mem = MemoryStore::default_demo_memory();

    let sup = EngineSupervisor::new(SupervisorConfig {
        worker_exe: PathBuf::from(env!("CARGO_BIN_EXE_doravoice")),
        extra_args: Vec::new(),
        idle_timeout: Duration::from_secs(60),
        max_active_workers: 1,
        auto_cpu_fallback: false,
    });

    let model_dir_str = Some(model_dir.to_string_lossy().into_owned());
    let tw = Instant::now();
    let w = sup
        .warmup(WorkerEngineKind::SpeechSwift, model_dir_str.clone(), false)
        .expect("warmup ok");
    assert!(w.ok, "warmup failed: {:?}", w.error);
    println!("[LIVE LOCAL] warmup OK wall_ms={}", tw.elapsed().as_millis());

    for run in [1, 2] {
        let t0 = Instant::now();
        let resp = sup
            .transcribe(
                WorkerEngineKind::SpeechSwift,
                model_dir_str.clone(),
                &pcm,
                16_000,
                Some("zh".to_string()),
                mem.top_hotwords(32),
                false,
            )
            .expect("transcribe rpc ok");
        assert!(resp.ok, "transcribe failed: {:?}", resp.error);
        let raw = resp.text.unwrap_or_default();
        let cleaned = clean_with_style(
            &raw,
            StyleMode::AgentCode,
            &mem,
            &StyleOptions {
                simplified_chinese: true,
                is_terminal: false,
                ..StyleOptions::default()
            },
        );
        println!(
            "[LIVE LOCAL] run={run} engine={} wall_ms={} reported_ms={} raw={:?} cleaned={:?}",
            resp.engine_used,
            t0.elapsed().as_millis(),
            resp.latency_ms,
            raw,
            cleaned.text
        );
        assert!(!raw.trim().is_empty(), "empty local transcript");
    }

    sup.shutdown().expect("shutdown ok");
}
