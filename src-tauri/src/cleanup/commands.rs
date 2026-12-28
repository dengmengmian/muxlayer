//! Tauri commands for Cleanup Center. Complex payloads cross IPC as JSON
//! strings (same convention as Network Center) so the Rust/core models stay
//! the single source of truth; the frontend types live in
//! `src/types/cleanup.ts` and are parsed in `src/lib/cleanupApi.ts`.

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, State};

use crate::errors::AppError;

use super::manager::{
    CleanupManager, CleanupSettingsInput, ExecutionResultView, RefreshScope, ScanStatusView,
};

type Manager<'a> = State<'a, Arc<CleanupManager>>;

fn to_json<T: Serialize>(value: &T) -> Result<String, AppError> {
    serde_json::to_string(value).map_err(|e| AppError::internal(format!("序列化失败：{e}")))
}

async fn blocking<T, F>(f: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::internal(format!("后台任务失败：{e}")))?
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_dev_roots_get(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let roots = manager.dev_roots_get()?;
        to_json(&roots)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_dev_roots_set(
    roots: Vec<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let effective = manager.dev_roots_set(roots)?;
        to_json(&effective)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_settings_get(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = manager.settings_get()?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_settings_set(
    input_json: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let input: CleanupSettingsInput = serde_json::from_str(&input_json)
        .map_err(|_| AppError::new("INVALID_INPUT", "设置参数无效"))?;
    let manager = manager.inner().clone();
    blocking(move || {
        let view = manager.settings_set(input)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_protections_list(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = manager.protections_list()?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_protections_add(
    kind: String,
    value: String,
    note: Option<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let rule = manager.protections_add(&kind, &value, note.as_deref())?;
        to_json(&rule)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_protections_remove(
    id: String,
    manager: Manager<'_>,
) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        manager.protections_remove(&id)?;
        Ok(true)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scan_start(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let scan_id = manager.start_scan()?;
        to_json(&serde_json::json!({ "scanId": scan_id }))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scan_cancel(
    scan_id: Option<String>,
    manager: Manager<'_>,
) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || manager.cancel_scan(scan_id.as_deref())).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scan_status(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let status: Option<ScanStatusView> = manager.scan_status()?;
        to_json(&status)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scan_result(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || manager.scan_result_json()).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scan_partial(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || manager.scan_partial_json()).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_refresh_project(
    project_id: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || manager.refresh_json(RefreshScope::Project(project_id))).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_refresh_repo(
    repo_root: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || manager.refresh_json(RefreshScope::Repository(repo_root))).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_refresh_root(root: String, manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || manager.refresh_json(RefreshScope::Root(root))).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_refresh_global(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || manager.refresh_json(RefreshScope::GlobalCaches)).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_rust_probe(
    project_id: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || manager.rust_probe_json(&project_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_plan_create(
    selected_ids: Vec<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = manager.create_plan(selected_ids)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_plan_execute(
    plan_id: String,
    confirm_token: String,
    manager: Manager<'_>,
) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || manager.begin_execute(&plan_id, &confirm_token)).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_plan_cancel(plan_id: String, manager: Manager<'_>) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || manager.cancel_plan(&plan_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_plan_result(
    plan_id: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view: Option<ExecutionResultView> = manager.plan_result(&plan_id)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_history_list(
    limit: Option<u32>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let list = manager.history_list(limit)?;
        to_json(&list)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_history_get(id: String, manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let detail = manager.history_get(&id)?;
        to_json(&detail)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_pick_folder(app: AppHandle) -> Result<String, AppError> {
    let picked = crate::cleanup::platform::pick_folder(&app).await?;
    to_json(&picked)
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_reveal_in_finder(
    path: String,
    manager: Manager<'_>,
) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || manager.reveal_in_finder(&path)).await
}
