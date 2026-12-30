// Adapted from cjpais/Handy (MIT) — receipt-sequenced lazy-promise NSPasteboard paste tx.

use crate::macos_hotkey::is_secure_input_enabled;
use crate::PasteResult;
use core_foundation::runloop::{kCFRunLoopDefaultMode, CFRunLoopRunInMode};
use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardItem, NSPasteboardType, NSPasteboardTypeOwner,
    NSPasteboardTypeString, NSPasteboardWriting,
};
use objc2_foundation::{NSArray, NSData, NSString, NSThread};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const TRANSIENT_PASTEBOARD_TYPE: &str = "org.nspasteboard.TransientType";
const KEYCODE_V: u16 = 0x09;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteboardItemSnapshot {
    pub entries: Vec<(String, Vec<u8>)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PasteboardSnapshot {
    pub items: Vec<PasteboardItemSnapshot>,
    pub change_count: isize,
}

#[derive(Debug, Clone)]
pub struct PromisedPasteState {
    pub promised_change_count: isize,
}

/// Testable transaction driver seam for receipt-sequenced lazy-promise clipboard paste.
pub trait PasteTransactionDriver {
    type Guard;

    fn is_secure_input_active(&self) -> bool;
    fn is_main_thread(&self) -> bool;
    fn snapshot_pasteboard(&self) -> Result<PasteboardSnapshot, String>;
    fn declare_lazy_promise(
        &self,
        text: &str,
        receipt_tx: Sender<Instant>,
    ) -> Result<(PromisedPasteState, Self::Guard), String>;
    fn send_cmd_v(&self) -> Result<(), String>;
    fn current_change_count(&self) -> isize;
    fn restore_pasteboard(&self, snapshot: &PasteboardSnapshot) -> Result<(), String>;
    fn pump_main_runloop(&self, slice: Duration);
}

/// Deadlock-free receipt-sequenced paste execution engine.
/// - Non-main callers block on `receipt_rx.recv_timeout(timeout)` while the main RunLoop runs freely.
/// - Main-thread callers NEVER block on a channel/condvar; instead they pump the main RunLoop in 10ms slices.
/// - Restores the original clipboard ONLY if `changeCount` has not advanced due to an intervening user copy.
pub fn execute_paste_transaction<D: PasteTransactionDriver>(
    driver: &D,
    text: &str,
    timeout: Duration,
) -> Result<PasteResult, String> {
    if driver.is_secure_input_active() {
        return Ok(PasteResult::SkippedSecureInput);
    }

    let start = Instant::now();
    let snapshot = driver.snapshot_pasteboard()?;
    let (receipt_tx, receipt_rx) = mpsc::channel::<Instant>();
    let (promised, _owner_guard) = driver.declare_lazy_promise(text, receipt_tx)?;

    if let Err(err) = driver.send_cmd_v() {
        if driver.current_change_count() == promised.promised_change_count {
            let _ = driver.restore_pasteboard(&snapshot);
        }
        return Err(err);
    }

    let receipt_time = wait_for_receipt(driver, &receipt_rx, timeout);

    // Only restore if the user did not copy something else while paste was in flight.
    if driver.current_change_count() == promised.promised_change_count {
        driver.restore_pasteboard(&snapshot)?;
    }

    Ok(match receipt_time {
        Some(ts) => PasteResult::ReceiptConfirmed {
            receipt_ms: ts.saturating_duration_since(start).as_secs_f64() * 1000.0,
        },
        None => PasteResult::TimedOutRestored,
    })
}

fn wait_for_receipt<D: PasteTransactionDriver>(
    driver: &D,
    receipt_rx: &Receiver<Instant>,
    timeout: Duration,
) -> Option<Instant> {
    if !driver.is_main_thread() {
        return receipt_rx.recv_timeout(timeout).ok();
    }

    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(ts) = receipt_rx.try_recv() {
            return Some(ts);
        }
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        let remaining = deadline.saturating_duration_since(now);
        let slice = remaining.min(Duration::from_millis(10));
        driver.pump_main_runloop(slice);
    }
}

struct OwnerIvars {
    text: String,
    receipt_tx: Mutex<Option<Sender<Instant>>>,
}

define_class!(
    // SAFETY:
    // - NSObject has no subclassing requirements.
    // - `PromisedPasteOwner` does not implement Drop.
    #[unsafe(super(NSObject))]
    #[ivars = OwnerIvars]
    struct PromisedPasteOwner;

    unsafe impl NSObjectProtocol for PromisedPasteOwner {}

    unsafe impl NSPasteboardTypeOwner for PromisedPasteOwner {
        #[allow(non_snake_case)]
        #[unsafe(method(pasteboard:provideDataForType:))]
        fn pasteboard_provideDataForType(&self, sender: &NSPasteboard, r#type: &NSPasteboardType) {
            let type_str = r#type.to_string();
            if type_str == TRANSIENT_PASTEBOARD_TYPE {
                let empty = NSData::new();
                sender.setData_forType(Some(&empty), r#type);
                return;
            }
            if type_str == unsafe { NSPasteboardTypeString }.to_string()
                || type_str == "NSStringPboardType"
            {
                let ns_text = NSString::from_str(&self.ivars().text);
                sender.setString_forType(&ns_text, r#type);
                if let Ok(mut guard) = self.ivars().receipt_tx.lock() {
                    if let Some(tx) = guard.take() {
                        let _ = tx.send(Instant::now());
                    }
                }
            }
        }
    }
);

impl PromisedPasteOwner {
    fn new(text: &str, receipt_tx: Sender<Instant>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(OwnerIvars {
            text: text.to_string(),
            receipt_tx: Mutex::new(Some(receipt_tx)),
        });
        unsafe { msg_send![super(this), init] }
    }
}

pub struct AppKitOwnerGuard {
    owner: Option<Retained<PromisedPasteOwner>>,
}

// SAFETY: Released on main queue in Drop when dropped off-main.
unsafe impl Send for AppKitOwnerGuard {}

impl Drop for AppKitOwnerGuard {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.take() {
            if NSThread::isMainThread_class() {
                drop(owner);
            } else {
                #[allow(dead_code)]
                struct SendOwner(Retained<PromisedPasteOwner>);
                unsafe impl Send for SendOwner {}
                let wrapped = SendOwner(owner);
                DispatchQueue::main().exec_async(move || {
                    drop(wrapped);
                });
            }
        }
    }
}

pub struct AppKitPasteDriver;

fn on_main_thread<R, F>(f: F) -> R
where
    R: Send,
    F: FnOnce() -> R + Send,
{
    if NSThread::isMainThread_class() {
        f()
    } else {
        let mut slot: Option<R> = None;
        let slot_ptr = &mut slot;
        DispatchQueue::main().exec_sync(|| {
            *slot_ptr = Some(f());
        });
        slot.expect("main queue exec_sync did not produce result")
    }
}

impl PasteTransactionDriver for AppKitPasteDriver {
    type Guard = AppKitOwnerGuard;

    fn is_secure_input_active(&self) -> bool {
        is_secure_input_enabled()
    }

    fn is_main_thread(&self) -> bool {
        NSThread::isMainThread_class()
    }

    fn snapshot_pasteboard(&self) -> Result<PasteboardSnapshot, String> {
        Ok(on_main_thread(|| {
            let pb = NSPasteboard::generalPasteboard();
            let change_count = pb.changeCount();
            let mut items_out = Vec::new();
            if let Some(items) = pb.pasteboardItems() {
                for item in items.iter() {
                    let types = item.types();
                    let mut entries = Vec::new();
                    for t in types.iter() {
                        if let Some(data) = item.dataForType(&t) {
                            entries.push((t.to_string(), data.to_vec()));
                        }
                    }
                    if !entries.is_empty() {
                        items_out.push(PasteboardItemSnapshot { entries });
                    }
                }
            }
            PasteboardSnapshot {
                items: items_out,
                change_count,
            }
        }))
    }

    fn declare_lazy_promise(
        &self,
        text: &str,
        receipt_tx: Sender<Instant>,
    ) -> Result<(PromisedPasteState, Self::Guard), String> {
        let text_owned = text.to_string();
        let (promised_change_count, guard) = on_main_thread(move || {
            let pb = NSPasteboard::generalPasteboard();
            let owner = PromisedPasteOwner::new(&text_owned, receipt_tx);
            let transient = NSString::from_str(TRANSIENT_PASTEBOARD_TYPE);
            let string_type = unsafe { NSPasteboardTypeString };
            let types = NSArray::from_slice(&[string_type, &*transient]);
            let owner_obj: &objc2::runtime::AnyObject = owner.as_ref();
            let count = unsafe { pb.declareTypes_owner(&types, Some(owner_obj)) };
            (
                count,
                AppKitOwnerGuard {
                    owner: Some(owner),
                },
            )
        });
        Ok((
            PromisedPasteState {
                promised_change_count,
            },
            guard,
        ))
    }

    fn send_cmd_v(&self) -> Result<(), String> {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|_| "cg_event_source_create_failed".to_string())?;
        let down = CGEvent::new_keyboard_event(source.clone(), KEYCODE_V, true)
            .map_err(|_| "cg_event_keydown_failed".to_string())?;
        down.set_flags(CGEventFlags::CGEventFlagCommand);
        let up = CGEvent::new_keyboard_event(source, KEYCODE_V, false)
            .map_err(|_| "cg_event_keyup_failed".to_string())?;
        up.set_flags(CGEventFlags::CGEventFlagCommand);
        down.post(CGEventTapLocation::HID);
        up.post(CGEventTapLocation::HID);
        Ok(())
    }

    fn current_change_count(&self) -> isize {
        on_main_thread(|| NSPasteboard::generalPasteboard().changeCount())
    }

    fn restore_pasteboard(&self, snapshot: &PasteboardSnapshot) -> Result<(), String> {
        let snap = snapshot.clone();
        on_main_thread(move || {
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            if snap.items.is_empty() {
                return Ok(());
            }
            let mut pb_items: Vec<Retained<NSPasteboardItem>> = Vec::with_capacity(snap.items.len());
            for item_snap in &snap.items {
                let item = NSPasteboardItem::new();
                for (type_name, bytes) in &item_snap.entries {
                    let ns_type = NSString::from_str(type_name);
                    let ns_data = NSData::with_bytes(bytes);
                    item.setData_forType(&ns_data, &ns_type);
                }
                pb_items.push(item);
            }
            let refs: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = pb_items
                .iter()
                .map(|i| ProtocolObject::from_ref(&**i))
                .collect();
            let array = NSArray::from_slice(&refs);
            if pb.writeObjects(&array) {
                Ok(())
            } else {
                Err("nspasteboard_restore_write_failed".to_string())
            }
        })
    }

    fn pump_main_runloop(&self, slice: Duration) {
        unsafe {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, slice.as_secs_f64(), 1);
        }
    }
}

pub fn paste_with_receipt(text: &str, timeout: Duration) -> Result<PasteResult, String> {
    if is_secure_input_enabled() {
        return Ok(PasteResult::SkippedSecureInput);
    }

    let driver = AppKitPasteDriver;
    let start = Instant::now();
    let text_owned = text.to_string();

    // Atomically snapshot previous clipboard contents AND write our transient pasteboard
    // item in a single main-thread block so no concurrent user Cmd+C can slip between them.
    let (snapshot, ok, written_change_count, secure_aborted) = on_main_thread(move || {
        let pb = NSPasteboard::generalPasteboard();
        let initial_change_count = pb.changeCount();
        let mut items_out = Vec::new();
        if let Some(items) = pb.pasteboardItems() {
            for item in items.iter() {
                let mut entries = Vec::new();
                let types = item.types();
                for uti in types.iter() {
                    let type_str = uti.to_string();
                    if let Some(data) = item.dataForType(&uti) {
                        let bytes = data.to_vec();
                        entries.push((type_str, bytes));
                    }
                }
                if !entries.is_empty() {
                    items_out.push(PasteboardItemSnapshot { entries });
                }
            }
        }
        let snap = PasteboardSnapshot {
            items: items_out,
            change_count: initial_change_count,
        };
        if is_secure_input_enabled() {
            return (snap, false, initial_change_count, true);
        }
        pb.clearContents();
        let ns_text = NSString::from_str(&text_owned);
        let wrote = unsafe {
            let string_type = NSPasteboardTypeString;
            pb.setString_forType(&ns_text, string_type)
        };
        if wrote {
            let transient = NSString::from_str(TRANSIENT_PASTEBOARD_TYPE);
            let empty = NSData::new();
            let _ = pb.setData_forType(Some(&empty), &transient);
        }
        (snap, wrote, pb.changeCount(), false)
    });

    if secure_aborted {
        return Ok(PasteResult::SkippedSecureInput);
    }
    if !ok {
        if let Err(err) = restore_pasteboard_if_unchanged(&snapshot, written_change_count) {
            eprintln!("DoraVoice pasteboard restore after write failure failed: {err}");
        }
        return Err("nspasteboard_write_failed".to_string());
    }

    // If Accessibility is not granted yet, leave transcribed text on the clipboard
    // so the user can immediately paste with Cmd+V without losing their words.
    if !crate::macos_hotkey::is_accessibility_trusted() {
        return Ok(PasteResult::CopiedFallback);
    }

    // Re-check Secure Input immediately before posting synthetic Cmd+V.
    if is_secure_input_enabled() {
        if let Err(err) = restore_pasteboard_if_unchanged(&snapshot, written_change_count) {
            eprintln!("DoraVoice pasteboard restore on secure input failed: {err}");
        }
        return Ok(PasteResult::SkippedSecureInput);
    }

    std::thread::sleep(Duration::from_millis(25));
    if is_secure_input_enabled() {
        if let Err(err) = restore_pasteboard_if_unchanged(&snapshot, written_change_count) {
            eprintln!("DoraVoice pasteboard restore on secure input failed: {err}");
        }
        return Ok(PasteResult::SkippedSecureInput);
    }
    if let Err(err) = driver.send_cmd_v() {
        if let Err(re) = restore_pasteboard_if_unchanged(&snapshot, written_change_count) {
            eprintln!("DoraVoice pasteboard restore after send_cmd_v error failed: {re}");
        }
        return Err(err);
    }

    // Allow Electron / Chromium / WeChat enough time to consume Cmd+V before restoring.
    let commit_wait = timeout.min(Duration::from_millis(320));
    std::thread::sleep(commit_wait);

    if let Err(err) = restore_pasteboard_if_unchanged(&snapshot, written_change_count) {
        eprintln!("DoraVoice pasteboard restore failed: {err}");
    }

    // Honest status: macOS setString_forType has no paste-promise receipt; callers with AX
    // verification upgrade confirmed mutations to verified in the ledger.
    Ok(PasteResult::PostedUnverified {
        elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Atomically checks `changeCount` and restores the previous pasteboard snapshot inside a
/// single main-thread block so a concurrent user Cmd+C can never be overwritten.
fn restore_pasteboard_if_unchanged(
    snapshot: &PasteboardSnapshot,
    expected_change_count: isize,
) -> Result<bool, String> {
    let snap = snapshot.clone();
    on_main_thread(move || {
        let pb = NSPasteboard::generalPasteboard();
        if pb.changeCount() != expected_change_count {
            return Ok(false);
        }
        pb.clearContents();
        if snap.items.is_empty() {
            return Ok(true);
        }
        let mut pb_items: Vec<Retained<NSPasteboardItem>> = Vec::with_capacity(snap.items.len());
        for item_snap in &snap.items {
            let item = NSPasteboardItem::new();
            for (type_name, bytes) in &item_snap.entries {
                let ns_type = NSString::from_str(type_name);
                let ns_data = NSData::with_bytes(bytes);
                item.setData_forType(&ns_data, &ns_type);
            }
            pb_items.push(item);
        }
        let refs: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = pb_items
            .iter()
            .map(|i| ProtocolObject::from_ref(&**i))
            .collect();
        let array = NSArray::from_slice(&refs);
        if pb.writeObjects(&array) {
            Ok(true)
        } else {
            Err("nspasteboard_restore_write_failed".to_string())
        }
    })
}

/// Writes transcribed text to the general clipboard only if Secure Input is inactive and
/// (when provided) the user has not concurrently copied newer data.
pub fn write_clipboard_text_keep_if_unchanged(
    text: &str,
    expected_change_count: Option<isize>,
) -> Result<bool, String> {
    if is_secure_input_enabled() {
        return Err("secure_input_active".to_string());
    }
    let text_owned = text.to_string();
    let res = on_main_thread(move || {
        if is_secure_input_enabled() {
            return Err("secure_input_active".to_string());
        }
        let pb = NSPasteboard::generalPasteboard();
        if let Some(exp) = expected_change_count {
            if pb.changeCount() != exp {
                return Ok(false);
            }
        }
        pb.clearContents();
        let ns_text = NSString::from_str(&text_owned);
        let ok = unsafe {
            let string_type = NSPasteboardTypeString;
            pb.setString_forType(&ns_text, string_type)
        };
        if ok {
            let transient = NSString::from_str(TRANSIENT_PASTEBOARD_TYPE);
            let empty = NSData::new();
            let _ = pb.setData_forType(Some(&empty), &transient);
            Ok(true)
        } else {
            Err("nspasteboard_fallback_write_failed".to_string())
        }
    });
    res
}

/// Writes transcribed text to the general clipboard and intentionally leaves it there
/// when AX before/after paste verification detects the target app did not receive the paste.
pub fn write_clipboard_text_keep(text: &str) -> Result<(), String> {
    write_clipboard_text_keep_if_unchanged(text, None).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::Arc;

    #[derive(Default)]
    struct MockState {
        secure_input: bool,
        is_main_thread: bool,
        change_count: isize,
        clipboard_items: Vec<PasteboardItemSnapshot>,
        promised_text: Option<String>,
        pending_receipt_tx: Option<Sender<Instant>>,
        cmd_v_sent: bool,
        auto_deliver_on_cmd_v: bool,
        deliver_on_pump: bool,
        simulate_user_copy_before_restore: bool,
        restore_calls: usize,
        pump_calls: usize,
    }

    struct MockDriver {
        state: Arc<Mutex<MockState>>,
        _local_marker: RefCell<()>,
    }

    impl MockDriver {
        fn new(state: MockState) -> Self {
            Self {
                state: Arc::new(Mutex::new(state)),
                _local_marker: RefCell::new(()),
            }
        }
    }

    impl PasteTransactionDriver for MockDriver {
        type Guard = ();

        fn is_secure_input_active(&self) -> bool {
            self.state.lock().unwrap().secure_input
        }

        fn is_main_thread(&self) -> bool {
            self.state.lock().unwrap().is_main_thread
        }

        fn snapshot_pasteboard(&self) -> Result<PasteboardSnapshot, String> {
            let st = self.state.lock().unwrap();
            Ok(PasteboardSnapshot {
                items: st.clipboard_items.clone(),
                change_count: st.change_count,
            })
        }

        fn declare_lazy_promise(
            &self,
            text: &str,
            receipt_tx: Sender<Instant>,
        ) -> Result<(PromisedPasteState, Self::Guard), String> {
            let mut st = self.state.lock().unwrap();
            st.change_count += 1;
            st.promised_text = Some(text.to_string());
            st.pending_receipt_tx = Some(receipt_tx);
            Ok((
                PromisedPasteState {
                    promised_change_count: st.change_count,
                },
                (),
            ))
        }

        fn send_cmd_v(&self) -> Result<(), String> {
            let mut st = self.state.lock().unwrap();
            st.cmd_v_sent = true;
            if st.auto_deliver_on_cmd_v {
                if let Some(tx) = st.pending_receipt_tx.take() {
                    let _ = tx.send(Instant::now());
                }
            }
            if st.simulate_user_copy_before_restore {
                st.change_count += 1;
                st.clipboard_items = vec![PasteboardItemSnapshot {
                    entries: vec![("public.utf8-plain-text".to_string(), b"USER_COPY".to_vec())],
                }];
            }
            Ok(())
        }

        fn current_change_count(&self) -> isize {
            self.state.lock().unwrap().change_count
        }

        fn restore_pasteboard(&self, snapshot: &PasteboardSnapshot) -> Result<(), String> {
            let mut st = self.state.lock().unwrap();
            st.restore_calls += 1;
            st.change_count += 1;
            st.clipboard_items = snapshot.items.clone();
            Ok(())
        }

        fn pump_main_runloop(&self, _slice: Duration) {
            let mut st = self.state.lock().unwrap();
            st.pump_calls += 1;
            if st.deliver_on_pump && st.pump_calls >= 2 {
                if let Some(tx) = st.pending_receipt_tx.take() {
                    let _ = tx.send(Instant::now());
                }
            }
        }
    }

    #[test]
    fn paste_tx_receipt_confirmed_restores_original_clipboard() {
        let orig = vec![PasteboardItemSnapshot {
            entries: vec![("public.utf8-plain-text".to_string(), b"ORIG".to_vec())],
        }];
        let driver = MockDriver::new(MockState {
            change_count: 10,
            clipboard_items: orig.clone(),
            auto_deliver_on_cmd_v: true,
            ..Default::default()
        });
        let res = execute_paste_transaction(&driver, "hello world", Duration::from_millis(200))
            .unwrap();
        assert!(matches!(res, PasteResult::ReceiptConfirmed { .. }));
        let st = driver.state.lock().unwrap();
        assert!(st.cmd_v_sent);
        assert_eq!(st.restore_calls, 1);
        assert_eq!(st.clipboard_items, orig);
    }

    #[test]
    fn paste_tx_timeout_restores_original_clipboard() {
        let orig = vec![PasteboardItemSnapshot {
            entries: vec![("public.utf8-plain-text".to_string(), b"ORIG".to_vec())],
        }];
        let driver = MockDriver::new(MockState {
            change_count: 5,
            clipboard_items: orig.clone(),
            auto_deliver_on_cmd_v: false,
            ..Default::default()
        });
        let res = execute_paste_transaction(&driver, "hello world", Duration::from_millis(25))
            .unwrap();
        assert!(matches!(res, PasteResult::TimedOutRestored));
        let st = driver.state.lock().unwrap();
        assert_eq!(st.restore_calls, 1);
        assert_eq!(st.clipboard_items, orig);
    }

    #[test]
    fn paste_tx_aborts_restore_if_user_copies_over_clipboard() {
        let orig = vec![PasteboardItemSnapshot {
            entries: vec![("public.utf8-plain-text".to_string(), b"ORIG".to_vec())],
        }];
        let driver = MockDriver::new(MockState {
            change_count: 7,
            clipboard_items: orig,
            auto_deliver_on_cmd_v: true,
            simulate_user_copy_before_restore: true,
            ..Default::default()
        });
        let res = execute_paste_transaction(&driver, "dictated", Duration::from_millis(200))
            .unwrap();
        assert!(matches!(res, PasteResult::ReceiptConfirmed { .. }));
        let st = driver.state.lock().unwrap();
        assert_eq!(st.restore_calls, 0);
        assert_eq!(st.clipboard_items[0].entries[0].1, b"USER_COPY");
    }

    #[test]
    fn paste_tx_skips_when_secure_input_active() {
        let orig = vec![PasteboardItemSnapshot {
            entries: vec![("public.utf8-plain-text".to_string(), b"ORIG".to_vec())],
        }];
        let driver = MockDriver::new(MockState {
            secure_input: true,
            change_count: 3,
            clipboard_items: orig.clone(),
            ..Default::default()
        });
        let res = execute_paste_transaction(&driver, "secret", Duration::from_millis(200)).unwrap();
        assert!(matches!(res, PasteResult::SkippedSecureInput));
        let st = driver.state.lock().unwrap();
        assert!(!st.cmd_v_sent);
        assert_eq!(st.change_count, 3);
        assert_eq!(st.clipboard_items, orig);
    }

    #[test]
    fn paste_tx_main_thread_pumps_runloop_without_deadlock() {
        let driver = MockDriver::new(MockState {
            is_main_thread: true,
            deliver_on_pump: true,
            change_count: 1,
            ..Default::default()
        });
        let res = execute_paste_transaction(&driver, "main-thread", Duration::from_millis(200))
            .unwrap();
        assert!(matches!(res, PasteResult::ReceiptConfirmed { .. }));
        let st = driver.state.lock().unwrap();
        assert!(st.pump_calls >= 2);
        assert_eq!(st.restore_calls, 1);
    }

    #[test]
    fn multi_type_clipboard_snapshot_preserves_image_rtf_and_skips_restore_on_user_copy() {
        let rich_orig = vec![
            PasteboardItemSnapshot {
                entries: vec![
                    ("public.png".to_string(), vec![0x89, 0x50, 0x4e, 0x47, 0x01]),
                    ("public.rtf".to_string(), b"{\\rtf1 Hello}".to_vec()),
                    ("public.utf8-plain-text".to_string(), b"Hello".to_vec()),
                    ("com.example.custom".to_string(), vec![42, 99, 7]),
                ],
            },
        ];

        let driver_restore = MockDriver::new(MockState {
            change_count: 20,
            clipboard_items: rich_orig.clone(),
            auto_deliver_on_cmd_v: true,
            ..Default::default()
        });
        let res =
            execute_paste_transaction(&driver_restore, "voice text", Duration::from_millis(200))
                .unwrap();
        assert!(matches!(res, PasteResult::ReceiptConfirmed { .. }));
        assert_eq!(driver_restore.state.lock().unwrap().clipboard_items, rich_orig);

        let driver_skip = MockDriver::new(MockState {
            change_count: 21,
            clipboard_items: rich_orig,
            auto_deliver_on_cmd_v: true,
            simulate_user_copy_before_restore: true,
            ..Default::default()
        });
        let _ =
            execute_paste_transaction(&driver_skip, "voice text", Duration::from_millis(200))
                .unwrap();
        let st = driver_skip.state.lock().unwrap();
        assert_eq!(st.restore_calls, 0);
        assert_eq!(st.clipboard_items[0].entries[0].1, b"USER_COPY");
    }
}
