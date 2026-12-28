use serde::{Deserialize, Serialize};
#[cfg(feature = "screenshot")]
use std::path::Path;

#[derive(Clone, Debug, Deserialize, Serialize, specta::Type, PartialEq, Eq)]
#[serde(default)]
pub struct ScreenshotSettings {
    pub enabled: bool,
    pub shortcut: String,
    pub smart_window: bool,
    pub magnifier: bool,
    pub dimensions: bool,
    pub cursor: bool,
    pub remember_style: bool,
    pub copy_on_save: bool,
    pub directory: String,
    pub format: String,
}

impl Default for ScreenshotSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            shortcut: if cfg!(target_os = "macos") {
                "Control+Command+A"
            } else {
                "Control+Alt+A"
            }
            .into(),
            smart_window: true,
            magnifier: true,
            dimensions: true,
            cursor: false,
            remember_style: true,
            copy_on_save: true,
            directory: String::new(),
            format: "png".into(),
        }
    }
}

#[derive(Clone, Serialize, specta::Type)]
pub struct ScreenshotStatus {
    settings: ScreenshotSettings,
    platform: String,
    authorized: Option<bool>,
    shortcut_supported: bool,
    error: Option<String>,
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotAction {
    Start,
    Permission,
    Folder,
}

#[cfg(feature = "screenshot")]
mod runtime;
#[cfg(feature = "screenshot")]
pub use runtime::{enabled, setup, trigger};

#[cfg(feature = "screenshot")]
fn validate(next: &ScreenshotSettings) -> Result<(), String> {
    use tauri_plugin_global_shortcut::Shortcut;
    if !next
        .shortcut
        .split('+')
        .any(|k| matches!(k, "Control" | "Command" | "Alt"))
        || next.shortcut.parse::<Shortcut>().is_err()
    {
        return Err("请使用包含 Control、Command 或 Alt 的组合键".into());
    }
    if !matches!(next.format.as_str(), "png" | "jpg") {
        return Err("不支持的图片格式".into());
    }
    if !next.directory.is_empty()
        && !(Path::new(&next.directory).is_absolute()
            && (!next.enabled || Path::new(&next.directory).is_dir()))
    {
        return Err("请选择有效的保存目录".into());
    }
    Ok(())
}
#[cfg(feature = "screenshot")]
fn read(path: &Path) -> Result<ScreenshotSettings, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ScreenshotSettings::default()),
        Err(e) => Err(e.to_string()),
    }
}

use crate::errors::AppError;
use tauri::{AppHandle, Webview};

fn check_caller(view: Webview) -> Result<(), AppError> {
    if view.label() != "main" {
        return Err(AppError::new("screenshot_forbidden", "仅主窗口可操作截图"));
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn screenshot_settings(
    webview: Webview,
    app: AppHandle,
    update: Option<ScreenshotSettings>,
) -> Result<ScreenshotStatus, AppError> {
    check_caller(webview)?;
    #[cfg(feature = "screenshot")]
    return runtime::settings(&app, update).map_err(|e| AppError::new("screenshot_settings", e));
    #[cfg(not(feature = "screenshot"))]
    {
        let _ = (app, update);
        Err(AppError::new("screenshot_off", "截图模块未编译"))
    }
}

#[tauri::command]
#[specta::specta]
pub fn screenshot_action(
    webview: Webview,
    app: AppHandle,
    action: ScreenshotAction,
) -> Result<Option<String>, AppError> {
    check_caller(webview)?;
    #[cfg(feature = "screenshot")]
    return runtime::action(&app, action).map_err(|e| AppError::new("screenshot", e));
    #[cfg(not(feature = "screenshot"))]
    {
        let _ = (app, action);
        Err(AppError::new("screenshot_off", "截图模块未编译"))
    }
}

#[cfg(all(test, feature = "screenshot"))]
mod tests;
