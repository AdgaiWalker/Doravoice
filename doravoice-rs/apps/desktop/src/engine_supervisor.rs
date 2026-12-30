// Adapted from cjpais/Handy (MIT) — single active `--worker` supervisor + GPU->CPU fallback.

use dv_core::protocol::{
    read_frame, write_frame, ProtocolError, WorkerEngineKind, WorkerRequest, WorkerResponse,
};
use serde::{Deserialize, Serialize};
use std::io::{BufReader, BufWriter};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use thiserror::Error;

pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 43_200;

#[derive(Debug, Error)]
pub enum SupervisorError {
    #[error("failed to spawn worker process '{path}': {source}")]
    Spawn {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("worker stdio pipe missing")]
    MissingPipe,
    #[error("worker protocol failure: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("worker crashed or exited unexpectedly ({0})")]
    WorkerCrashed(String),
    #[error("worker rejected request: {0}")]
    WorkerError(String),
    #[error("worker busy")]
    Busy,
    #[error("worker timed out after {0:?}")]
    Timeout(Duration),
}

#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub worker_exe: PathBuf,
    pub extra_args: Vec<String>,
    pub idle_timeout: Duration,
    pub max_active_workers: usize,
    pub auto_cpu_fallback: bool,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            worker_exe: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("doravoice")),
            extra_args: Vec::new(),
            idle_timeout: Duration::from_secs(DEFAULT_IDLE_TIMEOUT_SECS),
            max_active_workers: 1,
            auto_cpu_fallback: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupervisorStatus {
    pub running: bool,
    pub cpu_only: bool,
    pub gpu_degraded: bool,
    pub loaded_engine: Option<WorkerEngineKind>,
    pub idle_secs: u64,
    pub active_workers: usize,
    pub max_active_workers: usize,
}

struct ActiveWorker {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
    cpu_only: bool,
    loaded_engine: Option<WorkerEngineKind>,
    loaded_model_dir: Option<String>,
    last_used: Instant,
}

impl ActiveWorker {
    fn terminate_quietly(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct SupervisorInner {
    worker: Option<ActiveWorker>,
    gpu_degraded: bool,
}

pub struct EngineSupervisor {
    config: SupervisorConfig,
    inner: Mutex<SupervisorInner>,
    req_seq: AtomicU64,
    cached_running: AtomicBool,
    cached_cpu_only: AtomicBool,
    cached_gpu_degraded: AtomicBool,
    final_pending_count: AtomicUsize,
}

struct FinalPendingGuard<'a>(&'a AtomicUsize);
impl Drop for FinalPendingGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl EngineSupervisor {
    pub fn new(config: SupervisorConfig) -> Self {
        Self {
            config: SupervisorConfig {
                max_active_workers: config.max_active_workers.max(1),
                ..config
            },
            inner: Mutex::new(SupervisorInner::default()),
            req_seq: AtomicU64::new(1),
            cached_running: AtomicBool::new(false),
            cached_cpu_only: AtomicBool::new(false),
            cached_gpu_degraded: AtomicBool::new(false),
            final_pending_count: AtomicUsize::new(0),
        }
    }

    fn sync_cached_status(&self, inner: &SupervisorInner) {
        let running = inner.worker.is_some();
        let cpu_only = inner
            .worker
            .as_ref()
            .map(|w| w.cpu_only)
            .unwrap_or(inner.gpu_degraded);
        self.cached_running.store(running, Ordering::Release);
        self.cached_cpu_only.store(cpu_only, Ordering::Release);
        self.cached_gpu_degraded
            .store(inner.gpu_degraded, Ordering::Release);
    }

    /// Lock-free status snapshot for 60ms waveform callbacks & overlay UI projection.
    pub fn status_fast(&self) -> (bool, bool, bool) {
        (
            self.cached_running.load(Ordering::Acquire),
            self.cached_cpu_only.load(Ordering::Acquire),
            self.cached_gpu_degraded.load(Ordering::Acquire),
        )
    }

    fn next_id(&self, prefix: &str) -> String {
        let seq = self.req_seq.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}_{seq}")
    }

    fn spawn_worker(&self, cpu_only: bool) -> Result<ActiveWorker, SupervisorError> {
        let mut cmd = Command::new(&self.config.worker_exe);
        cmd.args(&self.config.extra_args);
        cmd.arg("--worker");
        if cpu_only {
            cmd.arg("--cpu-only");
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        let mut child = cmd.spawn().map_err(|source| SupervisorError::Spawn {
            path: self.config.worker_exe.clone(),
            source,
        })?;

        let stdin = child.stdin.take().ok_or(SupervisorError::MissingPipe)?;
        let stdout = child.stdout.take().ok_or(SupervisorError::MissingPipe)?;

        Ok(ActiveWorker {
            child,
            stdin: BufWriter::new(stdin),
            stdout: Some(BufReader::new(stdout)),
            cpu_only,
            loaded_engine: None,
            loaded_model_dir: None,
            last_used: Instant::now(),
        })
    }

    fn send_and_recv(
        worker: &mut ActiveWorker,
        req: &WorkerRequest,
        pcm_f32: &[f32],
    ) -> Result<WorkerResponse, SupervisorError> {
        Self::send_and_recv_with_timeout(worker, req, pcm_f32, Duration::from_secs(30))
    }

    fn send_and_recv_with_timeout(
        worker: &mut ActiveWorker,
        req: &WorkerRequest,
        pcm_f32: &[f32],
        timeout: Duration,
    ) -> Result<WorkerResponse, SupervisorError> {
        let mut real_stdout = worker.stdout.take().ok_or(SupervisorError::MissingPipe)?;
        write_frame(&mut worker.stdin, req, pcm_f32)?;
        let (tx, rx) = std::sync::mpsc::channel();
        let reader_handle = std::thread::spawn(move || {
            let res = read_frame::<_, WorkerResponse>(&mut real_stdout);
            let _ = tx.send((real_stdout, res));
        });

        match rx.recv_timeout(timeout) {
            Ok((returned_stdout, read_res)) => {
                worker.stdout = Some(returned_stdout);
                let _ = reader_handle.join();
                match read_res? {
                    Some((resp, _)) => {
                        worker.last_used = Instant::now();
                        Ok(resp)
                    }
                    None => {
                        let status = worker
                            .child
                            .try_wait()
                            .ok()
                            .flatten()
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| "eof".to_string());
                        Err(SupervisorError::WorkerCrashed(status))
                    }
                }
            }
            Err(_) => {
                worker.terminate_quietly();
                let _ = reader_handle.join();
                Err(SupervisorError::Timeout(timeout))
            }
        }
    }

    fn kill_active(inner: &mut SupervisorInner) {
        if let Some(mut w) = inner.worker.take() {
            w.terminate_quietly();
        }
    }

    fn ensure_worker<'a>(
        &self,
        inner: &'a mut SupervisorInner,
        force_cpu_only: bool,
    ) -> Result<&'a mut ActiveWorker, SupervisorError> {
        let want_cpu = force_cpu_only || inner.gpu_degraded;
        let needs_respawn = match &mut inner.worker {
            Some(w) => {
                if let Ok(Some(_)) = w.child.try_wait() {
                    true
                } else {
                    want_cpu && !w.cpu_only
                }
            }
            None => true,
        };

        if needs_respawn {
            // Enforce max_active_workers == 1 strictly before spawning replacement
            Self::kill_active(inner);
            let w = self.spawn_worker(want_cpu)?;
            inner.worker = Some(w);
        }

        Ok(inner.worker.as_mut().expect("worker spawned"))
    }

    pub fn spawn(&self, cpu_only: bool) -> Result<(), SupervisorError> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let res = self.ensure_worker(&mut inner, cpu_only).map(|_| ());
        self.sync_cached_status(&inner);
        res
    }

    pub fn ping(&self) -> Result<WorkerResponse, SupervisorError> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let id = self.next_id("ping");
        let w = self.ensure_worker(&mut inner, false)?;
        let resp = Self::send_and_recv(w, &WorkerRequest::Ping { id }, &[]);
        if resp.is_err() {
            Self::kill_active(&mut inner);
        }
        self.sync_cached_status(&inner);
        resp
    }

    pub fn warmup(
        &self,
        engine: WorkerEngineKind,
        model_dir: Option<String>,
        cpu_only: bool,
    ) -> Result<WorkerResponse, SupervisorError> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let want_cpu = cpu_only || inner.gpu_degraded;
        let id = self.next_id("warmup");
        let req = WorkerRequest::Warmup {
            id,
            engine,
            model_dir: model_dir.clone(),
            cpu_only: want_cpu,
        };

        let w = self.ensure_worker(&mut inner, want_cpu)?;
        let out = match Self::send_and_recv(w, &req, &[]) {
            Ok(resp) => {
                if resp.ok {
                    w.loaded_engine = Some(engine);
                    w.loaded_model_dir = model_dir;
                }
                Ok(resp)
            }
            Err(err) if !want_cpu && self.config.auto_cpu_fallback && is_crash_or_frame_err(&err) => {
                tracing::warn!("GPU worker failed during warmup ({err}); retrying with --cpu-only");
                Self::kill_active(&mut inner);
                inner.gpu_degraded = true;
                let w_cpu = self.ensure_worker(&mut inner, true)?;
                let retry_req = WorkerRequest::Warmup {
                    id: self.next_id("warmup_cpu"),
                    engine,
                    model_dir: model_dir.clone(),
                    cpu_only: true,
                };
                let resp = Self::send_and_recv(w_cpu, &retry_req, &[])?;
                if resp.ok {
                    w_cpu.loaded_engine = Some(engine);
                    w_cpu.loaded_model_dir = model_dir;
                }
                Ok(resp)
            }
            Err(err) => {
                Self::kill_active(&mut inner);
                Err(err)
            }
        };
        self.sync_cached_status(&inner);
        out
    }

    /// Best-effort non-blocking preview transcription: returns `Busy` immediately whenever
    /// final settlement is waiting or the worker lock is currently occupied.
    #[allow(clippy::too_many_arguments)]
    pub fn transcribe_preview(
        &self,
        engine: WorkerEngineKind,
        model_dir: Option<String>,
        pcm_f32: &[f32],
        sample_rate: u32,
        language: Option<String>,
        hotwords: Vec<String>,
        cpu_only: bool,
    ) -> Result<WorkerResponse, SupervisorError> {
        if self.final_pending_count.load(Ordering::Acquire) > 0 {
            return Err(SupervisorError::Busy);
        }
        let mut inner = match self.inner.try_lock() {
            Ok(guard) => guard,
            Err(_) => return Err(SupervisorError::Busy),
        };
        if self.final_pending_count.load(Ordering::Acquire) > 0 {
            return Err(SupervisorError::Busy);
        }
        let want_cpu = cpu_only || inner.gpu_degraded;
        let id = self.next_id("prev");
        let req = WorkerRequest::Transcribe {
            id,
            engine,
            model_dir: model_dir.clone(),
            sample_rate,
            language,
            hotwords,
            cpu_only: want_cpu,
        };
        let w = self.ensure_worker(&mut inner, want_cpu)?;
        let res = Self::send_and_recv_with_timeout(w, &req, pcm_f32, Duration::from_secs(4));
        match res {
            Ok(resp) => {
                w.loaded_engine = Some(engine);
                w.loaded_model_dir = model_dir;
                self.sync_cached_status(&inner);
                Ok(resp)
            }
            Err(err) => {
                Self::kill_active(&mut inner);
                self.sync_cached_status(&inner);
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn transcribe(
        &self,
        engine: WorkerEngineKind,
        model_dir: Option<String>,
        pcm_f32: &[f32],
        sample_rate: u32,
        language: Option<String>,
        hotwords: Vec<String>,
        cpu_only: bool,
    ) -> Result<WorkerResponse, SupervisorError> {
        self.final_pending_count.fetch_add(1, Ordering::AcqRel);
        let _pending_guard = FinalPendingGuard(&self.final_pending_count);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let want_cpu = cpu_only || inner.gpu_degraded;
        let id = self.next_id("tx");
        let req = WorkerRequest::Transcribe {
            id,
            engine,
            model_dir: model_dir.clone(),
            sample_rate,
            language: language.clone(),
            hotwords: hotwords.clone(),
            cpu_only: want_cpu,
        };

        let w = self.ensure_worker(&mut inner, want_cpu)?;
        let first_attempt = Self::send_and_recv(w, &req, pcm_f32);
        let out = match first_attempt {
            Ok(resp) => {
                w.loaded_engine = Some(engine);
                w.loaded_model_dir = model_dir;
                Ok(resp)
            }
            Err(err) if !want_cpu && self.config.auto_cpu_fallback && is_crash_or_frame_err(&err) => {
                tracing::warn!(
                    "GPU worker crashed or returned malformed frame ({err}); falling back to --cpu-only"
                );
                Self::kill_active(&mut inner);
                inner.gpu_degraded = true;
                let w_cpu = self.ensure_worker(&mut inner, true)?;
                let retry_req = WorkerRequest::Transcribe {
                    id: self.next_id("tx_cpu"),
                    engine,
                    model_dir: model_dir.clone(),
                    sample_rate,
                    language,
                    hotwords,
                    cpu_only: true,
                };
                match Self::send_and_recv(w_cpu, &retry_req, pcm_f32) {
                    Ok(resp) => {
                        w_cpu.loaded_engine = Some(engine);
                        w_cpu.loaded_model_dir = model_dir;
                        Ok(resp)
                    }
                    Err(e2) => {
                        Self::kill_active(&mut inner);
                        Err(e2)
                    }
                }
            }
            Err(err) => {
                Self::kill_active(&mut inner);
                Err(err)
            }
        };
        self.sync_cached_status(&inner);
        out
    }

    pub fn shutdown(&self) -> Result<(), SupervisorError> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(mut w) = inner.worker.take() else {
            return Ok(());
        };
        let req = WorkerRequest::Shutdown {
            id: self.next_id("shutdown"),
        };
        let send_res = Self::send_and_recv(&mut w, &req, &[]);
        if send_res.is_ok() {
            let deadline = Instant::now() + Duration::from_millis(750);
            while Instant::now() < deadline {
                if let Ok(Some(_)) = w.child.try_wait() {
                    self.sync_cached_status(&inner);
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        w.terminate_quietly();
        self.sync_cached_status(&inner);
        Ok(())
    }

    pub fn reap_if_idle(&self) -> bool {
        let should_shutdown = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner
                .worker
                .as_ref()
                .map(|w| w.last_used.elapsed() >= self.config.idle_timeout)
                .unwrap_or(false)
        };
        if should_shutdown {
            let _ = self.shutdown();
            return true;
        }
        false
    }

    pub fn status(&self) -> SupervisorStatus {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(w) = &mut inner.worker {
            if let Ok(Some(_)) = w.child.try_wait() {
                inner.worker = None;
            }
        }
        self.sync_cached_status(&inner);
        match &inner.worker {
            Some(w) => SupervisorStatus {
                running: true,
                cpu_only: w.cpu_only,
                gpu_degraded: inner.gpu_degraded,
                loaded_engine: w.loaded_engine,
                idle_secs: w.last_used.elapsed().as_secs(),
                active_workers: 1,
                max_active_workers: self.config.max_active_workers,
            },
            None => SupervisorStatus {
                running: false,
                cpu_only: inner.gpu_degraded,
                gpu_degraded: inner.gpu_degraded,
                loaded_engine: None,
                idle_secs: 0,
                active_workers: 0,
                max_active_workers: self.config.max_active_workers,
            },
        }
    }
}

impl Drop for EngineSupervisor {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.inner.lock() {
            Self::kill_active(&mut inner);
        }
    }
}

fn is_crash_or_frame_err(err: &SupervisorError) -> bool {
    matches!(
        err,
        SupervisorError::WorkerCrashed(_) | SupervisorError::Protocol(_)
    )
}
