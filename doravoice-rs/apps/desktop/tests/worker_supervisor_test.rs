use doravoice_desktop::engine_supervisor::{EngineSupervisor, SupervisorConfig};
use dv_core::protocol::{
    encode_frame_bytes, read_frame, WorkerEngineKind, WorkerRequest, WorkerResponse,
};
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

fn doravoice_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_doravoice"))
}

#[test]
fn worker_binary_framed_stdio_roundtrip_without_gui() {
    let mut wire = Vec::new();
    wire.extend_from_slice(
        &encode_frame_bytes(
            &WorkerRequest::Ping {
                id: "p1".to_string(),
            },
            &[],
        )
        .unwrap(),
    );
    wire.extend_from_slice(
        &encode_frame_bytes(
            &WorkerRequest::Warmup {
                id: "w1".to_string(),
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
                id: "t1".to_string(),
                engine: WorkerEngineKind::Stub,
                model_dir: None,
                sample_rate: 16_000,
                language: Some("zh".to_string()),
                hotwords: vec!["DoraVoice".to_string()],
                cpu_only: false,
            },
            &[0.1f32; 3200],
        )
        .unwrap(),
    );
    wire.extend_from_slice(
        &encode_frame_bytes(
            &WorkerRequest::Shutdown {
                id: "s1".to_string(),
            },
            &[],
        )
        .unwrap(),
    );

    let mut child = Command::new(doravoice_bin())
        .arg("--worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn doravoice --worker");

    child
        .stdin
        .take()
        .unwrap()
        .write_all(&wire)
        .expect("write framed stdin");

    let output = child.wait_with_output().expect("wait worker");
    assert!(
        output.status.success(),
        "worker stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mut cursor = Cursor::new(output.stdout);
    let (r1, _): (WorkerResponse, _) = read_frame(&mut cursor).unwrap().unwrap();
    assert!(r1.ok && r1.status == "ready");

    let (r2, _): (WorkerResponse, _) = read_frame(&mut cursor).unwrap().unwrap();
    assert!(r2.ok && r2.status == "ready");

    let (r3, _): (WorkerResponse, _) = read_frame(&mut cursor).unwrap().unwrap();
    assert!(r3.ok && r3.status == "ok");
    assert!(r3.text.unwrap().contains("DoraVoice"));

    let (r4, _): (WorkerResponse, _) = read_frame(&mut cursor).unwrap().unwrap();
    assert!(r4.ok && r4.status == "shutting_down");

    assert!(read_frame::<_, WorkerResponse>(&mut cursor).unwrap().is_none());
}

#[test]
fn engine_supervisor_roundtrip_and_idle_reap() {
    let sup = EngineSupervisor::new(SupervisorConfig {
        worker_exe: doravoice_bin(),
        extra_args: Vec::new(),
        idle_timeout: Duration::from_millis(40),
        max_active_workers: 1,
        auto_cpu_fallback: true,
    });

    let pong = sup.ping().unwrap();
    assert!(pong.ok && pong.status == "ready");

    let st = sup.status();
    assert!(st.running);
    assert_eq!(st.active_workers, 1);
    assert_eq!(st.max_active_workers, 1);

    let warm = sup
        .warmup(WorkerEngineKind::Stub, None, false)
        .unwrap();
    assert!(warm.ok);

    let tx = sup
        .transcribe(
            WorkerEngineKind::Stub,
            None,
            &[0.2f32; 1600],
            16_000,
            Some("zh".to_string()),
            vec!["Qwen".to_string()],
            false,
        )
        .unwrap();
    assert!(tx.ok);
    assert_eq!(tx.engine_used, "stub");
    assert!(tx.text.unwrap().contains("Qwen"));

    std::thread::sleep(Duration::from_millis(60));
    assert!(sup.reap_if_idle());
    assert!(!sup.status().running);
}

#[cfg(unix)]
#[test]
fn engine_supervisor_recovers_gpu_crash_by_retrying_with_cpu_only() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let wrapper = tmp.path().join("gpu-crash-wrapper.sh");
    let real_bin = doravoice_bin();

    // Simulates a GPU driver crash when `--cpu-only` is NOT supplied,
    // then delegates to the real `doravoice --worker --cpu-only` on retry.
    let script = format!(
        "#!/bin/sh\n\
        for arg in \"$@\"; do\n\
          if [ \"$arg\" = \"--cpu-only\" ]; then\n\
            exec \"{}\" \"$@\"\n\
          fi\n\
        done\n\
        exit 134\n",
        real_bin.display()
    );
    std::fs::write(&wrapper, script).unwrap();
    let mut perms = std::fs::metadata(&wrapper).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&wrapper, perms).unwrap();

    let sup = EngineSupervisor::new(SupervisorConfig {
        worker_exe: wrapper,
        extra_args: Vec::new(),
        idle_timeout: Duration::from_secs(60),
        max_active_workers: 1,
        auto_cpu_fallback: true,
    });

    let resp = sup
        .transcribe(
            WorkerEngineKind::Stub,
            None,
            &[0.3f32; 1600],
            16_000,
            Some("zh".to_string()),
            vec!["Antigravity".to_string()],
            false,
        )
        .expect("supervisor should recover via --cpu-only");

    assert!(resp.ok);
    assert_eq!(resp.engine_used, "stub-cpu");
    assert!(resp.text.unwrap().contains("Antigravity"));

    let st = sup.status();
    assert!(st.running);
    assert!(st.gpu_degraded);
    assert!(st.cpu_only);

    sup.shutdown().unwrap();
}
