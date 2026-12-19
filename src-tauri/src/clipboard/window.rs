use tauri::{AppHandle, Manager, Position, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use super::layout::compute_panel_layout;
use super::paste_session;
use super::types::{PanelChrome, PanelChromeQuery};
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
        win.destroy().map_err(|e| e.to_string())?;
    }
    Ok(())
}

// A single cancellable timer bounds the lifetime of the hidden WebView.
pub fn schedule_reclaim(app: &AppHandle) {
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
                    if matches!(win.is_visible(), Ok(false)) {
                        paste_session::clear_armed_target();
                        if let Err(e) = win.destroy() {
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

#[cfg(target_os = "macos")]
fn raise_panel(win: &WebviewWindow) -> Result<(), String> {
    // Tao queues set_always_on_top on the main thread and would reset our level
    // to NSFloatingWindowLevel after this call. Use only AppKit on macOS.
    let ptr = win.ns_window().map_err(|e| e.to_string())?;
    // Called on the main thread with a live window, before showing it.
    let ns = unsafe { ptr.cast::<objc2_app_kit::NSWindow>().as_ref() }
        .ok_or("clipboard NSWindow unavailable")?;
    ns.setHidesOnDeactivate(false);
    ns.setLevel(objc2_app_kit::NSStatusWindowLevel);
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn raise_panel(win: &WebviewWindow) -> Result<(), String> {
    win.set_always_on_top(true).map_err(|e| e.to_string())
}

/// 非固定面板：失焦或点击其它应用时收起（ui.md）。
pub fn hide_panel_if_not_pinned(app: &AppHandle) -> Result<(), String> {
    let settings = preferences(app)?;
    if !settings.recording_enabled {
        return Ok(());
    }
    schedule_reclaim(app);
    if !settings.pinned_panel {
        if let Some(win) = app.get_webview_window(PANEL_LABEL) {
            let _ = win.hide();
        }
    }
    Ok(())
}

/// 系统授权弹窗 / 系统设置页需要用户操作：先取消置顶并隐藏，且勿立刻再 show。
pub fn release_panel_for_system_ui(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(PANEL_LABEL) {
        schedule_reclaim(app);
        #[cfg(not(target_os = "macos"))]
        let _ = win.set_always_on_top(false);
        let _ = win.hide();
    }
}

fn toggle_clipboard_panel_on_main(app: &AppHandle) -> Result<(), String> {
    if !preferences(app)?.recording_enabled {
        return open_clipboard_settings(app);
    }
    if let Some(win) = app.get_webview_window(PANEL_LABEL) {
        if win.is_visible().map_err(|e| e.to_string())? {
            schedule_reclaim(app);
            return win.hide().map_err(|e| e.to_string());
        }
    }
    paste_session::arm_paste_target();
    prewarm_clipboard_panel(app)?;
    let win = app
        .get_webview_window(PANEL_LABEL)
        .ok_or("clipboard panel unavailable")?;
    apply_panel_geometry_once(app, &win, 0, None)?;
    raise_panel(&win)?;
    win.show().map_err(|e| e.to_string())?;
    win.set_focus().map_err(|e| e.to_string())?;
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
    open_clipboard_panel_hidden(app)
}

pub fn prepare_panel_for_paste(app: &AppHandle, collapse: bool, pinned: bool) {
    if collapse && !pinned {
        if let Some(win) = app.get_webview_window(PANEL_LABEL) {
            let _ = win.hide();
        }
    }
}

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
    let (sx, sy, sw, sh) = screen_logical(&monitor_at_cursor(app)?);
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
        if win.is_visible().map_err(|e| e.to_string())? {
            apply_panel_geometry_once(app, &win, visible_items, preview_height)?;
        }
    }
    Ok(())
}

fn apply_panel_geometry_once(
    app: &AppHandle,
    win: &WebviewWindow,
    visible_items: u32,
    preview_height: Option<u32>,
) -> Result<super::layout::PanelLayout, String> {
    let mut prefs = preferences(app)?;
    let monitor = if let Some(height) = preview_height {
        prefs.panel_height = height;
        win.current_monitor()
            .map_err(|e| e.to_string())?
            .ok_or("clipboard monitor unavailable")?
    } else {
        monitor_at_cursor(app)?
    };
    let (sx, sy, sw, sh) = screen_logical(&monitor);
    let layout = compute_panel_layout(sx, sy, sw, sh, &prefs, visible_items);
    // AppKit uses a bottom-left origin. Change only the height in a single
    // frame transaction so the bottom edge never moves during a drag.
    #[cfg(target_os = "macos")]
    if preview_height.is_some() {
        let _main =
            objc2::MainThreadMarker::new().ok_or("clipboard resize requires main thread")?;
        let ptr = win.ns_window().map_err(|e| e.to_string())?;
        // Synchronous panel command on the main thread, with a live NSWindow.
        let ns = unsafe { ptr.cast::<objc2_app_kit::NSWindow>().as_ref() }
            .ok_or("clipboard NSWindow unavailable")?;
        let mut frame = ns.frame();
        if frame.size.height != layout.height {
            frame.size.height = layout.height;
            ns.setFrame_display(frame, true);
        }
        return Ok(layout);
    }
    use tauri::{LogicalPosition, LogicalSize, Size};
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
    Ok(layout)
}

pub fn open_clipboard_panel_hidden(app: &AppHandle) -> Result<(), String> {
    let prefs = preferences(app)?;
    let (sx, sy, sw, sh) = screen_logical(&monitor_at_cursor(app)?);
    let layout = compute_panel_layout(sx, sy, sw, sh, &prefs, 0);
    let url = WebviewUrl::App("index.html".into());
    let builder = WebviewWindowBuilder::new(app, PANEL_LABEL, url)
        // The base stylesheet can paint an opaque body before the JS bundle runs.
        .initialization_script(
            r#"(() => {
              const markPanel = () => document.documentElement.classList.add("clipboard-panel-window");
              if (document.documentElement) return markPanel();
              const observer = new MutationObserver(() => {
                if (!document.documentElement) return;
                observer.disconnect();
                markPanel();
              });
              observer.observe(document, { childList: true });
            })()"#,
        )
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
    let builder = builder.accept_first_mouse(true);
    builder.build().map_err(|e| e.to_string())?;
    schedule_reclaim(app);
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
