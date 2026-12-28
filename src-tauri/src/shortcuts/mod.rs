use crate::errors::AppError;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Webview};

#[cfg(any(feature = "screenshot", feature = "clipboard-history"))]
mod runtime;
#[cfg(feature = "screenshot")]
pub use runtime::parse_shortcut;
#[cfg(any(feature = "screenshot", feature = "clipboard-history"))]
pub use runtime::{check_inactive, end_recording, replace, Target};

fn check_caller(view: &Webview) -> Result<(), AppError> {
    match view.label() {
        "main" if cfg!(feature = "screenshot") => Ok(()),
        "clipboard-settings" if cfg!(feature = "clipboard-history") => Ok(()),
        _ => Err(AppError::new(
            "shortcut_forbidden",
            "仅设置窗口可录入快捷键",
        )),
    }
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutAction {
    RecordingPermission,
    EndRecording,
}

#[tauri::command]
#[specta::specta]
pub fn shortcut_action(webview: Webview, action: ShortcutAction) -> Result<(), AppError> {
    check_caller(&webview)?;
    #[cfg(any(feature = "screenshot", feature = "clipboard-history"))]
    return runtime::action(webview.label(), action).map_err(|e| AppError::new("shortcut", e));
    #[cfg(not(any(feature = "screenshot", feature = "clipboard-history")))]
    {
        let _ = action;
        Err(AppError::new("shortcut_off", "快捷键模块未编译"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutEvidence {
    Registered,
    System,
    Configured,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub struct ShortcutConflict {
    owner: Option<String>,
    evidence: ShortcutEvidence,
}

// Synchronous command: the OS recorder belongs to the focused window's UI thread.
#[tauri::command]
#[specta::specta]
pub fn shortcut_record(
    webview: Webview,
    on_shortcut: tauri::ipc::Channel<String>,
) -> Result<bool, AppError> {
    check_caller(&webview)?;
    #[cfg(any(feature = "screenshot", feature = "clipboard-history"))]
    return runtime::record(&webview, on_shortcut).map_err(|e| AppError::new("shortcut_record", e));
    #[cfg(not(any(feature = "screenshot", feature = "clipboard-history")))]
    {
        let _ = on_shortcut;
        Err(AppError::new("shortcut_off", "快捷键模块未编译"))
    }
}

#[tauri::command]
#[specta::specta]
pub async fn shortcut_check(
    webview: Webview,
    app: AppHandle,
    combination: String,
) -> Result<Option<ShortcutConflict>, AppError> {
    check_caller(&webview)?;
    #[cfg(any(feature = "screenshot", feature = "clipboard-history"))]
    return runtime::shortcut(&app, webview.label().to_owned(), &combination)
        .await
        .map_err(|e| AppError::new("shortcut_check", e));
    #[cfg(not(any(feature = "screenshot", feature = "clipboard-history")))]
    {
        let _ = (app, combination);
        Err(AppError::new("shortcut_off", "快捷键模块未编译"))
    }
}
