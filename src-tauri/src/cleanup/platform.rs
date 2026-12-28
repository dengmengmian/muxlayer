//! Minimal macOS platform helpers for Cleanup Center.
//!
//! Directory picker: main-thread `NSOpenPanel` (directory only, single pick)
//! using existing objc2 bindings — no new plugin permissions, no unsafe code,
//! no network. Reveal: `/usr/bin/open -R` without a shell.

use crate::errors::AppError;

#[cfg(target_os = "macos")]
pub async fn pick_folder(app: &tauri::AppHandle) -> Result<Option<String>, AppError> {
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<Option<String>, String>>();
    app.run_on_main_thread(move || {
        let result = pick_folder_on_main_thread();
        let _ = tx.send(result);
    })
    .map_err(|e| AppError::internal(format!("无法打开目录选择器：{e}")))?;
    match rx.await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(message)) => Err(AppError::new("INVALID_INPUT", message)),
        Err(_) => Err(AppError::internal("目录选择器未返回结果")),
    }
}

#[cfg(target_os = "macos")]
fn pick_folder_on_main_thread() -> Result<Option<String>, String> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    let mtm = MainThreadMarker::new().ok_or_else(|| "请在主线程选择目录".to_string())?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    panel.setTreatsFilePackagesAsDirectories(false);
    if panel.runModal() != NSModalResponseOK {
        return Ok(None);
    }
    let path = panel
        .URL()
        .and_then(|url| url.path())
        .map(|path| path.to_string());
    Ok(path)
}

#[cfg(not(target_os = "macos"))]
pub async fn pick_folder(_app: &tauri::AppHandle) -> Result<Option<String>, AppError> {
    Err(AppError::new(
        "INVALID_INPUT",
        "当前平台尚未实现原生目录选择器，请在设置中使用路径文本添加",
    ))
}

#[cfg(target_os = "macos")]
pub fn reveal_in_finder(path: &std::path::Path) -> Result<(), AppError> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .status()
        .map_err(|e| AppError::internal(format!("无法打开访达：{e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(AppError::internal("访达未能定位该路径"))
    }
}

#[cfg(not(target_os = "macos"))]
pub fn reveal_in_finder(_path: &std::path::Path) -> Result<(), AppError> {
    Err(AppError::new("INVALID_INPUT", "当前平台尚未实现访达定位"))
}
