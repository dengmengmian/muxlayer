//! Network Center commands. Complex payloads are passed as JSON strings so
//! the native profile model stays in one place (muxlayer-network) without
//! duplicating every struct for specta bindings. Secrets never cross this
//! boundary except explicit user input on node upsert.

use tauri::State;

use crate::app::network::NetworkManager;
use crate::errors::AppError;
use muxlayer_network::error::NetworkError;

fn to_app(error: NetworkError) -> AppError {
    let mut mapped = AppError::new(error.code, error.message);
    if let Some(detail) = error.detail {
        mapped = mapped.with_detail(detail);
    }
    mapped
}

fn json<T: serde::Serialize>(value: &T) -> Result<String, AppError> {
    serde_json::to_string(value)
        .map_err(|error| AppError::internal(format!("序列化网络数据失败：{error}")))
}

fn service(
    state: &State<'_, NetworkManager>,
) -> Result<std::sync::Arc<muxlayer_network::service::NetworkService>, AppError> {
    state.service()
}

#[tauri::command]
#[specta::specta]
pub async fn network_overview(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let service = service(&state)?;
    let overview = service.overview().await.map_err(to_app)?;
    json(&overview)
}

#[tauri::command]
#[specta::specta]
pub async fn network_proxy_center(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let service = service(&state)?;
    let view = service.proxy_center().await.map_err(to_app)?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub async fn network_apps_view(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let service = service(&state)?;
    let view = service.apps_view().await.map_err(to_app)?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub async fn network_connections_view(
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let service = service(&state)?;
    let view = service.connections_view().await;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub fn network_disconnect_connection(
    id: u64,
    state: State<'_, NetworkManager>,
) -> Result<bool, AppError> {
    Ok(service(&state)?.disconnect_connection(id))
}

#[tauri::command]
#[specta::specta]
pub async fn network_processes_view(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let service = service(&state)?;
    let service_for_task = service.clone();
    let view = tauri::async_runtime::spawn_blocking(move || service_for_task.processes_view())
        .await
        .map_err(|error| AppError::internal(format!("进程清单任务失败：{error}")))?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub async fn network_observe_now(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let service = service(&state)?;
    let snapshot = service.observe_now().await;
    json(&snapshot)
}

#[tauri::command]
#[specta::specta]
pub fn network_system_observation(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let service = service(&state)?;
    json(&service.system_observation())
}

#[tauri::command]
#[specta::specta]
pub fn network_startup_warnings(state: State<'_, NetworkManager>) -> Result<Vec<String>, AppError> {
    Ok(service(&state)?.startup_warnings())
}

#[tauri::command]
#[specta::specta]
pub fn network_get_config(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let config = service(&state)?.get_config().map_err(to_app)?;
    json(&config)
}

#[tauri::command]
#[specta::specta]
pub fn network_get_active_profile(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let profile = service(&state)?.get_active_profile().map_err(to_app)?;
    json(&profile)
}

#[tauri::command]
#[specta::specta]
pub async fn network_save_profile(
    profile_json: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let profile: muxlayer_network::config::Profile = serde_json::from_str(&profile_json)
        .map_err(|error| AppError::validation(format!("配置数据无效：{error}")))?;
    let saved = service(&state)?
        .save_profile(profile)
        .await
        .map_err(to_app)?;
    json(&saved)
}

#[tauri::command]
#[specta::specta]
pub async fn network_upsert_node(
    node_json: String,
    secret: Option<String>,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let node: muxlayer_network::config::ProxyNode = serde_json::from_str(&node_json)
        .map_err(|error| AppError::validation(format!("节点数据无效：{error}")))?;
    let saved = service(&state)?
        .upsert_node(node, secret)
        .await
        .map_err(to_app)?;
    json(&saved)
}

#[tauri::command]
#[specta::specta]
pub async fn network_create_profile(
    name: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let saved = service(&state)?
        .create_profile(&name)
        .await
        .map_err(to_app)?;
    json(&saved)
}

#[tauri::command]
#[specta::specta]
pub async fn network_delete_profile(
    id: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let saved = service(&state)?.delete_profile(&id).await.map_err(to_app)?;
    json(&saved)
}

#[tauri::command]
#[specta::specta]
pub async fn network_set_active_profile(
    id: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let saved = service(&state)?
        .set_active_profile(&id)
        .await
        .map_err(to_app)?;
    json(&saved)
}

#[tauri::command]
#[specta::specta]
pub fn network_export_config(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let view = service(&state)?.export_native_config().map_err(to_app)?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub async fn network_import_config(
    json_text: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let saved = service(&state)?
        .import_native_config(&json_text)
        .await
        .map_err(to_app)?;
    json(&saved)
}

#[tauri::command]
#[specta::specta]
pub fn network_import_clash_preview(
    yaml: String,
    name: Option<String>,
    profile_id: Option<String>,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let preview = service(&state)?
        .import_clash_preview(&yaml, name, profile_id)
        .map_err(to_app)?;
    json(&preview)
}

#[tauri::command]
#[specta::specta]
pub async fn network_import_clash_confirm(
    preview_id: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let saved = service(&state)?
        .import_clash_confirm(&preview_id)
        .await
        .map_err(to_app)?;
    json(&saved)
}

#[tauri::command]
#[specta::specta]
pub async fn network_subscription_preview_new(
    url: String,
    name: Option<String>,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let preview = service(&state)?
        .subscription_preview_new(&url, name)
        .await
        .map_err(to_app)?;
    json(&preview)
}

#[tauri::command]
#[specta::specta]
pub async fn network_outline_preview_new(
    url: String,
    name: Option<String>,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let preview = service(&state)?
        .outline_preview_new(&url, name)
        .await
        .map_err(to_app)?;
    json(&preview)
}

#[tauri::command]
#[specta::specta]
pub async fn network_subscription_preview_refresh(
    subscription_id: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let preview = service(&state)?
        .subscription_preview_refresh(&subscription_id)
        .await
        .map_err(to_app)?;
    json(&preview)
}

#[tauri::command]
#[specta::specta]
pub async fn network_subscription_confirm(
    plan_id: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let saved = service(&state)?
        .subscription_confirm(&plan_id)
        .await
        .map_err(to_app)?;
    json(&saved)
}

#[tauri::command]
#[specta::specta]
pub async fn network_delete_subscription(
    subscription_id: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let saved = service(&state)?
        .delete_subscription(&subscription_id)
        .await
        .map_err(to_app)?;
    json(&saved)
}

#[tauri::command]
#[specta::specta]
pub async fn network_set_connected(
    enabled: bool,
    force_proxy: bool,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let outcome = service(&state)?
        .set_connected(enabled, force_proxy)
        .await
        .map_err(to_app)?;
    json(&outcome)
}

#[tauri::command]
#[specta::specta]
pub async fn network_system_proxy_status(
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let status = service(&state)?
        .system_proxy_status()
        .await
        .map_err(to_app)?;
    json(&status)
}

#[tauri::command]
#[specta::specta]
pub async fn network_set_system_proxy(
    enabled: bool,
    force: bool,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let status = service(&state)?
        .set_system_proxy(enabled, force)
        .await
        .map_err(to_app)?;
    json(&status)
}

/// Classify a pasted/Opend import input (subscription URL, import link, node
/// link, URI list, Base64, Clash YAML) without touching the network. Returns
/// JSON `{kind: "subscription", url} | {kind: "config_text", format, text}`.
#[tauri::command]
#[specta::specta]
pub fn network_resolve_import_input(input: String) -> Result<String, AppError> {
    let resolved = muxlayer_network::import::resolve_import_input(&input).map_err(to_app)?;
    json(&resolved)
}

/// Take a deep link received before the UI was ready (cold start).
#[tauri::command]
#[specta::specta]
pub fn network_take_pending_deeplink(
    state: State<'_, NetworkManager>,
) -> Result<Option<String>, AppError> {
    Ok(state.take_deeplink())
}

#[tauri::command]
#[specta::specta]
pub async fn network_probe_node(
    node_id: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let probe = service(&state)?
        .probe_node(&node_id)
        .await
        .map_err(to_app)?;
    json(&probe)
}

#[tauri::command]
#[specta::specta]
pub async fn network_probe_all(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let probes = service(&state)?.probe_all().await.map_err(to_app)?;
    json(&probes)
}

#[tauri::command]
#[specta::specta]
pub async fn network_terminate_process(
    request_json: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let request: muxlayer_network::processes::TerminateRequest =
        serde_json::from_str(&request_json)
            .map_err(|error| AppError::validation(format!("进程操作参数无效：{error}")))?;
    let result = service(&state)?
        .terminate_process(request)
        .await
        .map_err(to_app)?;
    json(&result)
}

#[tauri::command]
#[specta::specta]
pub async fn network_dns_lookup(
    host: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let result = service(&state)?.dns_lookup(&host).await.map_err(to_app)?;
    json(&result)
}

#[tauri::command]
#[specta::specta]
pub fn network_dns_state(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    json(&service(&state)?.dns_state())
}

#[tauri::command]
#[specta::specta]
pub fn network_clear_dns_cache(state: State<'_, NetworkManager>) -> Result<(), AppError> {
    service(&state)?.clear_dns_cache();
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn network_app_launch_env(
    policy_id: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    service(&state)?.app_launch_env(&policy_id).map_err(to_app)
}

#[tauri::command]
#[specta::specta]
pub async fn network_reset_policy_quota(
    policy_id: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let saved = service(&state)?
        .reset_policy_quota(&policy_id)
        .await
        .map_err(to_app)?;
    json(&saved)
}

#[tauri::command]
#[specta::specta]
pub fn network_https_debug_view(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    json(&service(&state)?.https_debug_view())
}

#[tauri::command]
#[specta::specta]
pub async fn network_https_debug_generate_ca(
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let view = service(&state)?
        .generate_https_debug_ca()
        .await
        .map_err(to_app)?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub async fn network_https_debug_remove_ca(
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let view = service(&state)?
        .remove_https_debug_ca()
        .await
        .map_err(to_app)?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub fn network_https_debug_requests(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    json(&service(&state)?.https_debug_requests())
}

#[tauri::command]
#[specta::specta]
pub fn network_https_debug_clear_capture(
    state: State<'_, NetworkManager>,
) -> Result<usize, AppError> {
    Ok(service(&state)?.clear_https_debug_capture())
}

#[tauri::command]
#[specta::specta]
pub fn network_module_view(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    json(&service(&state)?.module_view())
}

#[tauri::command]
#[specta::specta]
pub fn network_module_preview(
    text: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let preview = service(&state)?.preview_module(&text).map_err(to_app)?;
    json(&preview)
}

#[tauri::command]
#[specta::specta]
pub async fn network_module_import(
    text: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let view = service(&state)?
        .import_module(&text)
        .await
        .map_err(to_app)?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub async fn network_module_set_enabled(
    id: String,
    enabled: bool,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let view = service(&state)?
        .set_module_enabled(&id, enabled)
        .await
        .map_err(to_app)?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub async fn network_module_remove(
    id: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let view = service(&state)?.remove_module(&id).await.map_err(to_app)?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub fn network_ai_view(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let view = service(&state)?.ai_correlation_view().map_err(to_app)?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub fn network_installed_apps(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let _ = service(&state)?;
    json(&muxlayer_network::apps::list_installed_apps())
}

#[tauri::command]
#[specta::specta]
pub fn network_app_icon(
    identity_key: String,
    state: State<'_, NetworkManager>,
) -> Result<Option<String>, AppError> {
    let _ = service(&state)?;
    Ok(muxlayer_network::apps::app_icon_data_uri(&identity_key))
}
