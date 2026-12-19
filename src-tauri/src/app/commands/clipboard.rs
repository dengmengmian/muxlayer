use std::sync::Arc;

use tauri::{AppHandle, State, Webview};

#[cfg(feature = "clipboard-history")]
use crate::clipboard::ClipboardRuntime;
use crate::clipboard::{
    ClipboardSettings, ClipboardSettingsPatch, ClipboardStatus, HistoryPage, HistoryPageQuery,
    PerformRequest, PerformResult, StorageStats,
};
use crate::errors::AppError;

fn assert_clipboard_caller(webview: Webview) -> Result<(), AppError> {
    let label = webview.label();
    if matches!(label, "clipboard" | "clipboard-settings" | "main") {
        return Ok(());
    }
    Err(AppError::new(
        "clipboard_forbidden",
        format!("window '{label}' cannot call clipboard commands"),
    ))
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_status(
    webview: Webview,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<ClipboardStatus, AppError> {
    assert_clipboard_caller(webview)?;
    runtime.status()
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_settings_read(
    webview: Webview,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<ClipboardSettings, AppError> {
    assert_clipboard_caller(webview)?;
    runtime.read_settings()
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_settings_apply(
    webview: Webview,
    patch: ClipboardSettingsPatch,
    app: AppHandle,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<ClipboardSettings, AppError> {
    assert_clipboard_caller(webview)?;
    runtime.apply_settings(patch, &app)
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_history_page(
    webview: Webview,
    query: HistoryPageQuery,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<HistoryPage, AppError> {
    assert_clipboard_caller(webview)?;
    runtime.history_page(query)
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_perform(
    webview: Webview,
    request: PerformRequest,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<PerformResult, AppError> {
    assert_clipboard_caller(webview)?;
    runtime.perform(request)
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_storage_stats(
    webview: Webview,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<StorageStats, AppError> {
    assert_clipboard_caller(webview)?;
    runtime.storage_stats()
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_open_settings(
    webview: Webview,
    app: AppHandle,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<(), AppError> {
    assert_clipboard_caller(webview)?;
    runtime.open_settings(&app)
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_open_panel(
    webview: Webview,
    app: AppHandle,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<(), AppError> {
    assert_clipboard_caller(webview)?;
    runtime.toggle_panel(&app);
    Ok(())
}

#[cfg(not(feature = "clipboard-history"))]
mod disabled {
    use super::*;
    use crate::clipboard::types::{
        ClipboardCapabilities, ClipboardMode, ClipboardStatus, HistoryPage,
    };

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_status(_webview: Webview) -> Result<ClipboardStatus, AppError> {
        Ok(ClipboardStatus {
            mode: ClipboardMode::Off,
            recording_enabled: false,
            failure_reason: None,
            history_revision: "0".into(),
            paused_until: None,
            capabilities: ClipboardCapabilities {
                supported: false,
                platform_reason: Some("clipboard-history feature disabled".into()),
            },
        })
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_settings_read(_webview: Webview) -> Result<ClipboardSettings, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_settings_apply(
        _webview: Webview,
        _patch: ClipboardSettingsPatch,
        _app: AppHandle,
    ) -> Result<ClipboardSettings, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_history_page(
        _webview: Webview,
        _query: HistoryPageQuery,
    ) -> Result<HistoryPage, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_perform(
        _webview: Webview,
        _request: PerformRequest,
    ) -> Result<PerformResult, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_storage_stats(_webview: Webview) -> Result<StorageStats, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_open_settings(_webview: Webview, _app: AppHandle) -> Result<(), AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_open_panel(_webview: Webview, _app: AppHandle) -> Result<(), AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }
}

#[cfg(not(feature = "clipboard-history"))]
pub use disabled::*;
