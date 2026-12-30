// Adapted from cjpais/Handy (MIT) — IsSecureEventInputEnabled() 250ms monitor & shadow hotkey state,
// plus listen-only Right Option (kVK_RightOption = 0x3D) CGEventTap for push-to-talk / tap-to-toggle.

use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::runloop::{kCFRunLoopCommonModes, CFRunLoop, CFRunLoopStop};
use core_foundation::string::CFString;
use core_graphics::event::{
    CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventType, EventField,
};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventTapIsEnabled(tap: *mut c_void) -> bool;
}

pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

pub fn is_input_monitoring_granted() -> bool {
    unsafe { CGPreflightListenEventAccess() }
}

pub fn request_accessibility_prompt() -> bool {
    let key = CFString::new("AXTrustedCheckOptionPrompt");
    let val = CFBoolean::true_value();
    let dict = CFDictionary::from_CFType_pairs(&[(key.as_CFType(), val.as_CFType())]);
    unsafe { AXIsProcessTrustedWithOptions(dict.as_concrete_TypeRef() as *const c_void) }
}

pub fn request_input_monitoring_prompt() -> bool {
    unsafe { CGRequestListenEventAccess() }
}

pub fn open_accessibility_settings() {
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn();
}

pub fn open_input_monitoring_settings() {
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
        .spawn();
}

const NX_DEVICELALTKEYMASK: u64 = 0x0000_0020;
const NX_DEVICERALTKEYMASK: u64 = 0x0000_0040;

fn is_right_option_down(flags: CGEventFlags) -> bool {
    let raw = flags.bits();
    let has_device_bits = (raw & (NX_DEVICELALTKEYMASK | NX_DEVICERALTKEYMASK)) != 0;
    if has_device_bits {
        (raw & NX_DEVICERALTKEYMASK) != 0
    } else {
        flags.contains(CGEventFlags::CGEventFlagAlternate)
    }
}

fn has_companion_modifiers(flags: CGEventFlags) -> bool {
    flags.intersects(
        CGEventFlags::CGEventFlagCommand
            | CGEventFlags::CGEventFlagControl
            | CGEventFlags::CGEventFlagShift,
    )
}

pub const SECURE_INPUT_POLL_INTERVAL: Duration = Duration::from_millis(250);
pub const KEYCODE_RIGHT_OPTION: i64 = 0x3D;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightOptionEvent {
    Pressed,
    Released,
    CancelledByCombo,
}

/// Pure-Rust state machine preventing combo shortcuts (e.g. `Option+Shift+V` or typing
/// special symbols with Option) from falsely triggering or locking dictation.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RightOptionStateMachine {
    down: bool,
    combo_tainted: bool,
}

impl RightOptionStateMachine {
    pub fn on_right_option_flag(
        &mut self,
        is_down: bool,
        other_modifiers_held: bool,
    ) -> Option<RightOptionEvent> {
        if is_down {
            if self.down {
                return None;
            }
            if other_modifiers_held {
                self.down = true;
                self.combo_tainted = true;
                return None;
            }
            self.down = true;
            self.combo_tainted = false;
            Some(RightOptionEvent::Pressed)
        } else if self.down {
            let tainted = self.combo_tainted;
            self.down = false;
            self.combo_tainted = false;
            if tainted {
                Some(RightOptionEvent::CancelledByCombo)
            } else {
                Some(RightOptionEvent::Released)
            }
        } else {
            None
        }
    }

    pub fn on_other_key_or_modifier(&mut self) -> Option<RightOptionEvent> {
        if self.down && !self.combo_tainted {
            self.combo_tainted = true;
            return Some(RightOptionEvent::CancelledByCombo);
        }
        None
    }

    /// Resets held state after a CGEventTap disable/timeout gap so a lost release never sticks.
    pub fn reset_on_discontinuity(&mut self) -> Option<RightOptionEvent> {
        if self.down {
            self.down = false;
            self.combo_tainted = false;
            Some(RightOptionEvent::CancelledByCombo)
        } else {
            None
        }
    }
}

/// Listen-only `CGEventTap` for `kVK_RightOption` (`0x3D`) `FlagsChanged` + `KeyDown` events.
/// Note: `FlagsChanged` continues to fire even when `IsSecureEventInputEnabled()` is true.
/// Companion keys/modifiers cancel the gesture so `Option+Shift+V` never misfires.
pub struct RightOptionTap {
    run_loop: Arc<Mutex<Option<usize>>>,
    stop_flag: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    tap_port: Arc<Mutex<usize>>,
    handle: Option<JoinHandle<()>>,
}

impl RightOptionTap {
    pub fn is_healthy(&self) -> bool {
        if !self.alive.load(Ordering::Acquire) {
            return false;
        }
        if self
            .handle
            .as_ref()
            .map(|h| h.is_finished())
            .unwrap_or(true)
        {
            return false;
        }
        let port_guard = self.tap_port.lock().unwrap_or_else(|e| e.into_inner());
        if !self.alive.load(Ordering::Acquire) || *port_guard == 0 {
            return false;
        }
        unsafe { CGEventTapIsEnabled(*port_guard as *mut c_void) }
    }

    pub fn start<F>(on_event: F) -> Result<Self, String>
    where
        F: FnMut(RightOptionEvent) + Send + 'static,
    {
        let (ready_tx, ready_rx) = mpsc::channel::<Result<usize, String>>();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop_flag);
        let alive = Arc::new(AtomicBool::new(true));
        let alive_worker = Arc::clone(&alive);
        let tap_port_shared = Arc::new(Mutex::new(0usize));
        let tap_port_worker = Arc::clone(&tap_port_shared);
        let run_loop_slot: Arc<Mutex<Option<usize>>> = Arc::new(Mutex::new(None));
        let run_loop_worker = Arc::clone(&run_loop_slot);

        let handle = thread::Builder::new()
            .name("dv-right-option-tap".to_string())
            .spawn(move || {
                struct AliveGuard(Arc<AtomicBool>);
                impl Drop for AliveGuard {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                struct TapPortGuard {
                    tap_port: Arc<Mutex<usize>>,
                    alive: Arc<AtomicBool>,
                }
                impl Drop for TapPortGuard {
                    fn drop(&mut self) {
                        let mut guard = self.tap_port.lock().unwrap_or_else(|e| e.into_inner());
                        *guard = 0;
                        self.alive.store(false, Ordering::Release);
                    }
                }
                let alive_for_tap = Arc::clone(&alive_worker);
                let _alive_guard = AliveGuard(alive_worker);
                let fsm = Arc::new(Mutex::new(RightOptionStateMachine::default()));
                let cb_slot = Arc::new(Mutex::new(on_event));
                let tap_port_ptr = tap_port_worker;

                let make_callback = || {
                    let fsm = Arc::clone(&fsm);
                    let cb_slot = Arc::clone(&cb_slot);
                    let tap_port_ptr = Arc::clone(&tap_port_ptr);
                    move |_proxy, event_type, event: &core_graphics::event::CGEvent| {
                        match event_type {
                            CGEventType::TapDisabledByTimeout
                            | CGEventType::TapDisabledByUserInput => {
                                let port_guard =
                                    tap_port_ptr.lock().unwrap_or_else(|e| e.into_inner());
                                if *port_guard != 0 {
                                    unsafe { CGEventTapEnable(*port_guard as *mut c_void, true) };
                                }
                                drop(port_guard);
                                let reset_ev = {
                                    let mut st = fsm.lock().unwrap_or_else(|e| e.into_inner());
                                    st.reset_on_discontinuity()
                                };
                                if let Some(ev) = reset_ev {
                                    if let Ok(mut cb) = cb_slot.lock() {
                                        cb(ev);
                                    }
                                }
                                return None;
                            }
                            _ => {}
                        }
                        let ev_opt = match event_type {
                            CGEventType::KeyDown => {
                                let mut st = fsm.lock().unwrap_or_else(|e| e.into_inner());
                                st.on_other_key_or_modifier()
                            }
                            CGEventType::FlagsChanged => {
                                let keycode = event
                                    .get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
                                let flags = event.get_flags();
                                let mut st = fsm.lock().unwrap_or_else(|e| e.into_inner());
                                if keycode != KEYCODE_RIGHT_OPTION {
                                    st.on_other_key_or_modifier()
                                } else {
                                    let alt_down = is_right_option_down(flags);
                                    let other_mods = has_companion_modifiers(flags);
                                    st.on_right_option_flag(alt_down, other_mods)
                                }
                            }
                            _ => None,
                        };
                        if let Some(ev) = ev_opt {
                            if let Ok(mut cb) = cb_slot.lock() {
                                cb(ev);
                            }
                        }
                        None
                    }
                };

                let tap_res = CGEventTap::new(
                    CGEventTapLocation::Session,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::Default,
                    vec![CGEventType::FlagsChanged, CGEventType::KeyDown],
                    make_callback(),
                )
                .or_else(|()| {
                    CGEventTap::new(
                        CGEventTapLocation::HID,
                        CGEventTapPlacement::HeadInsertEventTap,
                        CGEventTapOptions::Default,
                        vec![CGEventType::FlagsChanged, CGEventType::KeyDown],
                        make_callback(),
                    )
                });

                let tap = match tap_res {
                    Ok(t) => t,
                    Err(()) => {
                        let _ = ready_tx.send(Err(
                            "CGEventTapCreate failed (grant Accessibility permission to enable Right Option hotkey)"
                                .to_string(),
                        ));
                        return;
                    }
                };

                // Declared after `tap` so LIFO drop clears `tap_port` to 0 and marks
                // `alive = false` under the mutex strictly BEFORE `tap` is dropped.
                let _tap_port_guard = TapPortGuard {
                    tap_port: Arc::clone(&tap_port_ptr),
                    alive: alive_for_tap,
                };
                {
                    let mut guard = tap_port_ptr.lock().unwrap_or_else(|e| e.into_inner());
                    *guard = tap.mach_port.as_concrete_TypeRef() as usize;
                }

                let loop_source = match tap.mach_port.create_runloop_source(0) {
                    Ok(src) => src,
                    Err(()) => {
                        let _ = ready_tx.send(Err("create_runloop_source failed".to_string()));
                        return;
                    }
                };

                let rl = CFRunLoop::get_current();
                let rl_ptr = {
                    use core_foundation::base::TCFType;
                    rl.as_concrete_TypeRef() as usize
                };
                *run_loop_worker.lock().unwrap_or_else(|e| e.into_inner()) = Some(rl_ptr);

                unsafe {
                    rl.add_source(&loop_source, kCFRunLoopCommonModes);
                }
                tap.enable();
                let _ = ready_tx.send(Ok(rl_ptr));

                if !stop_worker.load(Ordering::Acquire) {
                    CFRunLoop::run_current();
                }

                *run_loop_worker.lock().unwrap_or_else(|e| e.into_inner()) = None;
                drop(loop_source);
                drop(_tap_port_guard);
                drop(tap);
            })
            .map_err(|e| format!("failed spawning RightOptionTap thread: {e}"))?;

        match ready_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(_)) => Ok(Self {
                run_loop: run_loop_slot,
                stop_flag,
                alive,
                tap_port: tap_port_shared,
                handle: Some(handle),
            }),
            Ok(Err(err)) => {
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                stop_flag.store(true, Ordering::Release);
                Err("RightOptionTap startup timed out".to_string())
            }
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Ok(guard) = self.run_loop.lock() {
            if let Some(rl_ptr) = *guard {
                unsafe {
                    CFRunLoopStop(rl_ptr as core_foundation::runloop::CFRunLoopRef);
                }
            }
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for RightOptionTap {
    fn drop(&mut self) {
        self.stop();
    }
}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

pub fn is_secure_input_enabled() -> bool {
    unsafe { IsSecureEventInputEnabled() != 0 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecureInputTransition {
    EnteredSecureInput,
    ExitedSecureInput,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ShadowShortcutState {
    pub secure_input_active: bool,
    pub shadow_registered: bool,
}

impl ShadowShortcutState {
    pub fn update(&mut self, active: bool) -> Option<SecureInputTransition> {
        if active == self.secure_input_active {
            return None;
        }
        self.secure_input_active = active;
        if active {
            self.shadow_registered = true;
            Some(SecureInputTransition::EnteredSecureInput)
        } else {
            self.shadow_registered = false;
            Some(SecureInputTransition::ExitedSecureInput)
        }
    }
}

pub struct SecureInputMonitor {
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl SecureInputMonitor {
    pub fn start<F>(poll_interval: Duration, mut on_transition: F) -> Self
    where
        F: FnMut(SecureInputTransition) + Send + 'static,
    {
        Self::start_with_probe(poll_interval, is_secure_input_enabled, move |t| {
            on_transition(t)
        })
    }

    pub fn start_with_probe<P, F>(
        poll_interval: Duration,
        mut probe: P,
        mut on_transition: F,
    ) -> Self
    where
        P: FnMut() -> bool + Send + 'static,
        F: FnMut(SecureInputTransition) + Send + 'static,
    {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let interval = poll_interval.max(Duration::from_millis(10));

        let handle = thread::Builder::new()
            .name("dv-secure-input-monitor".to_string())
            .spawn(move || {
                let mut state = ShadowShortcutState::default();
                while !stop_clone.load(Ordering::Acquire) {
                    let active = probe();
                    if let Some(transition) = state.update(active) {
                        on_transition(transition);
                    }
                    thread::sleep(interval);
                }
            })
            .ok();

        Self { stop_flag, handle }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SecureInputMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn shadow_shortcut_state_emits_edge_transitions_only() {
        let mut st = ShadowShortcutState::default();
        assert_eq!(st.update(false), None);
        assert!(!st.shadow_registered);

        assert_eq!(
            st.update(true),
            Some(SecureInputTransition::EnteredSecureInput)
        );
        assert!(st.shadow_registered);
        assert_eq!(st.update(true), None);

        assert_eq!(
            st.update(false),
            Some(SecureInputTransition::ExitedSecureInput)
        );
        assert!(!st.shadow_registered);
        assert_eq!(st.update(false), None);
    }

    #[test]
    fn secure_input_monitor_detects_edges_and_stops_cleanly() {
        let seq = Arc::new(AtomicBool::new(false));
        let seq_probe = Arc::clone(&seq);
        let events = Arc::new(Mutex::new(Vec::new()));
        let events_cb = Arc::clone(&events);

        let mut monitor = SecureInputMonitor::start_with_probe(
            Duration::from_millis(15),
            move || seq_probe.load(Ordering::Acquire),
            move |t| {
                events_cb.lock().unwrap().push(t);
            },
        );

        thread::sleep(Duration::from_millis(25));
        seq.store(true, Ordering::Release);
        thread::sleep(Duration::from_millis(45));
        seq.store(false, Ordering::Release);
        thread::sleep(Duration::from_millis(45));
        monitor.stop();

        let recorded = events.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec![
                SecureInputTransition::EnteredSecureInput,
                SecureInputTransition::ExitedSecureInput,
            ]
        );
    }

    #[test]
    fn right_option_fsm_suppresses_combo_shortcuts() {
        let mut fsm = RightOptionStateMachine::default();

        // Normal clean tap
        assert_eq!(
            fsm.on_right_option_flag(true, false),
            Some(RightOptionEvent::Pressed)
        );
        assert_eq!(
            fsm.on_right_option_flag(false, false),
            Some(RightOptionEvent::Released)
        );

        // Right Option + Shift + V combo cancels immediately and on release
        assert_eq!(
            fsm.on_right_option_flag(true, false),
            Some(RightOptionEvent::Pressed)
        );
        assert_eq!(
            fsm.on_other_key_or_modifier(),
            Some(RightOptionEvent::CancelledByCombo)
        );
        assert_eq!(fsm.on_other_key_or_modifier(), None);
        assert_eq!(
            fsm.on_right_option_flag(false, false),
            Some(RightOptionEvent::CancelledByCombo)
        );

        // Pre-held modifier (e.g. Shift already down) never emits Pressed
        assert_eq!(fsm.on_right_option_flag(true, true), None);
        assert_eq!(
            fsm.on_right_option_flag(false, true),
            Some(RightOptionEvent::CancelledByCombo)
        );

        // Single companion modifier flag must trigger intersects()
        assert!(!has_companion_modifiers(CGEventFlags::CGEventFlagAlternate));
        assert!(has_companion_modifiers(
            CGEventFlags::CGEventFlagAlternate | CGEventFlags::CGEventFlagShift
        ));
        assert!(has_companion_modifiers(CGEventFlags::CGEventFlagCommand));
        assert!(has_companion_modifiers(CGEventFlags::CGEventFlagControl));
    }
}
