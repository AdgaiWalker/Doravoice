use crate::macos_ax::{
    focused_element_fingerprint, frontmost_app_identity_fast, probe_frontmost_app,
    query_caret_bounds, read_focused_text_value,
};
use crate::macos_hotkey::is_secure_input_enabled;
use crate::macos_paste::{
    paste_with_receipt, write_clipboard_text_keep, write_clipboard_text_keep_if_unchanged,
};
use crate::{
    ActiveAppContext, AppAndVault, AudioInput, AudioInputDevice, CapturedAudio, CaretBounds,
    DeviceTransport, FrontmostAppIdentity, InputAndPasteTx, PasteResult,
};
use coreaudio_sys::{
    kAudioDevicePropertyScopeInput, kAudioDevicePropertyTransportType,
    kAudioDeviceTransportTypeAggregate, kAudioDeviceTransportTypeBluetooth,
    kAudioDeviceTransportTypeBluetoothLE, kAudioDeviceTransportTypeBuiltIn,
    kAudioDeviceTransportTypeUSB, kAudioDeviceTransportTypeVirtual,
    kAudioHardwarePropertyDevices, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject, AudioDeviceID,
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectPropertyAddress,
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use security_framework::passwords::{get_generic_password, set_generic_password};
use std::ffi::c_void;
use std::mem;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const KEYCHAIN_SERVICE: &str = "com.doravoice.secret";
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

fn cf_device_string(dev_id: AudioDeviceID, selector: u32) -> String {
    use coreaudio_sys::{CFRelease, CFStringGetCString, CFStringRef};
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    let addr = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut cf_str: CFStringRef = ptr::null();
    let mut size = mem::size_of::<CFStringRef>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            dev_id,
            &addr,
            0,
            ptr::null(),
            &mut size,
            (&mut cf_str as *mut CFStringRef) as *mut c_void,
        )
    };
    if status != 0 || cf_str.is_null() {
        return String::new();
    }
    let mut buf = vec![0i8; 256];
    let ok = unsafe {
        CFStringGetCString(
            cf_str,
            buf.as_mut_ptr(),
            buf.len() as i64,
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    unsafe { CFRelease(cf_str as *const c_void) };
    if ok != 0 {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let bytes: Vec<u8> = buf[..len].iter().map(|&c| c as u8).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        String::new()
    }
}

fn cf_device_name(dev_id: AudioDeviceID) -> String {
    cf_device_string(dev_id, coreaudio_sys::kAudioObjectPropertyName)
}

fn cf_device_uid(dev_id: AudioDeviceID) -> String {
    cf_device_string(dev_id, coreaudio_sys::kAudioDevicePropertyDeviceUID)
}

fn query_transport_type(dev_id: AudioDeviceID) -> DeviceTransport {
    let addr = AudioObjectPropertyAddress {
        mSelector: kAudioDevicePropertyTransportType,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut transport: u32 = 0;
    let mut size = mem::size_of::<u32>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            dev_id,
            &addr,
            0,
            ptr::null(),
            &mut size,
            (&mut transport as *mut u32) as *mut c_void,
        )
    };
    if status != 0 {
        return DeviceTransport::Unknown;
    }
    match transport {
        t if t == kAudioDeviceTransportTypeBuiltIn => DeviceTransport::BuiltIn,
        t if t == kAudioDeviceTransportTypeUSB => DeviceTransport::Usb,
        t if t == kAudioDeviceTransportTypeBluetooth
            || t == kAudioDeviceTransportTypeBluetoothLE =>
        {
            DeviceTransport::Bluetooth
        }
        t if t == kAudioDeviceTransportTypeVirtual => DeviceTransport::Virtual,
        t if t == kAudioDeviceTransportTypeAggregate => DeviceTransport::Aggregate,
        _ => DeviceTransport::Unknown,
    }
}

fn has_input_channels(dev_id: AudioDeviceID) -> bool {
    let addr = AudioObjectPropertyAddress {
        mSelector: coreaudio_sys::kAudioDevicePropertyStreamConfiguration,
        mScope: kAudioDevicePropertyScopeInput,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut size: u32 = 0;
    let status =
        unsafe { AudioObjectGetPropertyDataSize(dev_id, &addr, 0, ptr::null(), &mut size) };
    status == 0 && size > 8
}

fn lookup_device_infos() -> Vec<(String, String, DeviceTransport)> {
    let addr = AudioObjectPropertyAddress {
        mSelector: kAudioHardwarePropertyDevices,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut size: u32 = 0;
    let st = unsafe {
        AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &addr, 0, ptr::null(), &mut size)
    };
    if st != 0 || size == 0 {
        return Vec::new();
    }
    let count = size as usize / mem::size_of::<AudioDeviceID>();
    let mut ids = vec![0 as AudioDeviceID; count];
    let st2 = unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject,
            &addr,
            0,
            ptr::null(),
            &mut size,
            ids.as_mut_ptr() as *mut c_void,
        )
    };
    if st2 != 0 {
        return Vec::new();
    }
    ids.into_iter()
        .filter(|&id| has_input_channels(id))
        .map(|id| {
            (
                cf_device_uid(id),
                cf_device_name(id),
                query_transport_type(id),
            )
        })
        .collect()
}

fn select_preferred_device_index(candidates: &[(DeviceTransport, bool)]) -> Option<usize> {
    let find = |pred: fn(DeviceTransport, bool) -> bool| {
        candidates.iter().position(|&(t, is_def)| pred(t, is_def))
    };
    find(|t, is_def| is_def && matches!(t, DeviceTransport::BuiltIn | DeviceTransport::Usb))
        .or_else(|| find(|t, _| t == DeviceTransport::BuiltIn))
        .or_else(|| find(|t, _| t == DeviceTransport::Usb))
        .or_else(|| {
            find(|t, is_def| {
                is_def && !matches!(t, DeviceTransport::Virtual | DeviceTransport::Bluetooth)
            })
        })
        .or_else(|| find(|t, _| !matches!(t, DeviceTransport::Virtual | DeviceTransport::Bluetooth)))
        .or_else(|| find(|t, is_def| is_def && t == DeviceTransport::Bluetooth))
        .or_else(|| find(|t, _| t == DeviceTransport::Bluetooth))
}

pub struct MacAudioInput;

pub struct LockFreeCaptureReport {
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub elapsed_ms: f64,
    pub frames_written: u64,
    pub frames_read: u64,
    pub ring_overflows: u64,
    pub peak_db: f64,
}

/// Tail drain after physical key release to preserve trailing syllables (WeType parity).
pub const RELEASE_TAIL_DRAIN_MS: u64 = 160;

pub struct CaptureHandle {
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<CapturedAudio, String>>>,
}

impl CaptureHandle {
    pub fn stop(self) -> Result<CapturedAudio, String> {
        self.stop_with_tail(0)
    }

    pub fn stop_with_tail(mut self, tail_ms: u64) -> Result<CapturedAudio, String> {
        if tail_ms > 0 {
            thread::sleep(Duration::from_millis(tail_ms));
        }
        self.stop_flag.store(true, Ordering::Release);
        match self.worker.take() {
            Some(handle) => handle
                .join()
                .map_err(|_| "capture_worker_panicked".to_string())?,
            None => Err("capture_already_stopped".to_string()),
        }
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn build_cpal_rtrb_stream(
    device: &cpal::Device,
    cfg: cpal::SupportedStreamConfig,
    mut prod: rtrb::Producer<f32>,
    frames_written: Arc<AtomicU64>,
    ring_overflows: Arc<AtomicU64>,
    err_flag: Arc<AtomicBool>,
) -> Result<cpal::Stream, String> {
    let ch_usize = (cfg.channels() as usize).max(1);
    match cfg.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            &cfg.into(),
            move |data: &[f32], _| {
                for frame in data.chunks(ch_usize) {
                    let s = frame[0];
                    if prod.push(s).is_ok() {
                        frames_written.fetch_add(1, Ordering::Relaxed);
                    } else {
                        ring_overflows.fetch_add(1, Ordering::Relaxed);
                    }
                }
            },
            move |_| {
                err_flag.store(true, Ordering::Relaxed);
            },
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            &cfg.into(),
            move |data: &[i16], _| {
                for frame in data.chunks(ch_usize) {
                    let s = (frame[0] as f32) / 32768.0;
                    if prod.push(s).is_ok() {
                        frames_written.fetch_add(1, Ordering::Relaxed);
                    } else {
                        ring_overflows.fetch_add(1, Ordering::Relaxed);
                    }
                }
            },
            move |_| {
                err_flag.store(true, Ordering::Relaxed);
            },
            None,
        ),
        other => return Err(format!("unsupported_sample_format: {other:?}")),
    }
    .map_err(|e| e.to_string())
}

impl MacAudioInput {
    /// Starts a lock-free SPSC (`rtrb`) capture on the preferred physical microphone.
    /// Zero mutex, zero heap allocation, and zero I/O inside the CoreAudio RT callback.
    pub fn start_lockfree_capture(&self) -> Result<CaptureHandle, String> {
        self.start_lockfree_capture_streaming(None)
    }

    /// Starts a lock-free SPSC (`rtrb`) capture and invokes `on_chunk` on the non-RT
    /// consumer thread roughly every 100 ms for live streaming ASR.
    pub fn start_lockfree_capture_streaming(
        &self,
        on_chunk: Option<Box<dyn FnMut(&[f32], u32) + Send>>,
    ) -> Result<CaptureHandle, String> {
        self.start_lockfree_capture_streaming_with_error(on_chunk, None)
    }

    /// Starts a lock-free capture with an optional terminal error/limit callback fired
    /// immediately on CoreAudio disconnect or reaching the 10-minute session cap.
    pub fn start_lockfree_capture_streaming_with_error(
        &self,
        mut on_chunk: Option<Box<dyn FnMut(&[f32], u32) + Send>>,
        on_stream_error: Option<Box<dyn FnOnce(String) + Send>>,
    ) -> Result<CaptureHandle, String> {
        let preferred = self
            .preferred_device()?
            .ok_or_else(|| "no_physical_input_device".to_string())?;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop_flag);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();

        let worker = thread::Builder::new()
            .name("dv-coreaudio-rtrb".to_string())
            .spawn(move || -> Result<CapturedAudio, String> {
                let host = cpal::default_host();
                let infos = lookup_device_infos();
                let info_for_name = |name: &str| {
                    infos
                        .iter()
                        .find(|(_, n, _)| n == name)
                        .map(|(uid, _, t)| (uid.clone(), *t))
                };
                let default_name = host.default_input_device().and_then(|d| d.name().ok());
                let is_allowed_fallback = |name: &str| {
                    let t = info_for_name(name)
                        .map(|(_, tr)| tr)
                        .unwrap_or(DeviceTransport::Unknown);
                    !matches!(t, DeviceTransport::Virtual)
                };
                let device = match host
                    .input_devices()
                    .map_err(|e| e.to_string())
                    .and_then(|devs| {
                        let devs: Vec<_> = devs.collect();
                        if let Some(idx) = devs
                            .iter()
                            .position(|d| d.name().ok().as_deref() == Some(preferred.name.as_str()))
                        {
                            return devs
                                .into_iter()
                                .nth(idx)
                                .ok_or_else(|| "cpal_device_not_found".to_string());
                        }
                        let candidates: Vec<(DeviceTransport, bool)> = devs
                            .iter()
                            .map(|d| {
                                let name = d.name().ok();
                                let t = name
                                    .as_deref()
                                    .and_then(|n| info_for_name(n))
                                    .map(|(_, tr)| tr)
                                    .unwrap_or(DeviceTransport::Unknown);
                                let is_def = name.is_some() && name == default_name;
                                (t, is_def)
                            })
                            .collect();
                        if let Some(idx) = select_preferred_device_index(&candidates) {
                            return devs
                                .into_iter()
                                .nth(idx)
                                .ok_or_else(|| "cpal_device_not_found".to_string());
                        }
                        host.default_input_device()
                            .filter(|d| {
                                d.name()
                                    .ok()
                                    .map(|n| is_allowed_fallback(&n))
                                    .unwrap_or(false)
                            })
                            .ok_or_else(|| "cpal_device_not_found".to_string())
                    }) {
                    Ok(d) => d,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.clone()));
                        return Err(e);
                    }
                };
                let actual_device_name = device
                    .name()
                    .unwrap_or_else(|_| preferred.name.clone());
                let actual_device_uid = info_for_name(&actual_device_name)
                    .map(|(u, _)| u)
                    .filter(|u| !u.is_empty())
                    .or_else(|| preferred.device_uid.clone());

                let cfg = match device.default_input_config() {
                    Ok(c) => c,
                    Err(e) => {
                        let msg = e.to_string();
                        let _ = ready_tx.send(Err(msg.clone()));
                        return Err(msg);
                    }
                };

                let sr = cfg.sample_rate().0;
                let ch = cfg.channels();
                let ring_cap = (sr as usize) * 4; // 4s lock-free ring
                let max_capture_samples = (sr as usize).saturating_mul(600); // 10 min cap
                let (prod, mut cons) = rtrb::RingBuffer::<f32>::new(ring_cap);

                let frames_written = Arc::new(AtomicU64::new(0));
                let ring_overflows = Arc::new(AtomicU64::new(0));
                let err_flag = Arc::new(AtomicBool::new(false));

                let stream = match build_cpal_rtrb_stream(
                    &device,
                    cfg,
                    prod,
                    Arc::clone(&frames_written),
                    Arc::clone(&ring_overflows),
                    Arc::clone(&err_flag),
                ) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.clone()));
                        return Err(e);
                    }
                };

                if let Err(e) = stream.play() {
                    let msg = e.to_string();
                    let _ = ready_tx.send(Err(msg.clone()));
                    return Err(msg);
                }

                let _ = ready_tx.send(Ok(()));

                let chunk_target = ((sr as usize) / 16).max(800);
                let mut chunk_buf = Vec::with_capacity(chunk_target);
                let mut samples = Vec::with_capacity((sr as usize) * 2);
                let mut truncated_by_limit = false;
                let mut error_cb = on_stream_error;
                while !stop_worker.load(Ordering::Acquire) {
                    while let Ok(s) = cons.pop() {
                        if samples.len() >= max_capture_samples {
                            truncated_by_limit = true;
                            break;
                        }
                        samples.push(s);
                        if on_chunk.is_some() {
                            chunk_buf.push(s);
                            if chunk_buf.len() >= chunk_target {
                                if let Some(cb) = on_chunk.as_mut() {
                                    cb(&chunk_buf, sr);
                                }
                                chunk_buf.clear();
                            }
                        }
                    }
                    if truncated_by_limit {
                        if let Some(cb) = error_cb.take() {
                            cb("capture_duration_limit".to_string());
                        }
                        break;
                    }
                    if err_flag.load(Ordering::Acquire) {
                        if let Some(cb) = error_cb.take() {
                            cb("coreaudio_stream_error".to_string());
                        }
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                drop(stream);
                while let Ok(s) = cons.pop() {
                    if samples.len() >= max_capture_samples {
                        truncated_by_limit = true;
                        break;
                    }
                    samples.push(s);
                    if on_chunk.is_some() {
                        chunk_buf.push(s);
                    }
                }
                if !chunk_buf.is_empty() {
                    if let Some(cb) = on_chunk.as_mut() {
                        cb(&chunk_buf, sr);
                    }
                }

                let had_stream_error = err_flag.load(Ordering::Acquire);
                if had_stream_error && samples.is_empty() {
                    return Err("coreaudio_stream_error".to_string());
                }

                Ok(CapturedAudio {
                    device_name: actual_device_name,
                    device_uid: actual_device_uid,
                    sample_rate: sr,
                    channels: ch,
                    samples,
                    ring_overflows: ring_overflows.load(Ordering::Relaxed),
                    stream_error: had_stream_error,
                    truncated_by_limit,
                })
            })
            .map_err(|e| e.to_string())?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(CaptureHandle {
                stop_flag,
                worker: Some(worker),
            }),
            Ok(Err(e)) => {
                let _ = worker.join();
                Err(e)
            }
            Err(_) => {
                let _ = worker.join();
                Err("capture_startup_aborted".to_string())
            }
        }
    }

    /// Run a lock-free SPSC (rtrb) capture on the preferred physical mic.
    /// Zero mutex, zero heap allocation, zero I/O inside the CoreAudio RT callback.
    pub fn run_lockfree_probe(&self, duration: Duration) -> Result<LockFreeCaptureReport, String> {
        let host = cpal::default_host();
        let preferred = self
            .preferred_device()?
            .ok_or_else(|| "no_physical_input_device".to_string())?;
        let device = host
            .input_devices()
            .map_err(|e| e.to_string())?
            .find(|d| d.name().ok().as_deref() == Some(preferred.name.as_str()))
            .or_else(|| host.default_input_device())
            .ok_or_else(|| "cpal_device_not_found".to_string())?;

        let cfg = device.default_input_config().map_err(|e| e.to_string())?;
        let sr = cfg.sample_rate().0;
        let ch = cfg.channels();
        let ring_cap = (sr as usize) * 2;
        let (prod, mut cons) = rtrb::RingBuffer::<f32>::new(ring_cap);

        let frames_written = Arc::new(AtomicU64::new(0));
        let ring_overflows = Arc::new(AtomicU64::new(0));
        let err_flag = Arc::new(AtomicBool::new(false));

        let stream = build_cpal_rtrb_stream(
            &device,
            cfg,
            prod,
            Arc::clone(&frames_written),
            Arc::clone(&ring_overflows),
            Arc::clone(&err_flag),
        )?;

        stream.play().map_err(|e| e.to_string())?;
        let start = Instant::now();
        let mut frames_read = 0u64;
        let mut peak = 0.0f64;
        while start.elapsed() < duration {
            while let Ok(sample) = cons.pop() {
                frames_read += 1;
                let a = (sample as f64).abs();
                if a > peak {
                    peak = a;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        drop(stream);
        while let Ok(sample) = cons.pop() {
            frames_read += 1;
            let a = (sample as f64).abs();
            if a > peak {
                peak = a;
            }
        }
        let peak_db = if peak <= 1e-6 {
            -120.0
        } else {
            20.0 * peak.log10()
        };

        if err_flag.load(Ordering::Relaxed) {
            return Err("coreaudio_stream_error".to_string());
        }

        Ok(LockFreeCaptureReport {
            device_name: preferred.name,
            sample_rate: sr,
            channels: ch,
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
            frames_written: frames_written.load(Ordering::Relaxed),
            frames_read,
            ring_overflows: ring_overflows.load(Ordering::Relaxed),
            peak_db,
        })
    }
}

impl AudioInput for MacAudioInput {
    fn list_input_devices(&self) -> Result<Vec<AudioInputDevice>, String> {
        let host = cpal::default_host();
        let default_name = host.default_input_device().and_then(|d| d.name().ok());
        let infos = lookup_device_infos();
        let mut out = Vec::new();
        for dev in host.input_devices().map_err(|e| e.to_string())? {
            let name = dev.name().unwrap_or_default();
            let cfg = match dev.default_input_config() {
                Ok(c) => c,
                Err(_) => continue,
            };
            let (device_uid, transport) = infos
                .iter()
                .find(|(_, n, _)| n == &name)
                .map(|(uid, _, t)| ((!uid.is_empty()).then(|| uid.clone()), *t))
                .unwrap_or((None, DeviceTransport::Unknown));
            let is_system_default = default_name.as_deref() == Some(name.as_str());
            let recommended = matches!(transport, DeviceTransport::BuiltIn | DeviceTransport::Usb);
            out.push(AudioInputDevice {
                name,
                device_uid,
                sample_rate: cfg.sample_rate().0,
                channels: cfg.channels(),
                transport,
                is_system_default,
                recommended,
            });
        }
        Ok(out)
    }

    fn preferred_device(&self) -> Result<Option<AudioInputDevice>, String> {
        // Fast path: only bypass full scan when the system default input is BuiltIn or Usb.
        let host = cpal::default_host();
        if let Some(def) = host.default_input_device() {
            if let (Ok(name), Ok(cfg)) = (def.name(), def.default_input_config()) {
                let infos = lookup_device_infos();
                let (device_uid, transport) = infos
                    .iter()
                    .find(|(_, n, _)| n == &name)
                    .map(|(uid, _, t)| ((!uid.is_empty()).then(|| uid.clone()), *t))
                    .unwrap_or((None, DeviceTransport::Unknown));
                if matches!(transport, DeviceTransport::BuiltIn | DeviceTransport::Usb) {
                    return Ok(Some(AudioInputDevice {
                        name,
                        device_uid,
                        sample_rate: cfg.sample_rate().0,
                        channels: cfg.channels(),
                        transport,
                        is_system_default: true,
                        recommended: true,
                    }));
                }
            }
        }

        let list = self.list_input_devices()?;
        let candidates: Vec<(DeviceTransport, bool)> = list
            .iter()
            .map(|d| (d.transport, d.is_system_default))
            .collect();
        Ok(select_preferred_device_index(&candidates).map(|idx| list[idx].clone()))
    }
}

pub struct MacOsPlatform;

impl InputAndPasteTx for MacOsPlatform {
    fn is_secure_input_active(&self) -> bool {
        is_secure_input_enabled()
    }

    fn paste_with_receipt(&self, text: &str, timeout: Duration) -> Result<PasteResult, String> {
        paste_with_receipt(text, timeout)
    }

    fn keep_text_on_clipboard(&self, text: &str) -> Result<(), String> {
        write_clipboard_text_keep(text)
    }

    fn keep_text_on_clipboard_if_unchanged(
        &self,
        text: &str,
        expected_change_count: Option<isize>,
    ) -> Result<bool, String> {
        write_clipboard_text_keep_if_unchanged(text, expected_change_count)
    }
}

impl AppAndVault for MacOsPlatform {
    fn frontmost_app(&self) -> Option<ActiveAppContext> {
        probe_frontmost_app()
    }

    fn frontmost_app_fast(&self) -> Option<FrontmostAppIdentity> {
        frontmost_app_identity_fast()
    }

    fn focused_element_fingerprint(&self) -> Option<String> {
        focused_element_fingerprint()
    }

    fn caret_bounds(&self) -> Option<CaretBounds> {
        query_caret_bounds()
    }

    fn read_focused_text_value(&self) -> Option<String> {
        read_focused_text_value()
    }

    fn write_secret(&self, key: &str, value: &str) -> Result<(), String> {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return Err("secret_key_empty".to_string());
        }
        set_generic_password(KEYCHAIN_SERVICE, trimmed, value.as_bytes())
            .map_err(|e| format!("keychain_write_error({}): {}", e.code(), e))
    }

    fn read_secret(&self, key: &str) -> Result<Option<String>, String> {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return Err("secret_key_empty".to_string());
        }
        match get_generic_password(KEYCHAIN_SERVICE, trimmed) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|e| format!("keychain_utf8_error: {e}")),
            Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(e) => Err(format!("keychain_read_error({}): {}", e.code(), e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_preferred_device_avoids_bluetooth_when_physical_exists() {
        use DeviceTransport::*;
        assert_eq!(select_preferred_device_index(&[(Virtual, true)]), None);
        assert_eq!(
            select_preferred_device_index(&[(Bluetooth, true), (BuiltIn, false)]),
            Some(1)
        );
        assert_eq!(
            select_preferred_device_index(&[(Bluetooth, true), (Usb, false)]),
            Some(1)
        );
        assert_eq!(
            select_preferred_device_index(&[(Bluetooth, true), (Aggregate, false)]),
            Some(1)
        );
        assert_eq!(
            select_preferred_device_index(&[(BuiltIn, false), (Usb, true)]),
            Some(1)
        );
        assert_eq!(
            select_preferred_device_index(&[(Virtual, true), (Bluetooth, false)]),
            Some(1)
        );
        assert_eq!(
            select_preferred_device_index(&[(Bluetooth, false), (Bluetooth, true)]),
            Some(1)
        );
    }

    #[test]
    fn macos_platform_trait_impls_and_audio_enumeration_work() {
        let audio = MacAudioInput;
        let devices = audio.list_input_devices().unwrap_or_default();
        if let Ok(Some(pref)) = audio.preferred_device() {
            assert_ne!(pref.transport, DeviceTransport::Virtual);
        }
        let _ = devices;

        let plat = MacOsPlatform;
        let _ = plat.is_secure_input_active();
        let _ = plat.frontmost_app();
        let _ = plat.caret_bounds();
    }
}
