// Adapted from anomalyco/hex (MIT) — AXUIElementSetMessagingTimeout(0.25) & caret bounds scaffold.

use crate::{ActiveAppContext, CaretBounds, FrontmostAppIdentity};
use core_foundation::base::{CFGetTypeID, CFRelease, CFTypeID, CFTypeRef, TCFType};
use core_foundation::string::{CFString, CFStringRef};
use core_graphics::geometry::CGRect;
use objc2_app_kit::NSWorkspace;
use std::ffi::c_void;
use std::ptr;
use std::time::Instant;

pub const AX_MESSAGING_TIMEOUT_SECS: f32 = 0.25;
pub const K_AX_ERROR_SUCCESS: i32 = 0;
pub const K_AX_ERROR_NO_VALUE: i32 = -25212;
const K_AX_VALUE_CGRECT_TYPE: i32 = 3;

type AXUIElementRef = *const c_void;
type AXValueRef = *const c_void;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, timeout_in_seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: AXUIElementRef,
        parameterized_attribute: CFStringRef,
        parameter: CFTypeRef,
        result: *mut CFTypeRef,
    ) -> i32;
    fn AXValueGetValue(value: AXValueRef, the_type: i32, value_ptr: *mut c_void) -> bool;
    fn AXValueGetTypeID() -> CFTypeID;
}

struct CfOwned(CFTypeRef);

impl CfOwned {
    unsafe fn from_raw(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            Some(Self(ptr))
        }
    }

    fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for CfOwned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

fn copy_ax_attr(el: AXUIElementRef, attr_name: &str) -> Result<CfOwned, i32> {
    let attr = CFString::new(attr_name);
    let mut out: CFTypeRef = ptr::null();
    let err = unsafe {
        AXUIElementCopyAttributeValue(el, attr.as_concrete_TypeRef(), &mut out)
    };
    if err != K_AX_ERROR_SUCCESS {
        return Err(err);
    }
    unsafe { CfOwned::from_raw(out) }.ok_or(K_AX_ERROR_NO_VALUE)
}

fn cf_type_to_string(val: &CfOwned) -> Option<String> {
    unsafe {
        if CFGetTypeID(val.as_ptr()) != CFString::type_id() {
            return None;
        }
        let s = CFString::wrap_under_get_rule(val.as_ptr() as CFStringRef);
        Some(s.to_string())
    }
}

pub(crate) fn is_self_or_invalid_pid(pid: i32) -> bool {
    pid <= 0 || pid == (std::process::id() as i32)
}

fn frontmost_app_identity() -> Option<(String, String, i32)> {
    objc2::rc::autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let app = workspace.frontmostApplication()?;
        let app_id = app
            .bundleIdentifier()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let app_name = app
            .localizedName()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let pid = app.processIdentifier();
        Some((app_id, app_name, pid))
    })
}

/// Zero-AX, <0.1ms frontmost app identity for synchronous privacy gating & paste-target checks.
pub fn frontmost_app_identity_fast() -> Option<FrontmostAppIdentity> {
    let (app_id, app_name, pid) = frontmost_app_identity()?;
    Some(FrontmostAppIdentity {
        app_id,
        app_name,
        pid,
    })
}

/// Bounded fingerprint (PID + AXRole/AXSubrole/AXTitle) of the currently focused UI element.
pub fn focused_element_fingerprint() -> Option<String> {
    let (_, _, pid) = frontmost_app_identity()?;
    let app_el = create_bounded_app_element(pid)?;
    let foc_el = copy_ax_attr(app_el.as_ptr(), "AXFocusedUIElement").ok()?;
    unsafe {
        AXUIElementSetMessagingTimeout(foc_el.as_ptr(), AX_MESSAGING_TIMEOUT_SECS);
    }
    let role = copy_ax_attr(foc_el.as_ptr(), "AXRole")
        .ok()
        .and_then(|v| cf_type_to_string(&v))
        .unwrap_or_default();
    let subrole = copy_ax_attr(foc_el.as_ptr(), "AXSubrole")
        .ok()
        .and_then(|v| cf_type_to_string(&v))
        .unwrap_or_default();
    let title = copy_ax_attr(foc_el.as_ptr(), "AXTitle")
        .ok()
        .and_then(|v| cf_type_to_string(&v))
        .unwrap_or_default();
    Some(format!("{pid}|{role}|{subrole}|{title}"))
}

fn create_bounded_app_element(pid: i32) -> Option<CfOwned> {
    if is_self_or_invalid_pid(pid) {
        return None;
    }
    let raw = unsafe { AXUIElementCreateApplication(pid) };
    let owned = unsafe { CfOwned::from_raw(raw) }?;
    unsafe {
        AXUIElementSetMessagingTimeout(owned.as_ptr(), AX_MESSAGING_TIMEOUT_SECS);
    }
    Some(owned)
}

/// Instant (<0.1ms) NSWorkspace identity + 0.25s timeout-bounded AX probe.
pub fn probe_frontmost_app() -> Option<ActiveAppContext> {
    let start = Instant::now();
    let (app_id, app_name, pid) = frontmost_app_identity()?;

    let mut window_title = String::new();
    let mut ax_readable = false;
    let mut ax_error = K_AX_ERROR_NO_VALUE;

    if let Some(app_el) = create_bounded_app_element(pid) {
        if let Ok(win_el) = copy_ax_attr(app_el.as_ptr(), "AXFocusedWindow") {
            unsafe {
                AXUIElementSetMessagingTimeout(win_el.as_ptr(), AX_MESSAGING_TIMEOUT_SECS);
            }
            if let Ok(title_val) = copy_ax_attr(win_el.as_ptr(), "AXTitle") {
                if let Some(t) = cf_type_to_string(&title_val) {
                    window_title = t;
                }
            }
        }

        match copy_ax_attr(app_el.as_ptr(), "AXFocusedUIElement") {
            Ok(foc_el) => {
                unsafe {
                    AXUIElementSetMessagingTimeout(foc_el.as_ptr(), AX_MESSAGING_TIMEOUT_SECS);
                }
                match copy_ax_attr(foc_el.as_ptr(), "AXValue") {
                    Ok(_) => {
                        ax_readable = true;
                        ax_error = K_AX_ERROR_SUCCESS;
                    }
                    Err(err) => {
                        ax_readable = false;
                        ax_error = err;
                    }
                }
            }
            Err(err) => {
                ax_readable = false;
                ax_error = err;
            }
        }
    }

    Some(ActiveAppContext {
        app_id,
        app_name,
        window_title,
        ax_readable,
        ax_error,
        probe_ms: start.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Best-effort 0.25s-bounded caret bounds query via `AXBoundsForRange`.
pub fn query_caret_bounds() -> Option<CaretBounds> {
    let (_, _, pid) = frontmost_app_identity()?;
    let app_el = create_bounded_app_element(pid)?;
    let foc_el = copy_ax_attr(app_el.as_ptr(), "AXFocusedUIElement").ok()?;
    unsafe {
        AXUIElementSetMessagingTimeout(foc_el.as_ptr(), AX_MESSAGING_TIMEOUT_SECS);
    }

    let range_val = copy_ax_attr(foc_el.as_ptr(), "AXSelectedTextRange").ok()?;
    let param_attr = CFString::new("AXBoundsForRange");
    let mut bounds_raw: CFTypeRef = ptr::null();
    let err = unsafe {
        AXUIElementCopyParameterizedAttributeValue(
            foc_el.as_ptr(),
            param_attr.as_concrete_TypeRef(),
            range_val.as_ptr(),
            &mut bounds_raw,
        )
    };
    if err != K_AX_ERROR_SUCCESS {
        return None;
    }
    let bounds_val = unsafe { CfOwned::from_raw(bounds_raw) }?;

    unsafe {
        if CFGetTypeID(bounds_val.as_ptr()) != AXValueGetTypeID() {
            return None;
        }
        let mut rect = CGRect::default();
        let ok = AXValueGetValue(
            bounds_val.as_ptr(),
            K_AX_VALUE_CGRECT_TYPE,
            (&mut rect as *mut CGRect) as *mut c_void,
        );
        if ok {
            Some(CaretBounds {
                x: rect.origin.x,
                y: rect.origin.y,
                width: rect.size.width,
                height: rect.size.height,
            })
        } else {
            None
        }
    }
}

/// Best-effort 0.25s-bounded read of `AXValue` text from the focused UI element.
/// Used solely by the 15-second post-paste edit observer on AX-readable apps.
pub fn read_focused_text_value() -> Option<String> {
    let (_, _, pid) = frontmost_app_identity()?;
    let app_el = create_bounded_app_element(pid)?;
    let foc_el = copy_ax_attr(app_el.as_ptr(), "AXFocusedUIElement").ok()?;
    unsafe {
        AXUIElementSetMessagingTimeout(foc_el.as_ptr(), AX_MESSAGING_TIMEOUT_SECS);
    }
    let val = copy_ax_attr(foc_el.as_ptr(), "AXValue").ok()?;
    cf_type_to_string(&val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ax_timeout_is_250ms_and_probes_return_bounded() {
        assert!((AX_MESSAGING_TIMEOUT_SECS - 0.25).abs() < f32::EPSILON);
        let t0 = Instant::now();
        let _ctx = probe_frontmost_app();
        let _bounds = query_caret_bounds();
        // Should return within a bounded time even in headless CI
        assert!(t0.elapsed().as_secs_f32() < 2.0);
    }

    #[test]
    fn self_pid_never_creates_ax_element_and_off_main_probe_is_safe() {
        assert!(create_bounded_app_element(std::process::id() as i32).is_none());
        assert!(create_bounded_app_element(0).is_none());
        assert!(create_bounded_app_element(-1).is_none());

        let joined = std::thread::spawn(|| {
            let _ = probe_frontmost_app();
            let _ = query_caret_bounds();
            let _ = read_focused_text_value();
        })
        .join();
        assert!(joined.is_ok());
    }
}
