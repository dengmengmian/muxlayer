use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

const PANEL_LABEL: &str = "clipboard";
const SETTINGS_LABEL: &str = "clipboard-settings";

pub fn toggle_clipboard_panel(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(PANEL_LABEL) {
        if win.is_visible().unwrap_or(false) {
            let _ = win.hide();
            schedule_destroy(app, PANEL_LABEL);
            return;
        }
        let _ = win.show();
        let _ = win.set_focus();
        return;
    }
    let _ = open_clipboard_panel(app);
}

pub fn open_clipboard_panel(app: &AppHandle) -> Result<(), String> {
    let url = WebviewUrl::App("index.html".into());
    let win = WebviewWindowBuilder::new(app, PANEL_LABEL, url)
        .title("MuxLayer Clipboard")
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .build()
        .map_err(|e| e.to_string())?;
    let _ = win.show();
    let _ = win.set_focus();
    Ok(())
}

pub fn open_clipboard_settings(app: &AppHandle) -> Result<(), String> {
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

fn schedule_destroy(app: &AppHandle, label: &str) {
    let app = app.clone();
    let label = label.to_string();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        if let Some(win) = app.get_webview_window(&label) {
            if !win.is_visible().unwrap_or(true) {
                let _ = win.close();
            }
        }
    });
}

pub fn panel_label() -> &'static str {
    PANEL_LABEL
}

pub fn settings_label() -> &'static str {
    SETTINGS_LABEL
}
