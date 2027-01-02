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
        crate::cleanup::unified::ensure_monitor_started(&manager);
        let resolved = crate::cleanup::unified::prepare_shared_inventory(
            &manager, None, None, None,
        )?;
        let scan_id = manager.start_scan_with_resolved(Some(&resolved))?;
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

// ===========================================================================
// R3–Final commands: applications, smart cleanup, disk, large files,
// duplicates, startup diagnostics, quarantine/file plans and overview.
// ===========================================================================

#[tauri::command]
#[specta::specta]
pub async fn cleanup_apps_refresh(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::apps_api::refresh_apps(&manager)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_apps_refresh_light(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::apps_api::refresh_apps_light(&manager)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_apps_enrich(
    app_ids: Vec<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::apps_api::enrich_apps(&manager, app_ids)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_apps_view(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::apps_api::apps_view(&manager.shared)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_apps_associations(
    app_id: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::apps_api::scan_app_associations(&manager, &app_id)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_apps_plan_create(
    input_json: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let req: crate::cleanup::apps_api::AppPlanRequest = serde_json::from_str(&input_json)
        .map_err(|_| AppError::new("INVALID_INPUT", "应用清理参数无效"))?;
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::apps_api::create_app_plan(&manager, req)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_leftovers_scan(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::apps_api::scan_leftovers_view(&manager)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_leftovers_plan_create(
    item_ids: Vec<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::apps_api::create_leftovers_plan(&manager, item_ids)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_app_icon(path: String) -> Result<Option<String>, AppError> {
    blocking(move || {
        Ok(crate::cleanup::platform::app_icon_data_url(
            std::path::Path::new(&path),
        ))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_smart_scan_start(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        crate::cleanup::unified::ensure_monitor_started(&manager);
        let resolved = crate::cleanup::unified::prepare_shared_inventory(
            &manager, None, None, None,
        )?;
        let view = crate::cleanup::smart_api::start_smart_scan_scoped(&manager, Some(resolved))?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_smart_scan_status(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::smart_api::smart_status(&manager.shared)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_smart_scan_cancel(manager: Manager<'_>) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || crate::cleanup::smart_api::cancel_smart_scan(&manager.shared)).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_smart_view(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::smart_api::smart_view(&manager.shared)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_smart_plan_create(
    item_ids: Vec<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::smart_api::create_smart_plan(&manager, item_ids)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_smart_trash_info(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let info = crate::cleanup::smart_api::smart_trash_info(&manager.shared);
        to_json(&info)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_trash_purge(confirm: bool, manager: Manager<'_>) -> Result<String, AppError> {
    if !confirm {
        return Err(AppError::new(
            "INVALID_INPUT",
            "清空废纸篓会永久删除内容且不可恢复，需要明确确认",
        ));
    }
    let manager = manager.inner().clone();
    blocking(move || {
        let res = crate::cleanup::fileplans::purge_trash_explicit(&manager)?;
        to_json(&res)
    })
    .await
}

/// Single-module legacy commands use the same resolved scope service as the
/// coordinator. Explicit roots are folded into a ScanScope; an empty root
/// list keeps the saved unified scope.
fn normalize_module_scope(scope_json: Option<String>, roots: &[String]) -> Option<String> {
    if scope_json.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false) {
        return scope_json;
    }
    let cleaned: Vec<String> = roots
        .iter()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let scope = if cleaned.len() == 1 && cleaned[0] == "/" {
        muxlayer_cleanup::scope::ScanScope::entire_mac()
    } else {
        muxlayer_cleanup::scope::ScanScope::directories(cleaned)
    };
    serde_json::to_string(&scope).ok()
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_disk_state(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let state = crate::cleanup::diskj::disk_state(&manager.shared)?;
        to_json(&state)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_disk_scan_start(
    root: Option<String>,
    scope_json: Option<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        crate::cleanup::unified::ensure_monitor_started(&manager);
        crate::cleanup::unified::prepare_shared_inventory(
            &manager,
            scope_json,
            root,
            None,
        )?;
        let state = crate::cleanup::diskj::disk_state(&manager.shared)?;
        to_json(&state.job)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_disk_scan_cancel(manager: Manager<'_>) -> Result<bool, AppError> {
    crate::cleanup::diskj::cancel_disk_scan(&manager.shared)
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_disk_node(
    node_id: Option<u32>,
    offset: u32,
    limit: u32,
    sort: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let res = crate::cleanup::diskj::disk_node(
            &manager.shared,
            node_id.map(|n| n as usize),
            offset as usize,
            limit as usize,
            &sort,
        )?;
        to_json(&res)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_disk_refresh(
    node_id: u32,
    sort: Option<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    let sort = sort.unwrap_or_else(|| "size".to_string());
    blocking(move || {
        let res = crate::cleanup::diskj::refresh_node(&manager, node_id as usize, &sort)?;
        to_json(&res)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_disk_refresh_cancel(manager: Manager<'_>) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || crate::cleanup::diskj::cancel_disk_refresh(&manager.shared)).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_large_scan_start(
    roots: Vec<String>,
    min_size_mb: Option<u32>,
    scope_json: Option<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        crate::cleanup::unified::ensure_monitor_started(&manager);
        let effective_scope = normalize_module_scope(scope_json, &roots);
        let min_bytes = min_size_mb.map(|mb| u64::from(mb) * 1024 * 1024);
        crate::cleanup::unified::prepare_shared_inventory(
            &manager,
            effective_scope.clone(),
            None,
            min_bytes,
        )?;
        let job = crate::cleanup::largej::start_large_scan_from_inventory(
            &manager,
            min_size_mb,
            effective_scope,
        )?;
        to_json(&job)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_large_status(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let job = crate::cleanup::largej::large_status(&manager.shared)?;
        to_json(&job)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_large_cancel(manager: Manager<'_>) -> Result<bool, AppError> {
    crate::cleanup::largej::cancel_large_scan(&manager.shared)
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_large_view(
    query_json: Option<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::largej::large_view(&manager.shared, query_json)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_large_plan_create(
    item_ids: Vec<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::largej::create_large_plan(&manager, item_ids)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_large_add_exclusion(
    path: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let rule = crate::cleanup::largej::add_path_protection(&manager, &path, "大文件排除规则")?;
        to_json(&rule)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_dupes_scan_start(
    roots: Vec<String>,
    min_size_mb: Option<u32>,
    scope_json: Option<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        crate::cleanup::unified::ensure_monitor_started(&manager);
        let effective_scope = normalize_module_scope(scope_json, &roots);
        let min_bytes = min_size_mb.map(|mb| u64::from(mb) * 1024 * 1024);
        crate::cleanup::unified::prepare_shared_inventory(
            &manager,
            effective_scope.clone(),
            None,
            min_bytes,
        )?;
        let job = crate::cleanup::dupesj::start_dupes_scan_from_inventory(
            &manager,
            min_size_mb,
            effective_scope,
        )?;
        to_json(&job)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_dupes_status(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let job = crate::cleanup::dupesj::dupes_status(&manager.shared)?;
        to_json(&job)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_dupes_cancel(manager: Manager<'_>) -> Result<bool, AppError> {
    crate::cleanup::dupesj::cancel_dupes_scan(&manager.shared)
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_dupes_view(
    offset: u32,
    limit: u32,
    query: Option<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::dupesj::dupes_view(
            &manager.shared,
            offset as usize,
            limit as usize,
            query,
        )?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_dupes_plan_create(
    removals_json: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let removals: Vec<crate::cleanup::dupesj::DupRemovalRequest> =
        serde_json::from_str(&removals_json)
            .map_err(|_| AppError::new("INVALID_INPUT", "重复文件清理参数无效"))?;
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::dupesj::create_dupes_plan(&manager, removals)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_file_plan_execute(
    plan_id: String,
    confirm_token: String,
    manager: Manager<'_>,
) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        crate::cleanup::fileplans::begin_file_plan_execute(&manager, &plan_id, &confirm_token)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_file_plan_cancel(
    plan_id: String,
    manager: Manager<'_>,
) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || crate::cleanup::fileplans::cancel_file_plan(&manager.shared, &plan_id)).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_file_plan_result(
    plan_id: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let res = crate::cleanup::fileplans::file_plan_result(&manager.shared, &plan_id)?;
        to_json(&res)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_quarantine_list(
    manager: Manager<'_>,
    offset: Option<u32>,
    limit: Option<u32>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    let offset = offset.unwrap_or(0);
    let limit = limit.unwrap_or(200);
    blocking(move || {
        manager.retry_recovery_if_pending();
        let view = crate::cleanup::fileplans::list_quarantine(&manager.shared, offset, limit)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_quarantine_restore(
    entry_id: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        manager.retry_recovery_if_pending();
        let view = crate::cleanup::fileplans::restore_entry(&manager, &entry_id)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_quarantine_purge_create(
    entry_ids: Vec<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        manager.retry_recovery_if_pending();
        let view = crate::cleanup::fileplans::create_purge_plan(&manager.shared, entry_ids)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_startup_scan(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::startupj::startup_scan(&manager)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_startup_last(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::startupj::startup_last(&manager.shared)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_startup_open_login_items() -> Result<bool, AppError> {
    blocking(move || {
        crate::cleanup::startupj::open_login_items_settings()?;
        Ok(true)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_startup_capabilities(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let _ = &manager;
        to_json(&crate::cleanup::startupj::startup_capabilities())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_overview(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        manager.retry_recovery_if_pending();
        let view = crate::cleanup::overview::overview(&manager)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_open_path(path: String) -> Result<bool, AppError> {
    blocking(move || {
        crate::cleanup::platform::open_path(std::path::Path::new(&path))?;
        Ok(true)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_quicklook(path: String) -> Result<bool, AppError> {
    blocking(move || {
        crate::cleanup::platform::quicklook_preview(std::path::Path::new(&path))?;
        Ok(true)
    })
    .await
}

// ===========================================================================
// R7 unified ScanScope, shared snapshot status & incremental refresh
// ===========================================================================

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scope_volumes() -> Result<String, AppError> {
    blocking(move || to_json(&crate::cleanup::scope_api::volumes())).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scope_get(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::scope_api::scope_get(&manager.shared)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scope_set(
    scope_json: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::scope_api::scope_set(&manager, &scope_json)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scope_resolve(
    scope_json: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::scope_api::scope_resolve(&manager.shared, &scope_json)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scope_snapshot_status(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::scope_api::snapshot_status(&manager.shared);
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scope_incremental_refresh(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::scope_api::incremental_refresh_scope(&manager)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_scope_incremental_refresh_cancel(manager: Manager<'_>) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || Ok(crate::cleanup::scope_api::cancel_incremental_refresh(&manager.shared))).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_open_full_disk_access_settings() -> Result<bool, AppError> {
    blocking(crate::cleanup::platform::open_full_disk_access_settings).await
}

// ===========================================================================
// R9 Batch A: unified scan coordinator + persistent index queries.
// ===========================================================================

#[tauri::command]
#[specta::specta]
pub async fn cleanup_unified_scan_start(
    scope_json: Option<String>,
    force_full: Option<bool>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        crate::cleanup::unified::ensure_monitor_started(&manager);
        let status = crate::cleanup::unified::start_unified_scan(
            manager,
            scope_json,
            force_full.unwrap_or(false),
        )?;
        to_json(&status)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_unified_scan_status(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let status = crate::cleanup::unified::unified_status(&manager.shared);
        to_json(&status)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_unified_scan_cancel(manager: Manager<'_>) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || Ok(crate::cleanup::unified::cancel_unified_scan(&manager.shared))).await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_global_candidates_view(
    selected_ids_json: Option<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let selection: Option<Vec<String>> = match selected_ids_json.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(
            serde_json::from_str(raw)
                .map_err(|_| AppError::new("INVALID_INPUT", "候选选择参数无效"))?,
        ),
        _ => None,
    };
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::global_candidates::global_candidates_view(
            &manager.shared,
            &manager,
            selection,
        )?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_global_selection_set(
    selected_ids_json: String,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let selection: Vec<String> = serde_json::from_str(&selected_ids_json)
        .map_err(|_| AppError::new("INVALID_INPUT", "候选选择参数无效"))?;
    let manager = manager.inner().clone();
    blocking(move || {
        let view = crate::cleanup::global_candidates::global_candidates_view(
            &manager.shared,
            &manager,
            Some(selection),
        )?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_global_plan_create(
    selected_ids_json: Option<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let selected: Vec<String> = match selected_ids_json.as_deref() {
            Some(raw) if !raw.trim().is_empty() => serde_json::from_str(raw)
                .map_err(|_| AppError::new("INVALID_INPUT", "候选选择参数无效"))?,
            _ => manager
                .shared
                .global_selection
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default(),
        };
        let view = crate::cleanup::global_candidates::create_global_plan(&manager, selected)?;
        to_json(&view)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_index_status(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let value = crate::cleanup::unified::index_status(&manager.shared)?;
        to_json(&value)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_index_summary(manager: Manager<'_>) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let summary = crate::cleanup::unified::index_summary(&manager.shared)?;
        to_json(&summary)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_index_children(
    scope_fingerprint: Option<String>,
    path: Option<String>,
    dir_id: Option<i64>,
    offset: Option<u32>,
    limit: Option<u32>,
    sort: Option<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let page = crate::cleanup::unified::index_children(
            &manager.shared,
            scope_fingerprint,
            path,
            dir_id,
            offset.unwrap_or(0),
            limit.unwrap_or(100),
            sort.unwrap_or_else(|| "size".to_string()),
        )?;
        to_json(&page)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_index_files(
    scope_fingerprint: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
    min_bytes: Option<u64>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let page = crate::cleanup::unified::index_files(
            &manager.shared,
            scope_fingerprint,
            offset.unwrap_or(0),
            limit.unwrap_or(100),
            min_bytes.unwrap_or(0),
        )?;
        to_json(&page)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_index_top(
    scope_fingerprint: Option<String>,
    kind: String,
    limit: Option<u32>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let value = crate::cleanup::unified::index_top(
            &manager.shared,
            scope_fingerprint,
            &kind,
            limit.unwrap_or(100),
        )?;
        to_json(&value)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_index_lookup(
    scope_fingerprint: Option<String>,
    identity_hi: Option<u64>,
    identity_lo: u64,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let value = crate::cleanup::unified::index_lookup(
            &manager.shared,
            scope_fingerprint,
            identity_hi.unwrap_or(0),
            identity_lo,
        )?;
        to_json(&value)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_index_refresh(
    scope_json: Option<String>,
    manager: Manager<'_>,
) -> Result<String, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        let info = crate::cleanup::unified::explicit_refresh_with_monitor(&manager, scope_json)?;
        to_json(&info)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn cleanup_index_reset(manager: Manager<'_>) -> Result<bool, AppError> {
    let manager = manager.inner().clone();
    blocking(move || {
        crate::cleanup::unified::reset_index(&manager.shared)?;
        Ok(true)
    })
    .await
}
