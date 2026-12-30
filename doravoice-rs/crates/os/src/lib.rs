use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceTransport {
    BuiltIn,
    Usb,
    Bluetooth,
    Virtual,
    Aggregate,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioInputDevice {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_uid: Option<String>,
    pub sample_rate: u32,
    pub channels: u16,
    pub transport: DeviceTransport,
    pub is_system_default: bool,
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrontmostAppIdentity {
    pub app_id: String,
    pub app_name: String,
    pub pid: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveAppContext {
    pub app_id: String,
    pub app_name: String,
    pub window_title: String,
    pub ax_readable: bool,
    pub ax_error: i32,
    pub probe_ms: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CaretBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ScreenRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Rejects phantom `(0,0)` points, non-finite coordinates, oversized full-window
/// Electron/Chromium rects, and off-screen bogus caret bounds (WeType RectReject parity).
pub fn is_plausible_caret_bounds(bounds: CaretBounds, desktop_bounds: Option<ScreenRect>) -> bool {
    if !bounds.x.is_finite()
        || !bounds.y.is_finite()
        || !bounds.width.is_finite()
        || !bounds.height.is_finite()
    {
        return false;
    }
    if bounds.x.abs() < 0.5 && bounds.y.abs() < 0.5 && bounds.width < 2.0 && bounds.height < 2.0 {
        return false;
    }
    if bounds.width < 0.0 || bounds.height < 6.0 || bounds.width > 1200.0 || bounds.height > 320.0 {
        return false;
    }
    if let Some(scr) = desktop_bounds {
        let margin = 64.0;
        let max_x = scr.x + scr.width + margin;
        let max_y = scr.y + scr.height + margin;
        if bounds.x < scr.x - margin || bounds.x > max_x || bounds.y < scr.y - margin || bounds.y > max_y {
            return false;
        }
    }
    true
}

pub const PASTE_LEDGER_CAPACITY: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteCommitEntry {
    pub seq: u64,
    pub text_preview: String,
    pub verified: bool,
    pub fallback_used: bool,
}

/// Serializes concurrent paste transactions and keeps a bounded recent commit ledger
/// (WeType VoiceCommitLedger parity).
pub struct PasteCommitLedger {
    serial_guard: Mutex<()>,
    state: Mutex<PasteLedgerInner>,
}

struct PasteLedgerInner {
    next_seq: u64,
    entries: VecDeque<PasteCommitEntry>,
}

impl Default for PasteCommitLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl PasteCommitLedger {
    pub fn new() -> Self {
        Self {
            serial_guard: Mutex::new(()),
            state: Mutex::new(PasteLedgerInner {
                next_seq: 1,
                entries: VecDeque::with_capacity(PASTE_LEDGER_CAPACITY),
            }),
        }
    }

    pub fn lock_serial(&self) -> MutexGuard<'_, ()> {
        self.serial_guard.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn record(&self, text: &str, verified: bool, fallback_used: bool) -> PasteCommitEntry {
        let preview: String = text.chars().take(24).collect();
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let seq = guard.next_seq;
        guard.next_seq = guard.next_seq.saturating_add(1);
        let entry = PasteCommitEntry {
            seq,
            text_preview: preview,
            verified,
            fallback_used,
        };
        if guard.entries.len() >= PASTE_LEDGER_CAPACITY {
            guard.entries.pop_front();
        }
        guard.entries.push_back(entry.clone());
        entry
    }

    pub fn recent(&self) -> Vec<PasteCommitEntry> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .iter()
            .cloned()
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedAudio {
    pub device_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_uid: Option<String>,
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
    pub ring_overflows: u64,
    #[serde(default)]
    pub stream_error: bool,
    #[serde(default)]
    pub truncated_by_limit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PasteResult {
    ReceiptConfirmed { receipt_ms: f64 },
    PostedUnverified { elapsed_ms: f64 },
    CopiedFallback,
    TimedOutRestored,
    SkippedSecureInput,
    NotImplemented,
}

/// 1. Lock-free audio input with transport filtering (virtual/Bluetooth HFP guard).
pub trait AudioInput: Send + Sync {
    fn list_input_devices(&self) -> Result<Vec<AudioInputDevice>, String>;
    fn preferred_device(&self) -> Result<Option<AudioInputDevice>, String>;
}

/// 2. Honest asymmetric input & receipt-sequenced paste transaction contract.
pub trait InputAndPasteTx: Send + Sync {
    fn is_secure_input_active(&self) -> bool;
    fn paste_with_receipt(&self, text: &str, timeout: Duration) -> Result<PasteResult, String>;
    fn keep_text_on_clipboard(&self, _text: &str) -> Result<(), String> {
        Ok(())
    }
    fn keep_text_on_clipboard_if_unchanged(
        &self,
        text: &str,
        _expected_change_count: Option<isize>,
    ) -> Result<bool, String> {
        self.keep_text_on_clipboard(text).map(|()| true)
    }
}

/// 3. Instant frontmost app inspection (<0.1ms) + bounded best-effort AX + OS secret vault.
pub trait AppAndVault: Send + Sync {
    fn frontmost_app(&self) -> Option<ActiveAppContext>;
    fn frontmost_app_fast(&self) -> Option<FrontmostAppIdentity> {
        None
    }
    fn focused_element_fingerprint(&self) -> Option<String> {
        None
    }
    fn caret_bounds(&self) -> Option<CaretBounds>;
    fn read_focused_text_value(&self) -> Option<String> {
        None
    }
    fn write_secret(&self, key: &str, value: &str) -> Result<(), String>;
    fn read_secret(&self, key: &str) -> Result<Option<String>, String>;
}

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub mod macos_ax;
#[cfg(target_os = "macos")]
pub mod macos_hotkey;
#[cfg(target_os = "macos")]
pub mod macos_panel;
#[cfg(target_os = "macos")]
pub mod macos_paste;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "macos")]
pub use macos::{CaptureHandle, MacAudioInput, MacOsPlatform};

#[cfg(target_os = "windows")]
pub use windows::{WinAudioInput, WinOsPlatform};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_plausibility_rejects_bogus_rects() {
        let scr = ScreenRect {
            x: 0.0,
            y: 25.0,
            width: 1440.0,
            height: 820.0,
        };
        assert!(is_plausible_caret_bounds(
            CaretBounds {
                x: 420.0,
                y: 360.0,
                width: 2.0,
                height: 18.0
            },
            Some(scr)
        ));
        assert!(!is_plausible_caret_bounds(
            CaretBounds {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0
            },
            Some(scr)
        ));
        assert!(!is_plausible_caret_bounds(
            CaretBounds {
                x: 0.0,
                y: 1080.0,
                width: 0.0,
                height: 0.0
            },
            Some(scr)
        ));
        assert!(!is_plausible_caret_bounds(
            CaretBounds {
                x: f64::NAN,
                y: 100.0,
                width: 2.0,
                height: 18.0
            },
            Some(scr)
        ));
        assert!(!is_plausible_caret_bounds(
            CaretBounds {
                x: 100.0,
                y: 100.0,
                width: 1400.0,
                height: 800.0
            },
            Some(scr)
        ));
        assert!(!is_plausible_caret_bounds(
            CaretBounds {
                x: 3000.0,
                y: 200.0,
                width: 2.0,
                height: 18.0
            },
            Some(scr)
        ));
    }

    #[test]
    fn paste_commit_ledger_serializes_and_bounds_history() {
        let ledger = PasteCommitLedger::new();
        {
            let _g = ledger.lock_serial();
            for i in 0..40 {
                let entry = ledger.record(&format!("msg_{i}"), i % 2 == 0, i % 3 == 0);
                assert_eq!(entry.seq, (i + 1) as u64);
            }
        }
        let recent = ledger.recent();
        assert_eq!(recent.len(), PASTE_LEDGER_CAPACITY);
        assert_eq!(recent.first().unwrap().seq, 9);
        assert_eq!(recent.last().unwrap().seq, 40);
    }
}
