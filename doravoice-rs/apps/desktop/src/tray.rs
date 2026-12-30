// Adapted from cjpais/Handy (MIT) — Tauri v2 tray icon & menu.

use crate::gateway::GatewayState;
use crate::ipc::{perform_re_paste_latest, toggle_asr_engine_mode, AppState};
use crate::overlay::emit_overlay_state;
use dv_core::storage::StorageEngine;
use std::sync::Arc;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

pub const MENU_STATS_SUMMARY: &str = "stats_summary";
pub const MENU_GRANT_PERMISSIONS: &str = "grant_permissions";
pub const MENU_TOGGLE_DICTATION: &str = "toggle_dictation";

fn permission_menu_state() -> (String, bool) {
    #[cfg(target_os = "macos")]
    {
        if !dv_os::macos_hotkey::is_accessibility_trusted() {
            return (
                "开启快捷键与自动粘贴（点此授权）".to_string(),
                true,
            );
        }
    }
    ("快捷键与自动粘贴已就绪".to_string(), false)
}
pub const MENU_TOGGLE_ENGINE: &str = "toggle_engine";
pub const MENU_RE_PASTE: &str = "re_paste_latest";
pub const MENU_TOGGLE_SOUND: &str = "toggle_sound_feedback";
pub const MENU_OPEN_SETTINGS: &str = "open_settings_panel";
pub const MENU_QUIT: &str = "quit_app";

const LABEL_TOGGLE_DICTATION: &str = "开始 / 停止录音（右 Option）";
const LABEL_TOGGLE_ENGINE: &str = "切换识别引擎（本地 / 云端）";
const LABEL_RE_PASTE: &str = "重新粘贴最近一条";
const LABEL_TOGGLE_SOUND: &str = "提示音反馈";
const LABEL_OPEN_SETTINGS: &str = "打开主面板…";
const LABEL_QUIT: &str = "退出 DoraVoice";

fn format_cn_duration(ms: u64) -> String {
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}小时{mins}分")
    } else if mins > 0 {
        format!("{mins}分{secs}秒")
    } else {
        format!("{secs}秒")
    }
}

fn format_tray_stats_line(state: &AppState) -> String {
    match state.storage.get_stats() {
        Ok(stats) => format!(
            "今日 {} · {}字 ｜ 累计 {} · {}字",
            format_cn_duration(stats.today.duration_ms),
            stats.today.clean_chars,
            format_cn_duration(stats.lifetime.duration_ms),
            stats.lifetime.clean_chars,
        ),
        Err(_) => "今日 0秒 · 0字 ｜ 累计 0秒 · 0字".to_string(),
    }
}

/// Renders a crisp 44x44 (@2x) monochrome rounded-waveform template tray icon in pure Rust.
fn build_waveform_tray_icon() -> tauri::image::Image<'static> {
    const SIZE: usize = 44;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    let bars: &[(f32, f32)] = &[
        (8.0, 10.0),
        (15.0, 20.0),
        (22.0, 30.0),
        (29.0, 20.0),
        (36.0, 10.0),
    ];
    let radius = 1.9_f32;
    let cy = (SIZE as f32) * 0.5;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let mut min_dist = f32::INFINITY;
            for &(cx, h) in bars {
                let half_h = (h * 0.5 - radius).max(0.0);
                let dx = (px - cx).abs();
                let qy = ((py - cy).abs() - half_h).max(0.0);
                let dist = (dx * dx + qy * qy).sqrt() - radius;
                if dist < min_dist {
                    min_dist = dist;
                }
            }
            // Anti-aliased 1px smooth edge
            let cov = (0.5 - min_dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                let idx = (y * SIZE + x) * 4;
                rgba[idx] = 0;
                rgba[idx + 1] = 0;
                rgba[idx + 2] = 0;
                rgba[idx + 3] = (cov * 255.0).round() as u8;
            }
        }
    }

    tauri::image::Image::new_owned(rgba, SIZE as u32, SIZE as u32)
}

pub fn setup_tray(
    app: &AppHandle,
    state: Arc<AppState>,
    gw_state: Arc<GatewayState>,
) -> tauri::Result<()> {
    let stats_item = MenuItem::with_id(
        app,
        MENU_STATS_SUMMARY,
        format_tray_stats_line(&state),
        false,
        None::<&str>,
    )?;
    let (perm_title, perm_enabled) = permission_menu_state();
    let perm_item = MenuItem::with_id(
        app,
        MENU_GRANT_PERMISSIONS,
        perm_title,
        perm_enabled,
        None::<&str>,
    )?;
    let sep_top = PredefinedMenuItem::separator(app)?;
    let toggle_dictation = MenuItem::with_id(
        app,
        MENU_TOGGLE_DICTATION,
        LABEL_TOGGLE_DICTATION,
        true,
        None::<&str>,
    )?;
    let toggle_engine = MenuItem::with_id(
        app,
        MENU_TOGGLE_ENGINE,
        LABEL_TOGGLE_ENGINE,
        true,
        None::<&str>,
    )?;
    let re_paste = MenuItem::with_id(
        app,
        MENU_RE_PASTE,
        LABEL_RE_PASTE,
        true,
        Some("Alt+Shift+V"),
    )?;
    let toggle_sound = CheckMenuItem::with_id(
        app,
        MENU_TOGGLE_SOUND,
        LABEL_TOGGLE_SOUND,
        true,
        state.audio_cues.is_enabled(),
        None::<&str>,
    )?;
    let open_settings = MenuItem::with_id(
        app,
        MENU_OPEN_SETTINGS,
        LABEL_OPEN_SETTINGS,
        true,
        None::<&str>,
    )?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, MENU_QUIT, LABEL_QUIT, true, Some("CmdOrCtrl+Q"))?;

    let menu = Menu::with_items(
        app,
        &[
            &stats_item,
            &perm_item,
            &sep_top,
            &toggle_dictation,
            &toggle_engine,
            &re_paste,
            &toggle_sound,
            &sep,
            &open_settings,
            &quit,
        ],
    )?;

    let stats_item_handle = stats_item.clone();
    let perm_item_handle = perm_item.clone();
    let toggle_sound_handle = toggle_sound.clone();
    let toggle_sound_sync_handle = toggle_sound.clone();
    let sync_cb: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(move |enabled: bool| {
        let _ = toggle_sound_sync_handle.set_checked(enabled);
    });
    *state
        .tray_sound_sync
        .write()
        .unwrap_or_else(|e| e.into_inner()) = Some(sync_cb);
    let state_for_menu = Arc::clone(&state);
    let state_for_click = Arc::clone(&state);
    let gw_for_menu = Arc::clone(&gw_state);

    let mut builder = TrayIconBuilder::with_id("doravoice-tray")
        .menu(&menu)
        .tooltip("DoraVoice")
        .show_menu_on_left_click(true)
        .on_menu_event(move |app_handle, event| match event.id().as_ref() {
            MENU_GRANT_PERMISSIONS => {
                #[cfg(target_os = "macos")]
                {
                    let _ = dv_os::macos_hotkey::request_accessibility_prompt();
                    dv_os::macos_hotkey::open_accessibility_settings();
                }
            }
            MENU_TOGGLE_DICTATION => {
                let active_sid = state_for_menu.dictation.active_session_id();
                if active_sid != 0 {
                    let s = Arc::clone(&state_for_menu);
                    let g = Arc::clone(&gw_for_menu);
                    let h = app_handle.clone();
                    let task = tauri::async_runtime::spawn(async move {
                        let _ = crate::dictation::stop_and_settle_session(
                            &s,
                            &g,
                            Some(&h),
                            Some(active_sid),
                        )
                        .await;
                    });
                    state_for_menu.dictation.register_settlement_task(task);
                } else if let Err(err) = state_for_menu.dictation.start(
                    &state_for_menu,
                    Some(Arc::clone(&gw_for_menu)),
                    Some(app_handle),
                    true,
                ) {
                    tracing::warn!("tray start dictation skipped: {err}");
                }
            }
            MENU_TOGGLE_ENGINE => {
                match toggle_asr_engine_mode(&state_for_menu) {
                    Ok(_) => {
                        emit_overlay_state(app_handle, &state_for_menu.current_overlay_payload());
                    }
                    Err(err) => {
                        tracing::warn!("tray toggle_engine failed: {err}");
                    }
                }
            }
            MENU_RE_PASTE => {
                if let Err(err) = perform_re_paste_latest(&state_for_menu) {
                    tracing::warn!("tray re_paste failed: {err}");
                }
            }
            MENU_TOGGLE_SOUND => {
                let enabled = state_for_menu.toggle_sound_feedback_sync();
                let _ = toggle_sound_handle.set_checked(enabled);
            }
            MENU_OPEN_SETTINGS => {
                open_main_settings_window(app_handle);
            }
            MENU_QUIT => {
                let s = Arc::clone(&state_for_menu);
                let g = Arc::clone(&gw_for_menu);
                let h = app_handle.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_secs(6),
                        s.dictation.begin_shutdown_and_drain(&s, &g, Some(&h)),
                    )
                    .await;
                    #[cfg(target_os = "macos")]
                    dv_os::macos_panel::teardown_overlay_panel();
                    let _ = s.supervisor.shutdown();
                    h.exit(0);
                });
            }
            _ => {}
        })
        .on_tray_icon_event(move |_tray, event| {
            if let TrayIconEvent::Click {
                button_state: MouseButtonState::Down,
                ..
            } = event
            {
                let _ = stats_item_handle.set_text(format_tray_stats_line(&state_for_click));
                let (perm_title, perm_enabled) = permission_menu_state();
                let _ = perm_item_handle.set_text(perm_title);
                let _ = perm_item_handle.set_enabled(perm_enabled);
            }
        });

    #[cfg(target_os = "macos")]
    {
        builder = builder.icon_templated(build_waveform_tray_icon());
    }
    #[cfg(not(target_os = "macos"))]
    {
        builder = builder.icon(build_waveform_tray_icon());
    }

    let _tray = builder.build(app)?;
    Ok(())
}

pub fn open_main_settings_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_tray_icon_renders_five_distinct_bars() {
        let img = build_waveform_tray_icon();
        let w = img.width() as usize;
        let rgba = img.rgba();
        let alpha = |x: usize, y: usize| rgba[(y * w + x) * 4 + 3];

        for cx in [8usize, 15, 22, 29, 36] {
            assert_eq!(alpha(cx, 22), 255, "expected solid bar at ({cx}, 22)");
        }
        for gx in [11usize, 18, 25, 32] {
            assert_eq!(alpha(gx, 22), 0, "expected clear gap at ({gx}, 22)");
        }
    }

    #[test]
    fn tray_menu_labels_contain_zero_emoji() {
        let is_emoji = |c: char| {
            matches!(
                c as u32,
                0x1F300..=0x1FAFF | 0x2600..=0x27BF | 0x1F1E6..=0x1F1FF | 0xFE0F
            )
        };
        let (perm_label, _) = permission_menu_state();
        for label in [
            perm_label.as_str(),
            LABEL_TOGGLE_DICTATION,
            LABEL_TOGGLE_ENGINE,
            LABEL_RE_PASTE,
            LABEL_TOGGLE_SOUND,
            LABEL_OPEN_SETTINGS,
            LABEL_QUIT,
            "开启快捷键与自动粘贴（点此授权）",
            "快捷键与自动粘贴已就绪",
        ] {
            assert!(
                !label.chars().any(is_emoji),
                "unexpected emoji in tray menu label: {label}"
            );
        }
    }
}
