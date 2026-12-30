// Native macOS overlay panel helpers (clean-room AppKit NSPanel reparenting).
// Reparents Tauri's `overlay` WKWebView container (`WryWebViewParent`, a plain NSView)
// into a genuine non-activating `DoraVoiceOverlayPanel : NSPanel` so the orb floats cleanly
// above native macOS Fullscreen Spaces, Dock, and Menubar without stealing focus or
// switching Spaces, while keeping transparent background and reliable drag-with-persistence.

use crate::ScreenRect;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{define_class, msg_send, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSColor, NSEvent, NSEventModifierFlags, NSEventSubtype,
    NSEventType, NSPanel, NSResponder, NSScreen, NSView, NSWindow,
};
use objc2_foundation::{
    MainThreadMarker, NSNotification, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
    NSThread,
};
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// `NSPopUpMenuWindowLevel` = 101 (strictly above Dock 20, Menubar 24, StatusBar 25,
/// and native Fullscreen menu bar).
pub const OVERLAY_NS_WINDOW_LEVEL: isize = 101;
/// `CanJoinAllSpaces | Stationary | IgnoresCycle | FullScreenAuxiliary`.
pub const OVERLAY_COLLECTION_BEHAVIOR: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
/// `NSWindowStyleMaskNonactivatingPanel`.
const STYLE_MASK_NONACTIVATING_PANEL: usize = 1 << 7;
/// `NSWindowAnimationBehaviorNone` = 2 (eliminates ~400ms shrink-out ghost on release).
const ANIMATION_BEHAVIOR_NONE: isize = 2;
/// `NSViewWidthSizable | NSViewHeightSizable`.
const VIEW_AUTORESIZE_WIDTH_HEIGHT: usize = 2 | 16;

static OVERLAY_PANEL_PTR: AtomicUsize = AtomicUsize::new(0);
static OVERLAY_DELEGATE_PTR: AtomicUsize = AtomicUsize::new(0);
static HOST_TAO_WINDOW_PTR: AtomicUsize = AtomicUsize::new(0);
static IN_PROGRAMMATIC_MOVE: AtomicBool = AtomicBool::new(false);
static MOVE_SAVER_RUNNING: AtomicBool = AtomicBool::new(false);
static MOVE_EPOCH: AtomicU64 = AtomicU64::new(1);

type MovedCallback = Arc<dyn Fn(i32, i32, u64) + Send + Sync>;

fn moved_callback_slot() -> &'static Mutex<Option<MovedCallback>> {
    static SLOT: OnceLock<Mutex<Option<MovedCallback>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn pending_move_slot() -> &'static Mutex<Option<(i32, i32, u64, u64)>> {
    static SLOT: OnceLock<Mutex<Option<(i32, i32, u64, u64)>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn latest_panel_pos_slot() -> &'static Mutex<Option<(i32, i32)>> {
    static SLOT: OnceLock<Mutex<Option<(i32, i32)>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

pub fn set_overlay_moved_callback(cb: MovedCallback) {
    *moved_callback_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(cb);
}

pub fn current_move_epoch() -> u64 {
    MOVE_EPOCH.load(Ordering::Acquire)
}

/// Returns the most recent live logical panel coordinates even before the 180 ms
/// debounced disk write finishes, preventing rapid re-ignition from snapping back.
pub fn latest_overlay_panel_pos() -> Option<(i32, i32)> {
    *latest_panel_pos_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Cancels any queued debounced move persistence (called on explicit position reset / teardown).
pub fn cancel_pending_panel_move_save() {
    MOVE_EPOCH.fetch_add(1, Ordering::AcqRel);
    *pending_move_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
    *latest_panel_pos_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
}

fn schedule_debounced_move_save(x: i32, y: i32, epoch: u64) {
    {
        let mut g = pending_move_slot().lock().unwrap_or_else(|e| e.into_inner());
        let next_gen = g.map(|(_, _, gen, _)| gen.wrapping_add(1)).unwrap_or(1);
        *g = Some((x, y, next_gen, epoch));
    }
    if MOVE_SAVER_RUNNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    std::thread::spawn(|| loop {
        let target = pending_move_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|(_, _, gen, ep)| (gen, ep));
        std::thread::sleep(Duration::from_millis(180));
        let coords = {
            let mut g = pending_move_slot().lock().unwrap_or_else(|e| e.into_inner());
            match *g {
                Some((lx, ly, gen, ep)) if Some((gen, ep)) == target => {
                    *g = None;
                    if MOVE_EPOCH.load(Ordering::Acquire) == ep {
                        Some((lx, ly, ep))
                    } else {
                        None
                    }
                }
                Some(_) => None, // Newer move arrived; loop and debounce again.
                None => {
                    MOVE_SAVER_RUNNING.store(false, Ordering::Release);
                    return;
                }
            }
        };
        if let Some((lx, ly, ep)) = coords {
            let cb_opt = if MOVE_EPOCH.load(Ordering::Acquire) == ep {
                moved_callback_slot()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
            } else {
                None
            };
            if let Some(cb) = cb_opt {
                cb(lx, ly, ep);
            }
            MOVE_SAVER_RUNNING.store(false, Ordering::Release);
            let has_more = pending_move_slot()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some();
            if has_more
                && MOVE_SAVER_RUNNING
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                continue;
            }
            return;
        }
    });
}

define_class!(
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DoraVoiceOverlayPanel"]
    pub struct DoraVoiceOverlayPanel;

    impl DoraVoiceOverlayPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            false
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            false
        }
    }
);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DoraVoicePanelDelegate"]
    pub struct DoraVoicePanelDelegate;

    unsafe impl NSObjectProtocol for DoraVoicePanelDelegate {}

    impl DoraVoicePanelDelegate {
        #[unsafe(method(windowDidMove:))]
        fn window_did_move(&self, _notification: &NSNotification) {
            if IN_PROGRAMMATIC_MOVE.load(Ordering::Acquire) {
                return;
            }
            let panel_addr = OVERLAY_PANEL_PTR.load(Ordering::Acquire);
            if panel_addr == 0 {
                return;
            }
            let coords = unsafe {
                let Some(mtm) = MainThreadMarker::new() else {
                    return;
                };
                let Some(panel_ref) = (panel_addr as *mut NSWindow).as_ref() else {
                    return;
                };
                if !panel_ref.isVisible() {
                    return;
                }
                let primary_h = NSScreen::screens(mtm)
                    .firstObject()
                    .map(|s| s.frame().size.height);
                let Some(primary_h) = primary_h else {
                    return;
                };
                let fr = panel_ref.frame();
                let lx = fr.origin.x.round() as i32;
                let ly = (primary_h - (fr.origin.y + fr.size.height)).round() as i32;
                (lx, ly)
            };
            *latest_panel_pos_slot()
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(coords);
            schedule_debounced_move_save(
                coords.0,
                coords.1,
                MOVE_EPOCH.load(Ordering::Acquire),
            );
        }
    }
);

fn on_main_sync<R, F>(f: F) -> R
where
    R: Send,
    F: FnOnce() -> R + Send,
{
    if NSThread::isMainThread_class() {
        f()
    } else {
        let mut slot: Option<R> = None;
        let ptr = &mut slot;
        DispatchQueue::main().exec_sync(|| {
            *ptr = Some(f());
        });
        slot.expect("main queue exec_sync did not produce result")
    }
}

unsafe fn apply_panel_attributes(panel_ref: &AnyObject) {
    let clear = NSColor::clearColor();
    // Critical: setFloatingPanel:true resets window level to 3, so set level AFTER it.
    let _: () = msg_send![panel_ref, setFloatingPanel: true];
    let _: () = msg_send![panel_ref, setWorksWhenModal: true];
    let _: () = msg_send![panel_ref, setBecomesKeyOnlyIfNeeded: true];
    let _: () = msg_send![panel_ref, setLevel: OVERLAY_NS_WINDOW_LEVEL];
    let _: () = msg_send![panel_ref, setCollectionBehavior: OVERLAY_COLLECTION_BEHAVIOR];
    let _: () = msg_send![panel_ref, setHidesOnDeactivate: false];
    let _: () = msg_send![panel_ref, setHasShadow: false];
    let _: () = msg_send![panel_ref, setOpaque: false];
    let _: () = msg_send![panel_ref, setBackgroundColor: &*clear];
    let _: () = msg_send![panel_ref, setMovableByWindowBackground: false];
    let _: () = msg_send![panel_ref, setAnimationBehavior: ANIMATION_BEHAVIOR_NONE];
}

unsafe fn teardown_overlay_panel_on_main() {
    let panel_raw = OVERLAY_PANEL_PTR.swap(0, Ordering::AcqRel);
    let delegate_raw = OVERLAY_DELEGATE_PTR.swap(0, Ordering::AcqRel);
    HOST_TAO_WINDOW_PTR.store(0, Ordering::Release);
    if panel_raw != 0 {
        let panel_obj = panel_raw as *mut AnyObject;
        if let Some(p_ref) = panel_obj.as_ref() {
            let _: () = msg_send![p_ref, orderOut: ptr::null::<AnyObject>()];
            let _: () = msg_send![p_ref, setDelegate: ptr::null::<AnyObject>()];
        }
        let _reclaimed = Retained::from_raw(panel_raw as *mut DoraVoiceOverlayPanel);
    }
    if delegate_raw != 0 {
        let _reclaimed = Retained::from_raw(delegate_raw as *mut DoraVoicePanelDelegate);
    }
}

/// Symmetrically tears down the native `NSPanel`, clears its weak delegate,
/// unbinds callbacks, and reclaims retained AppKit objects on the main thread.
pub fn teardown_overlay_panel() {
    cancel_pending_panel_move_save();
    *moved_callback_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    on_main_sync(|| unsafe {
        teardown_overlay_panel_on_main();
    });
}

/// Ensures the genuine non-activating `DoraVoiceOverlayPanel` exists and hosts Tauri's
/// `overlay` `WryWebViewParent` view, while permanently hiding the original `TaoWindow`.
pub fn configure_overlay_nswindow(ns_window_ptr: *mut c_void) {
    if ns_window_ptr.is_null() {
        return;
    }
    let tao_addr = ns_window_ptr as usize;
    on_main_sync(move || unsafe {
        let existing = OVERLAY_PANEL_PTR.load(Ordering::Acquire);
        let existing_host = HOST_TAO_WINDOW_PTR.load(Ordering::Acquire);
        if existing != 0 && existing_host == tao_addr {
            if let Some(panel_ref) = (existing as *mut AnyObject).as_ref() {
                apply_panel_attributes(panel_ref);
            }
            return;
        }
        if existing != 0 {
            teardown_overlay_panel_on_main();
        }

        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let tao_win = tao_addr as *mut AnyObject;
        let Some(tao_ref) = tao_win.as_ref() else {
            return;
        };

        let frame: NSRect = msg_send![tao_ref, frame];
        let panel_alloc = DoraVoiceOverlayPanel::alloc(mtm);
        let panel: Retained<DoraVoiceOverlayPanel> = msg_send![
            panel_alloc,
            initWithContentRect: frame,
            styleMask: STYLE_MASK_NONACTIVATING_PANEL,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ];
        let title = NSString::from_str("DoraVoice Overlay");
        let _: () = msg_send![&*panel, setTitle: &*title];
        let _: () = msg_send![&*panel, setReleasedWhenClosed: false];

        let panel_obj: &AnyObject = &*(&*panel as *const DoraVoiceOverlayPanel as *const AnyObject);
        apply_panel_attributes(panel_obj);

        let delegate_alloc = DoraVoicePanelDelegate::alloc(mtm);
        let delegate: Retained<DoraVoicePanelDelegate> = msg_send![delegate_alloc, init];
        let _: () = msg_send![&*panel, setDelegate: &*delegate];
        let delegate_raw = Retained::into_raw(delegate) as usize;
        OVERLAY_DELEGATE_PTR.store(delegate_raw, Ordering::Release);

        let content_view: Option<Retained<NSView>> = msg_send![tao_ref, contentView];
        if let Some(cv) = content_view {
            let empty_alloc = NSView::alloc(mtm);
            let empty_view: Retained<NSView> =
                msg_send![empty_alloc, initWithFrame: NSRect::ZERO];
            let _: () = msg_send![tao_ref, setContentView: &*empty_view];
            let _: () = msg_send![tao_ref, orderOut: ptr::null::<AnyObject>()];

            let _: () = msg_send![&*panel, setContentView: &*cv];
            let local_bounds = NSRect::new(NSPoint::new(0.0, 0.0), frame.size);
            let _: () = msg_send![&*cv, setFrame: local_bounds];
            let _: () = msg_send![&*cv, setAutoresizingMask: VIEW_AUTORESIZE_WIDTH_HEIGHT];
        }

        let raw = Retained::into_raw(panel) as usize;
        OVERLAY_PANEL_PTR.store(raw, Ordering::Release);
        HOST_TAO_WINDOW_PTR.store(tao_addr, Ordering::Release);
    });
}

/// Positions and sizes the native `NSPanel` using top-left logical coordinates matching Tauri.
/// Returns `false` if the panel has not yet been initialized.
pub fn set_overlay_panel_frame(x: f64, y: f64, width: f64, height: f64) -> bool {
    on_main_sync(move || unsafe {
        let panel_addr = OVERLAY_PANEL_PTR.load(Ordering::Acquire);
        if panel_addr == 0 {
            return false;
        }
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let screens = NSScreen::screens(mtm);
        let Some(primary) = screens.firstObject() else {
            return false;
        };
        let primary_h = primary.frame().size.height;
        let bottom_y = primary_h - (y + height);
        let frame = NSRect::new(NSPoint::new(x, bottom_y), NSSize::new(width, height));
        if let Some(panel_ref) = (panel_addr as *mut AnyObject).as_ref() {
            IN_PROGRAMMATIC_MOVE.store(true, Ordering::Release);
            let _: () = msg_send![panel_ref, setFrame: frame, display: true];
            IN_PROGRAMMATIC_MOVE.store(false, Ordering::Release);
            true
        } else {
            false
        }
    })
}

/// Brings the overlay panel above Fullscreen Spaces, Dock, and Menubar without stealing focus.
pub fn order_overlay_front_regardless(ns_window_ptr: *mut c_void) {
    let fallback_addr = ns_window_ptr as usize;
    on_main_sync(move || unsafe {
        let panel_addr = OVERLAY_PANEL_PTR.load(Ordering::Acquire);
        let target_addr = if panel_addr != 0 {
            panel_addr
        } else {
            fallback_addr
        };
        if target_addr == 0 {
            return;
        }
        if let Some(obj_ref) = (target_addr as *mut AnyObject).as_ref() {
            if panel_addr != 0 {
                apply_panel_attributes(obj_ref);
            }
            let _: () = msg_send![obj_ref, orderFrontRegardless];
        }
    });
}

/// Hides the overlay panel synchronously on the main thread (matches
/// `order_overlay_front_regardless` so rapid hide -> show transitions never race).
pub fn order_overlay_out(ns_window_ptr: *mut c_void) {
    let fallback_addr = ns_window_ptr as usize;
    on_main_sync(move || unsafe {
        let panel_addr = OVERLAY_PANEL_PTR.load(Ordering::Acquire);
        let target_addr = if panel_addr != 0 {
            panel_addr
        } else {
            fallback_addr
        };
        if target_addr == 0 {
            return;
        }
        if let Some(obj_ref) = (target_addr as *mut AnyObject).as_ref() {
            let _: () = msg_send![obj_ref, orderOut: ptr::null::<AnyObject>()];
        }
    });
}

/// Starts a native WindowServer drag on `DoraVoiceOverlayPanel`.
/// Final dragged coordinates are persisted by `DoraVoicePanelDelegate::windowDidMove:`.
pub fn start_overlay_panel_drag() -> bool {
    on_main_sync(move || unsafe {
        let panel_addr = OVERLAY_PANEL_PTR.load(Ordering::Acquire);
        if panel_addr == 0 {
            return false;
        }
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let Some(panel_ref) = (panel_addr as *mut NSWindow).as_ref() else {
            return false;
        };
        let app = NSApplication::sharedApplication(mtm);
        let current = app.currentEvent();
        let drag_event: Option<Retained<NSEvent>> = match current {
            Some(ev)
                if ev.r#type() == NSEventType::LeftMouseDown
                    && ev.windowNumber() == panel_ref.windowNumber() =>
            {
                Some(ev)
            }
            maybe_ev => {
                let ts = maybe_ev.as_ref().map(|e| e.timestamp()).unwrap_or(0.0);
                let flags = maybe_ev
                    .as_ref()
                    .map(|e| e.modifierFlags())
                    .unwrap_or(NSEventModifierFlags::empty());
                let screen_pt = NSEvent::mouseLocation();
                let fr = panel_ref.frame();
                let local_pt = NSPoint::new(
                    (screen_pt.x - fr.origin.x).clamp(0.0, fr.size.width),
                    (screen_pt.y - fr.origin.y).clamp(0.0, fr.size.height),
                );
                NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    NSEventType::LeftMouseDown,
                    local_pt,
                    flags,
                    ts,
                    panel_ref.windowNumber(),
                    None,
                    NSEventSubtype::WindowExposed.0 as isize,
                    1,
                    1.0,
                )
            }
        };
        let Some(ev) = drag_event else {
            return false;
        };
        IN_PROGRAMMATIC_MOVE.store(false, Ordering::Release);
        panel_ref.performWindowDragWithEvent(&ev);
        true
    })
}

fn screen_visible_frame_rect(screen: &NSScreen, primary_h: f64) -> ScreenRect {
    let vis = screen.visibleFrame();
    let top_y = primary_h - (vis.origin.y + vis.size.height);
    ScreenRect {
        x: vis.origin.x,
        y: top_y,
        width: vis.size.width,
        height: vis.size.height,
    }
}

/// Returns the `visibleFrame` of the display containing top-left logical point `(x, y)`
/// so saved positions on a secondary monitor stay on that monitor.
pub fn visible_frame_for_point(x: f64, y: f64) -> Option<ScreenRect> {
    on_main_sync(|| {
        let mtm = MainThreadMarker::new()?;
        let screens = NSScreen::screens(mtm);
        if screens.is_empty() {
            return None;
        }
        let primary = screens.firstObject()?;
        let primary_h = primary.frame().size.height;
        let cocoa_y = primary_h - y;

        for scr in screens.iter() {
            let fr = scr.frame();
            if x >= fr.origin.x
                && x <= fr.origin.x + fr.size.width
                && cocoa_y >= fr.origin.y
                && cocoa_y <= fr.origin.y + fr.size.height
            {
                return Some(screen_visible_frame_rect(&scr, primary_h));
            }
        }
        None
    })
}

/// Queries the active display's AppKit `visibleFrame` (excluding Dock & menu bar)
/// converted to top-left logical coordinates matching Tauri's `LogicalPosition`.
pub fn active_screen_visible_frame() -> Option<ScreenRect> {
    on_main_sync(|| {
        let mtm = MainThreadMarker::new()?;
        let screens = NSScreen::screens(mtm);
        if screens.is_empty() {
            return None;
        }
        let primary = screens.firstObject()?;
        let primary_h = primary.frame().size.height;
        let mouse = NSEvent::mouseLocation();

        let mut target = None;
        for scr in screens.iter() {
            let fr = scr.frame();
            let in_x = mouse.x >= fr.origin.x && mouse.x <= fr.origin.x + fr.size.width;
            let in_y = mouse.y >= fr.origin.y && mouse.y <= fr.origin.y + fr.size.height;
            if in_x && in_y {
                target = Some(scr);
                break;
            }
        }
        let chosen = target
            .or_else(|| NSScreen::mainScreen(mtm))
            .unwrap_or(primary);
        Some(screen_visible_frame_rect(&chosen, primary_h))
    })
}
