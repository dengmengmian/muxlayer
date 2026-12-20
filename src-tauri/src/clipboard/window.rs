#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::panel_diagnostics;

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use super::layout::compute_panel_layout;
use super::paste_session;
use super::types::{PanelChrome, PanelChromeQuery, PanelState};
use super::{ClipboardRuntime, ClipboardSettings};
use std::sync::Arc;

static RECLAIM: std::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>> =
    std::sync::Mutex::new(None);

fn preferences(app: &AppHandle) -> Result<ClipboardSettings, String> {
    app.try_state::<Arc<ClipboardRuntime>>()
        .ok_or("clipboard runtime unavailable")?
        .read_settings()
        .map_err(|e| e.message)
}

const PANEL_LABEL: &str = "clipboard";
const SETTINGS_LABEL: &str = "clipboard-settings";

pub(super) fn release_panel(app: &AppHandle) -> Result<(), String> {
    if let Some(task) = RECLAIM.lock().map_err(|e| e.to_string())?.take() {
        task.abort();
    }
    paste_session::clear_armed_target();
    if let Some(win) = app.get_webview_window(PANEL_LABEL) {
        destroy_panel(&win)?;
    }
    Ok(())
}

// Reclaim the hidden page once per idle period. Keep the macOS WebView
// warm so its next opening slide does not wait for a new WebKit process.
fn schedule_reclaim(app: &AppHandle) {
    let handle = app.clone();
    if let Ok(mut slot) = RECLAIM.lock() {
        if let Some(old) = slot.take() {
            old.abort()
        }
        *slot = Some(tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            let app = handle.clone();
            if let Err(e) = handle.run_on_main_thread(move || {
                if let Some(win) = app.get_webview_window(PANEL_LABEL) {
                    if matches!(panel_state(&win), Ok(state) if !state.visible) {
                        paste_session::clear_armed_target();
                        #[cfg(target_os = "macos")]
                        match win.reload() {
                            Ok(()) => return,
                            Err(e) => eprintln!("[clipboard] reload hidden panel failed: {e}"),
                        }
                        if let Err(e) = destroy_panel(&win) {
                            eprintln!("[clipboard] release panel failed: {e}")
                        }
                    }
                }
            }) {
                eprintln!("[clipboard] release dispatch failed: {e}")
            }
        }));
    }
}

/// 全局快捷键可能在非 UI 线程触发，窗口创建必须切回主线程。
pub fn toggle_clipboard_panel(app: &AppHandle) {
    let app = app.clone();
    if let Err(e) = app.clone().run_on_main_thread(move || {
        if let Err(err) = toggle_clipboard_panel_on_main(&app) {
            eprintln!("[clipboard] toggle panel failed: {err}");
        }
    }) {
        eprintln!("[clipboard] run_on_main_thread failed: {e}");
    }
}

fn destroy_panel(win: &WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    macos::detach(win)?;
    win.destroy().map_err(|e| e.to_string())
}

pub fn panel_state(_win: &WebviewWindow) -> Result<PanelState, String> {
    #[cfg(target_os = "macos")]
    return macos::state();
    #[cfg(not(target_os = "macos"))]
    Ok(PanelState {
        visible: _win.is_visible().map_err(|e| e.to_string())?,
        focused: _win.is_focused().map_err(|e| e.to_string())?,
    })
}

pub fn hide_panel(win: &WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    macos::hide()?;
    #[cfg(not(target_os = "macos"))]
    win.hide().map_err(|e| e.to_string())?;
    schedule_reclaim(win.app_handle());
    Ok(())
}

/// 非固定面板：失焦或点击其它应用时收起（ui.md）。
pub fn hide_panel_if_not_pinned(app: &AppHandle) -> Result<(), String> {
    let settings = preferences(app)?;
    if !settings.recording_enabled {
        return Ok(());
    }
    if !settings.pinned_panel {
        if let Some(win) = app.get_webview_window(PANEL_LABEL) {
            hide_panel(&win)?;
        }
    }
    Ok(())
}

/// 系统授权弹窗 / 系统设置页需要用户操作：先取消置顶并隐藏，且勿立刻再 show。
pub fn release_panel_for_system_ui(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(PANEL_LABEL) {
        #[cfg(not(target_os = "macos"))]
        let _ = win.set_always_on_top(false);
        if let Err(e) = hide_panel(&win) {
            eprintln!("[clipboard] hide panel: {e}");
        }
    }
}

fn toggle_clipboard_panel_on_main(app: &AppHandle) -> Result<(), String> {
    let prefs = preferences(app)?;
    if !prefs.recording_enabled {
        return open_clipboard_settings(app);
    }
    let existing = app.get_webview_window(PANEL_LABEL);
    #[cfg(target_os = "macos")]
    {
        // Take one snapshot before Wry can activate our own application.
        let target = super::platform::capture_paste_target();
        let (screen, hide) = macos::toggle_destination(target.as_ref().map(|app| app.pid))?;
        if let Some(win) = &existing {
            if hide {
                return hide_panel(win);
            }
            macos::resize(&prefs, 0, screen)?;
        } else {
            create_clipboard_panel(app, true, screen)?;
        }
        paste_session::arm_paste_target(target);
        macos::show(existing.is_none())?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Some(win) = &existing {
            if win.is_visible().map_err(|e| e.to_string())? {
                return hide_panel(win);
            }
        }
        paste_session::arm_paste_target(super::platform::capture_paste_target());
        if existing.is_none() {
            create_clipboard_panel(app, true)?;
        }
        let win = app
            .get_webview_window(PANEL_LABEL)
            .ok_or("clipboard panel unavailable")?;
        apply_panel_geometry_once(app, &win, 0, None)?;
        win.set_always_on_top(true).map_err(|e| e.to_string())?;
        win.show().map_err(|e| e.to_string())?;
        win.set_focus().map_err(|e| e.to_string())?;
    }
    if let Some(runtime) = app.try_state::<Arc<ClipboardRuntime>>() {
        runtime.refresh_capture();
    }
    Ok(())
}

/// 隐藏常驻 WebView，避免每次快捷键冷启动。
pub fn prewarm_clipboard_panel(app: &AppHandle) -> Result<(), String> {
    if app.get_webview_window(PANEL_LABEL).is_some() {
        return Ok(());
    }
    create_clipboard_panel(
        app,
        false,
        #[cfg(target_os = "macos")]
        macos::target_screen(None)?,
    )
}

pub fn prepare_panel_for_paste(app: &AppHandle, collapse: bool, pinned: bool) {
    if collapse && !pinned {
        if let Some(win) = app.get_webview_window(PANEL_LABEL) {
            let hide = move || {
                if let Err(e) = hide_panel(&win) {
                    eprintln!("[clipboard] hide before paste: {e}");
                }
            };
            #[cfg(target_os = "macos")]
            if let Err(e) = app.run_on_main_thread(hide) {
                eprintln!("[clipboard] hide dispatch: {e}");
            }
            #[cfg(not(target_os = "macos"))]
            hide();
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn monitor_at_cursor(app: &AppHandle) -> Result<tauri::Monitor, String> {
    if let Ok(pos) = app.cursor_position() {
        if let Ok(Some(m)) = app.monitor_from_point(pos.x, pos.y) {
            return Ok(m);
        }
    }
    app.primary_monitor()
        .ok()
        .flatten()
        .or_else(|| {
            app.available_monitors()
                .ok()
                .and_then(|v| v.into_iter().next())
        })
        .ok_or_else(|| "no monitor".to_string())
}

#[cfg(not(target_os = "macos"))]
fn screen_logical(m: &tauri::Monitor) -> (f64, f64, f64, f64) {
    let s = m.scale_factor().max(1.0);
    let pos = m.position();
    let size = m.size();
    (
        pos.x as f64 / s,
        pos.y as f64 / s,
        size.width as f64 / s,
        size.height as f64 / s,
    )
}

pub fn panel_chrome_for_app(
    app: &AppHandle,
    query: Option<PanelChromeQuery>,
) -> Result<PanelChrome, String> {
    let mut prefs = preferences(app)?;
    let visible_items = query.as_ref().and_then(|q| q.visible_items).unwrap_or(0);
    // Settings preview is read-only and uses the same layout as the panel.
    if let Some(q) = query {
        prefs.card_size = q.card_size.unwrap_or(prefs.card_size);
        prefs.card_width = q.card_width.unwrap_or(prefs.card_width);
        prefs.card_height = q.card_height.unwrap_or(prefs.card_height);
    }
    #[cfg(not(target_os = "macos"))]
    let (sx, sy, sw, sh) = screen_logical(&monitor_at_cursor(app)?);
    #[cfg(target_os = "macos")]
    let (sx, sy, sw, sh) = macos::panel_screen()?.logical();
    let layout = compute_panel_layout(sx, sy, sw, sh, &prefs, visible_items);
    Ok(PanelChrome {
        columns: layout.columns,
        row_height: layout.row_height,
        panel_rows: prefs.panel_rows,
        visible_rows: layout.visible_rows,
        panel_width: layout.width,
        panel_height: layout.height,
        min_height: layout.min_height,
        max_height: layout.max_height,
    })
}

pub fn sync_panel_geometry_with_items(
    app: &AppHandle,
    visible_items: u32,
    preview_height: Option<u32>,
) -> Result<(), String> {
    if let Some(win) = app.get_webview_window(PANEL_LABEL) {
        if panel_state(&win)?.visible {
            apply_panel_geometry_once(app, &win, visible_items, preview_height)?;
        }
    }
    Ok(())
}

fn apply_panel_geometry_once(
    app: &AppHandle,
    _win: &WebviewWindow,
    visible_items: u32,
    preview_height: Option<u32>,
) -> Result<(), String> {
    let mut prefs = preferences(app)?;
    if let Some(height) = preview_height {
        prefs.panel_height = height;
    }
    #[cfg(target_os = "macos")]
    macos::resize(&prefs, visible_items, macos::panel_screen()?)?;
    #[cfg(not(target_os = "macos"))]
    {
        let win = _win;
        let monitor = if preview_height.is_some() {
            win.current_monitor()
                .map_err(|e| e.to_string())?
                .ok_or("clipboard monitor unavailable")?
        } else {
            monitor_at_cursor(app)?
        };
        let (sx, sy, sw, sh) = screen_logical(&monitor);
        let layout = compute_panel_layout(sx, sy, sw, sh, &prefs, visible_items);
        use tauri::{LogicalPosition, LogicalSize, Position, Size};
        let size = LogicalSize::new(layout.width, layout.height);
        if win.inner_size().map_err(|e| e.to_string())?
            != size.to_physical::<u32>(monitor.scale_factor())
        {
            win.set_size(Size::Logical(size))
                .map_err(|e| e.to_string())?;
        }
        let pos = LogicalPosition::new(layout.x, layout.y);
        if win.outer_position().map_err(|e| e.to_string())?
            != pos.to_physical::<i32>(monitor.scale_factor())
        {
            win.set_position(Position::Logical(pos))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn create_clipboard_panel(
    app: &AppHandle,
    _cold: bool,
    #[cfg(target_os = "macos")] screen: macos::Screen,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let (sx, sy, sw, sh) = screen.logical();
    let prefs = preferences(app)?;
    #[cfg(not(target_os = "macos"))]
    let (sx, sy, sw, sh) = screen_logical(&monitor_at_cursor(app)?);
    let layout = compute_panel_layout(sx, sy, sw, sh, &prefs, 0);
    let url = WebviewUrl::App("clipboard.html".into());
    let builder = WebviewWindowBuilder::new(app, PANEL_LABEL, url)
        .title("")
        .decorations(false)
        .transparent(true)
        .skip_taskbar(true)
        .resizable(false)
        .visible(false)
        .focused(false)
        .inner_size(layout.width, layout.height)
        .position(layout.x, layout.y)
        .background_color(tauri::window::Color(0, 0, 0, 0));
    #[cfg(target_os = "macos")]
    macos::build_panel(app, builder, layout, _cold, screen)?;
    #[cfg(not(target_os = "macos"))]
    {
        builder.build().map_err(|e| e.to_string())?;
        schedule_reclaim(app);
    }
    Ok(())
}

pub fn open_clipboard_settings(app: &AppHandle) -> Result<(), String> {
    release_panel_for_system_ui(app);
    if let Some(win) = app.get_webview_window(SETTINGS_LABEL) {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        return Ok(());
    }
    let url = WebviewUrl::App("index.html".into());
    WebviewWindowBuilder::new(app, SETTINGS_LABEL, url)
        .title("剪贴板设置")
        .inner_size(820.0, 560.0)
        .min_inner_size(680.0, 440.0)
        .build()
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn panel_label() -> &'static str {
    PANEL_LABEL
}

pub fn settings_label() -> &'static str {
    SETTINGS_LABEL
}
