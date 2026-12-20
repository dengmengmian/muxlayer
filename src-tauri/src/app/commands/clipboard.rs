#[cfg(feature = "clipboard-history")]
use std::sync::Arc;

#[cfg(feature = "clipboard-history")]
use tauri::State;
use tauri::{AppHandle, Webview};

use crate::clipboard::{
    CleanupConfirmRequest, CleanupPreview, CleanupPreviewRequest, ClipboardGroupView,
    ClipboardSettings, ClipboardSettingsPatch, HistoryPageQuery, HistoryPreview,
    HistoryPreviewQuery, MutateRequest, MutateResult, PanelChrome, PerformRequest, PerformResult,
    StorageStats,
};
#[cfg(feature = "clipboard-history")]
use crate::clipboard::{ClipboardRuntime, ClipboardStatus, HistoryPage};
use crate::errors::AppError;

#[cfg(feature = "clipboard-history")]
fn assert_clipboard_caller(webview: Webview, allowed: &[&str]) -> Result<(), AppError> {
    if allowed.contains(&webview.label()) {
        Ok(())
    } else {
        Err(AppError::new(
            "clipboard_forbidden",
            "当前窗口无权执行此操作",
        ))
    }
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_status(
    webview: Webview,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<ClipboardStatus, AppError> {
    assert_clipboard_caller(webview, &["main", "clipboard", "clipboard-settings"])?;
    runtime.status()
}

// The main window can toggle recording without reading or editing other preferences.
#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_set_enabled(
    webview: Webview,
    enabled: bool,
    app: AppHandle,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<bool, AppError> {
    assert_clipboard_caller(webview, &["main"])?;
    let patch = ClipboardSettingsPatch {
        recording_enabled: Some(enabled),
        ..Default::default()
    };
    Ok(runtime.apply_settings(patch, &app)?.recording_enabled)
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_pick_application(webview: Webview) -> Result<Option<String>, AppError> {
    #[cfg(target_os = "windows")]
    let window = webview.window();
    assert_clipboard_caller(webview, &["clipboard-settings"])?;
    #[cfg(target_os = "windows")]
    let picked = crate::clipboard::platform::pick_application(
        window
            .hwnd()
            .map_err(|e| AppError::new("clipboard_picker", e.to_string()))?
            .0 as _,
    );
    #[cfg(not(target_os = "windows"))]
    let picked = crate::clipboard::platform::pick_application();
    picked.map_err(|e| AppError::new("clipboard_picker", e))
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_ignored_app_icons(
    webview: Webview,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<std::collections::HashMap<String, String>, AppError> {
    assert_clipboard_caller(webview, &["clipboard-settings"])?;
    #[cfg(target_os = "macos")]
    {
        Ok(runtime
            .read_settings()?
            .ignored_apps
            .into_iter()
            .filter_map(|name| {
                crate::clipboard::platform::application_icon(&name).map(|icon| (name, icon))
            })
            .collect())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = runtime;
        Ok(std::collections::HashMap::new())
    }
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub async fn clipboard_source_icons(
    webview: Webview,
    names: Vec<String>,
) -> Result<std::collections::HashMap<String, String>, AppError> {
    assert_clipboard_caller(webview, &["clipboard"])?;
    if names.len() > 32 {
        return Err(AppError::new("clipboard_limit", "请求的应用图标过多"));
    }
    #[cfg(target_os = "macos")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            names
                .into_iter()
                .filter_map(|name| {
                    crate::clipboard::platform::application_icon(&name).map(|icon| (name, icon))
                })
                .collect()
        })
        .await
        .map_err(|e| AppError::new("clipboard_icon", e.to_string()))
    }
    #[cfg(not(target_os = "macos"))]
    Ok(std::collections::HashMap::new())
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_settings_read(
    webview: Webview,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<ClipboardSettings, AppError> {
    assert_clipboard_caller(webview, &["clipboard", "clipboard-settings"])?;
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
    assert_clipboard_caller(webview, &["clipboard", "clipboard-settings"])?;
    runtime.apply_settings(patch, &app)
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub async fn clipboard_history_page(
    webview: Webview,
    app: AppHandle,
    query: HistoryPageQuery,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<HistoryPage, AppError> {
    assert_clipboard_caller(webview, &["clipboard"])?;
    runtime.history_page(query, &app).await
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub async fn clipboard_perform(
    webview: Webview,
    request: PerformRequest,
    app: AppHandle,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<PerformResult, AppError> {
    assert_clipboard_caller(webview, &["clipboard"])?;
    runtime.perform(request, &app)
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_storage_stats(
    webview: Webview,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<StorageStats, AppError> {
    assert_clipboard_caller(webview, &["clipboard-settings"])?;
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
    assert_clipboard_caller(webview, &["main", "clipboard", "clipboard-settings"])?;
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
    assert_clipboard_caller(webview, &["main", "clipboard", "clipboard-settings"])?;
    runtime.toggle_panel(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_panel_state(
    webview: Webview,
    window: tauri::WebviewWindow,
) -> Result<crate::clipboard::types::PanelState, AppError> {
    assert_clipboard_caller(webview, &["clipboard"])?;
    crate::clipboard::window::panel_state(&window).map_err(|e| AppError::new("clipboard_window", e))
}

#[tauri::command]
#[specta::specta]
pub fn clipboard_panel_diagnostics(webview: Webview) -> Result<Vec<String>, AppError> {
    #[cfg(all(target_os = "macos", feature = "clipboard-history"))]
    {
        assert_clipboard_caller(webview, &["main", "clipboard", "clipboard-settings"])?;
        Ok(crate::clipboard::window::panel_diagnostics())
    }
    #[cfg(not(all(target_os = "macos", feature = "clipboard-history")))]
    {
        let _ = webview;
        Err(AppError::new(
            "clipboard_unavailable",
            "macOS clipboard panel unavailable",
        ))
    }
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_hide_panel(
    webview: Webview,
    window: tauri::WebviewWindow,
) -> Result<(), AppError> {
    assert_clipboard_caller(webview, &["clipboard"])?;
    crate::clipboard::window::hide_panel(&window).map_err(|e| AppError::new("clipboard_window", e))
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_panel_chrome(
    webview: Webview,
    app: AppHandle,
    query: Option<crate::clipboard::types::PanelChromeQuery>,
) -> Result<PanelChrome, AppError> {
    assert_clipboard_caller(webview, &["clipboard", "clipboard-settings"])?;
    crate::clipboard::window::panel_chrome_for_app(&app, query)
        .map_err(|e| AppError::new("clipboard_layout", e))
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_sync_panel_geometry(
    webview: Webview,
    app: AppHandle,
    visible_items: u32,
    preview_height: Option<u32>,
) -> Result<(), AppError> {
    assert_clipboard_caller(webview, &["clipboard"])?;
    crate::clipboard::window::sync_panel_geometry_with_items(&app, visible_items, preview_height)
        .map_err(|e| AppError::new("clipboard_layout", e))
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub async fn clipboard_history_preview(
    webview: Webview,
    query: HistoryPreviewQuery,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<HistoryPreview, AppError> {
    assert_clipboard_caller(webview, &["clipboard"])?;
    runtime.history_preview(query)
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_groups_list(
    webview: Webview,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<Vec<ClipboardGroupView>, AppError> {
    assert_clipboard_caller(webview, &["clipboard"])?;
    runtime.groups_list()
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_mutate(
    webview: Webview,
    request: MutateRequest,
    app: AppHandle,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<MutateResult, AppError> {
    assert_clipboard_caller(webview, &["clipboard"])?;
    runtime.mutate(request, &app)
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_cleanup_preview(
    webview: Webview,
    request: CleanupPreviewRequest,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<CleanupPreview, AppError> {
    let allowed: &[&str] = if request.include_favorites {
        &["clipboard-settings"]
    } else {
        &["clipboard", "clipboard-settings"]
    };
    assert_clipboard_caller(webview.clone(), allowed)?;
    runtime.cleanup_preview(webview.label(), request)
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_cleanup_confirm(
    webview: Webview,
    request: CleanupConfirmRequest,
    app: AppHandle,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<MutateResult, AppError> {
    assert_clipboard_caller(webview.clone(), &["clipboard", "clipboard-settings"])?;
    runtime.cleanup_confirm(webview.label(), request, &app)
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_request_paste_accessibility(
    webview: Webview,
    app: AppHandle,
) -> Result<bool, AppError> {
    assert_clipboard_caller(webview, &["clipboard", "clipboard-settings"])?;
    crate::clipboard::window::release_panel_for_system_ui(&app);
    #[cfg(target_os = "macos")]
    std::thread::sleep(std::time::Duration::from_millis(120));
    Ok(crate::clipboard::platform::request_paste_accessibility_prompt())
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub fn clipboard_open_accessibility_settings(
    webview: Webview,
    app: AppHandle,
) -> Result<(), AppError> {
    assert_clipboard_caller(webview, &["clipboard", "clipboard-settings"])?;
    crate::clipboard::window::release_panel_for_system_ui(&app);
    #[cfg(target_os = "macos")]
    std::thread::sleep(std::time::Duration::from_millis(120));
    crate::clipboard::platform::open_accessibility_settings();
    Ok(())
}

#[tauri::command]
#[specta::specta]
#[cfg(feature = "clipboard-history")]
pub async fn clipboard_reset_history(
    webview: Webview,
    app: AppHandle,
    runtime: State<'_, Arc<ClipboardRuntime>>,
) -> Result<(), AppError> {
    assert_clipboard_caller(webview, &["clipboard-settings"])?;
    runtime.reset_history(&app)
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
            paste_auto_available: false,
            paste_auto_hint: None,
        })
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_set_enabled(_webview: Webview, _enabled: bool) -> Result<bool, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_pick_application(_webview: Webview) -> Result<Option<String>, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_source_icons(
        _webview: Webview,
        _names: Vec<String>,
    ) -> Result<std::collections::HashMap<String, String>, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_ignored_app_icons(
        _webview: Webview,
    ) -> Result<std::collections::HashMap<String, String>, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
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
        _app: AppHandle,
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

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_panel_state(
        _webview: Webview,
        _window: tauri::WebviewWindow,
    ) -> Result<crate::clipboard::types::PanelState, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_hide_panel(
        _webview: Webview,
        _window: tauri::WebviewWindow,
    ) -> Result<(), AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_panel_chrome(
        _webview: Webview,
        _app: AppHandle,
        _query: Option<crate::clipboard::types::PanelChromeQuery>,
    ) -> Result<PanelChrome, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_sync_panel_geometry(
        _webview: Webview,
        _app: AppHandle,
        _visible_items: u32,
        _preview_height: Option<u32>,
    ) -> Result<(), AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_history_preview(
        _webview: Webview,
        _query: HistoryPreviewQuery,
    ) -> Result<HistoryPreview, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_groups_list(_webview: Webview) -> Result<Vec<ClipboardGroupView>, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_mutate(
        _webview: Webview,
        _request: MutateRequest,
        _app: AppHandle,
    ) -> Result<MutateResult, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_cleanup_preview(
        _webview: Webview,
        _request: CleanupPreviewRequest,
    ) -> Result<CleanupPreview, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_cleanup_confirm(
        _webview: Webview,
        _request: CleanupConfirmRequest,
        _app: AppHandle,
    ) -> Result<MutateResult, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_request_paste_accessibility(
        _webview: Webview,
        _app: AppHandle,
    ) -> Result<bool, AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_open_accessibility_settings(
        _webview: Webview,
        _app: AppHandle,
    ) -> Result<(), AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }

    #[tauri::command]
    #[specta::specta]
    pub fn clipboard_reset_history(_webview: Webview, _app: AppHandle) -> Result<(), AppError> {
        Err(AppError::new(
            "clipboard_disabled",
            "clipboard module disabled",
        ))
    }
}

#[cfg(not(feature = "clipboard-history"))]
pub use disabled::*;
