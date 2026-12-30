// Draggable WeChat-parity floating green orb + frosted side bubble overlay controller.
// Native macOS NSWindow level is raised above the Dock (level 25) via dv_os::macos_panel
// while keeping `focus: false` so it never steals keyboard focus.

use crate::ipc::AppState;
use dv_core::styles::StyleMode;
use dv_os::{is_plausible_caret_bounds, CaretBounds, ScreenRect};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, LogicalPosition, Manager, Position, State};

pub const OVERLAY_STATE_EVENT: &str = "doravoice://overlay-state";
pub const OVERLAY_WINDOW_LABEL: &str = "overlay";
pub const OVERLAY_WIDTH: f64 = 420.0;
pub const OVERLAY_HEIGHT: f64 = 76.0;
pub const OVERLAY_DOCK_CLEARANCE: f64 = 28.0;

static PROGRAMMATIC_MOVE: AtomicBool = AtomicBool::new(false);
static PROGRAMMATIC_MOVE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn is_programmatic_move() -> bool {
    PROGRAMMATIC_MOVE.load(Ordering::Acquire)
        || now_epoch_ms() < PROGRAMMATIC_MOVE_UNTIL_MS.load(Ordering::Acquire)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlayStatePayload {
    pub recording_state: String,
    pub engine_label: String,
    pub style_mode: StyleMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recording_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_norm: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_stop_countdown_secs: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rms_dbfs: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub degraded_cpu: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub off_focus_text: Option<String>,
}

impl OverlayStatePayload {
    pub fn idle(engine_label: impl Into<String>, style_mode: StyleMode, cpu_only: bool) -> Self {
        Self {
            recording_state: "idle".to_string(),
            engine_label: engine_label.into(),
            style_mode,
            recording_mode: None,
            level_norm: None,
            auto_stop_countdown_secs: None,
            rms_dbfs: None,
            degraded_cpu: Some(cpu_only),
            live_text: None,
            hint: None,
            off_focus_text: None,
        }
    }
}

pub fn clamp_overlay_to_visible_frame(x: f64, y: f64, vis: ScreenRect) -> (f64, f64) {
    let min_x = vis.x + 8.0;
    let max_x = (vis.x + vis.width - OVERLAY_WIDTH - 8.0).max(min_x);
    let min_y = vis.y + 8.0;
    let max_y = (vis.y + vis.height - OVERLAY_HEIGHT - 8.0).max(min_y);
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

pub fn compute_visible_bottom_center(vis: ScreenRect) -> (f64, f64) {
    let raw_x = vis.x + (vis.width - OVERLAY_WIDTH) * 0.5;
    let raw_y = vis.y + vis.height - OVERLAY_HEIGHT - OVERLAY_DOCK_CLEARANCE;
    clamp_overlay_to_visible_frame(raw_x, raw_y, vis)
}

pub fn compute_caret_overlay_position(caret: CaretBounds) -> (f64, f64) {
    let x = caret.x - 26.0;
    let y = if caret.y > OVERLAY_HEIGHT + 24.0 {
        caret.y - OVERLAY_HEIGHT - 10.0
    } else {
        caret.y + caret.height.max(18.0) + 10.0
    };
    (x, y)
}

/// Priority chain: user dragged position (clamped) > plausible caret bounds (clamped)
/// > active display `visibleFrame` bottom-center clearing Dock & menu bar.
pub fn resolve_overlay_position(
    saved_pos: Option<(f64, f64)>,
    caret: Option<CaretBounds>,
    vis: ScreenRect,
) -> (f64, f64) {
    if let Some((sx, sy)) = saved_pos {
        if sx.is_finite() && sy.is_finite() {
            return clamp_overlay_to_visible_frame(sx, sy, vis);
        }
    }
    if let Some(bounds) = caret {
        if is_plausible_caret_bounds(bounds, Some(vis)) {
            let (cx, cy) = compute_caret_overlay_position(bounds);
            return clamp_overlay_to_visible_frame(cx, cy, vis);
        }
    }
    compute_visible_bottom_center(vis)
}

pub fn emit_overlay_state(app: &AppHandle, payload: &OverlayStatePayload) {
    let _ = app.emit_to(OVERLAY_WINDOW_LABEL, OVERLAY_STATE_EVENT, payload);
    let _ = app.emit(OVERLAY_STATE_EVENT, payload);
}

pub fn configure_native_overlay(app: &AppHandle) {
    let Some(_win) = app.get_webview_window(OVERLAY_WINDOW_LABEL) else {
        return;
    };
    #[cfg(target_os = "macos")]
    {
        if let Ok(ptr) = _win.ns_window() {
            dv_os::macos_panel::configure_overlay_nswindow(ptr);
        }
    }
}

fn active_visible_frame(win: &tauri::WebviewWindow) -> Option<ScreenRect> {
    #[cfg(target_os = "macos")]
    {
        if let Some(vis) = dv_os::macos_panel::active_screen_visible_frame() {
            return Some(vis);
        }
    }
    let mon = win
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| win.primary_monitor().ok().flatten())?;
    let scale = mon.scale_factor().max(1.0);
    let pos = mon.position();
    let size = mon.size();
    let h = size.height as f64 / scale;
    // Conservative fallback when AppKit visibleFrame is unavailable: reserve 28pt menu + 72pt Dock.
    Some(ScreenRect {
        x: pos.x as f64 / scale,
        y: pos.y as f64 / scale + 28.0,
        width: size.width as f64 / scale,
        height: (h - 100.0).max(200.0),
    })
}

fn read_saved_overlay_pos(app: &AppHandle) -> Option<(f64, f64)> {
    #[cfg(target_os = "macos")]
    {
        if let Some((lx, ly)) = dv_os::macos_panel::latest_overlay_panel_pos() {
            return Some((lx as f64, ly as f64));
        }
    }
    app.try_state::<Arc<AppState>>().and_then(|st| {
        st.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .ui
            .overlay_pos
            .map(|p| (p.x as f64, p.y as f64))
    })
}

fn move_overlay_programmatically(win: &tauri::WebviewWindow, x: f64, y: f64) -> bool {
    #[cfg(target_os = "macos")]
    {
        if dv_os::macos_panel::set_overlay_panel_frame(x, y, OVERLAY_WIDTH, OVERLAY_HEIGHT) {
            return true;
        }
    }
    PROGRAMMATIC_MOVE.store(true, Ordering::Release);
    PROGRAMMATIC_MOVE_UNTIL_MS.store(now_epoch_ms().saturating_add(150), Ordering::Release);
    let ok = win
        .set_position(Position::Logical(LogicalPosition::new(x, y)))
        .is_ok();
    PROGRAMMATIC_MOVE.store(false, Ordering::Release);
    ok
}

pub fn position_overlay_for_caret(app: &AppHandle, caret: Option<CaretBounds>) -> bool {
    let Some(win) = app.get_webview_window(OVERLAY_WINDOW_LABEL) else {
        return false;
    };
    let saved = read_saved_overlay_pos(app);
    #[cfg(target_os = "macos")]
    let vis_opt = saved
        .and_then(|(sx, sy)| {
            dv_os::macos_panel::visible_frame_for_point(
                sx + OVERLAY_WIDTH * 0.5,
                sy + OVERLAY_HEIGHT * 0.5,
            )
        })
        .or_else(|| active_visible_frame(&win));
    #[cfg(not(target_os = "macos"))]
    let vis_opt = active_visible_frame(&win);
    let Some(vis) = vis_opt else {
        return false;
    };
    let (x, y) = resolve_overlay_position(saved, caret, vis);
    move_overlay_programmatically(&win, x, y)
}

pub fn show_overlay(
    app: &AppHandle,
    caret: Option<CaretBounds>,
    payload: &OverlayStatePayload,
) {
    configure_native_overlay(app);
    emit_overlay_state(app, payload);
    let _ = position_overlay_for_caret(app, caret);
    if let Some(win) = app.get_webview_window(OVERLAY_WINDOW_LABEL) {
        #[cfg(target_os = "macos")]
        {
            // NEVER call win.show() on macOS: tao 0.38 calls makeKeyAndOrderFront(nil),
            // which can activate our own WebView and steal focus from the user's editor.
            if let Ok(ptr) = win.ns_window() {
                dv_os::macos_panel::order_overlay_front_regardless(ptr);
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = win.show();
        }
    }
}

pub fn hide_overlay(app: &AppHandle, payload: &OverlayStatePayload) {
    emit_overlay_state(app, payload);
    if let Some(win) = app.get_webview_window(OVERLAY_WINDOW_LABEL) {
        #[cfg(target_os = "macos")]
        {
            if let Ok(ptr) = win.ns_window() {
                dv_os::macos_panel::order_overlay_out(ptr);
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = win.hide();
        }
    }
}

#[tauri::command]
pub fn reset_overlay_position(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    dv_os::macos_panel::cancel_pending_panel_move_save();
    {
        let _w = state
            .config_write_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = state.config.read().unwrap_or_else(|e| e.into_inner()).clone();
        cfg.ui.overlay_pos = None;
        let saved = cfg.save(&state.paths).map_err(|e| e.to_string())?;
        *state.config.write().unwrap_or_else(|e| e.into_inner()) = saved;
    }
    if app.get_webview_window(OVERLAY_WINDOW_LABEL).is_some()
        && !position_overlay_for_caret(&app, None)
    {
        return Err("overlay_reposition_failed".to_string());
    }
    Ok(())
}

#[tauri::command]
pub async fn start_overlay_drag(
    app: AppHandle,
    _state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        if matches!(
            tokio::task::spawn_blocking(dv_os::macos_panel::start_overlay_panel_drag).await,
            Ok(true)
        ) {
            return Ok(());
        }
    }
    let Some(win) = app.get_webview_window(OVERLAY_WINDOW_LABEL) else {
        return Err("overlay_window_missing".to_string());
    };
    win.start_dragging().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_visible_frame_clearance_and_priority() {
        // 1440x900 display with 25pt menu bar and 75pt bottom Dock => visibleFrame height 800
        let vis = ScreenRect {
            x: 0.0,
            y: 25.0,
            width: 1440.0,
            height: 800.0,
        };
        let (bx, by) = resolve_overlay_position(None, None, vis);
        assert_eq!(bx, (1440.0 - OVERLAY_WIDTH) * 0.5);
        assert_eq!(by, 25.0 + 800.0 - OVERLAY_HEIGHT - OVERLAY_DOCK_CLEARANCE);
        // Strictly above Dock top (y = 825)
        assert!(by + OVERLAY_HEIGHT <= 825.0);

        // Saved user position overrides caret and clamps inside visibleFrame
        let (sx, sy) = resolve_overlay_position(
            Some((5000.0, -40.0)),
            Some(CaretBounds {
                x: 400.0,
                y: 300.0,
                width: 2.0,
                height: 18.0,
            }),
            vis,
        );
        assert_eq!(sx, 1440.0 - OVERLAY_WIDTH - 8.0);
        assert_eq!(sy, 25.0 + 8.0);

        // Bogus (0,0) caret falls back to Dock-safe bottom-center
        let (fx, fy) = resolve_overlay_position(
            None,
            Some(CaretBounds {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            }),
            vis,
        );
        assert_eq!((fx, fy), (bx, by));

        // Valid caret positions orb near caret when no saved position exists
        let (cx, cy) = resolve_overlay_position(
            None,
            Some(CaretBounds {
                x: 500.0,
                y: 400.0,
                width: 2.0,
                height: 18.0,
            }),
            vis,
        );
        assert!(cx > 400.0 && cy < 400.0);
    }
}
