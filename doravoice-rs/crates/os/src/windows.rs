//! Day-1 compile-checked Windows stubs (Phase 4 replaces with Win32 / WASAPI / UIA / CredMan).
use crate::{
    ActiveAppContext, AppAndVault, AudioInput, AudioInputDevice, CaretBounds, InputAndPasteTx,
    PasteResult,
};
use std::time::Duration;

pub struct WinAudioInput;

impl AudioInput for WinAudioInput {
    fn list_input_devices(&self) -> Result<Vec<AudioInputDevice>, String> {
        Err("windows_wasapi_stub_phase4".to_string())
    }

    fn preferred_device(&self) -> Result<Option<AudioInputDevice>, String> {
        Err("windows_wasapi_stub_phase4".to_string())
    }
}

pub struct WinOsPlatform;

impl InputAndPasteTx for WinOsPlatform {
    fn is_secure_input_active(&self) -> bool {
        false
    }

    fn paste_with_receipt(&self, _text: &str, _timeout: Duration) -> Result<PasteResult, String> {
        Ok(PasteResult::NotImplemented)
    }
}

impl AppAndVault for WinOsPlatform {
    fn frontmost_app(&self) -> Option<ActiveAppContext> {
        None
    }

    fn caret_bounds(&self) -> Option<CaretBounds> {
        None
    }

    fn write_secret(&self, _key: &str, _value: &str) -> Result<(), String> {
        Err("windows_credman_stub_phase4".to_string())
    }

    fn read_secret(&self, _key: &str) -> Result<Option<String>, String> {
        Err("windows_credman_stub_phase4".to_string())
    }
}
