//! Network Center commands. Complex payloads are passed as JSON strings so
//! the native profile model stays in one place (muxlayer-network) without
//! duplicating every struct for specta bindings. Secrets never cross this
//! boundary except explicit user input on node upsert.

use tauri::State;

use crate::app::network::NetworkManager;
use crate::errors::AppError;
use muxlayer_network::error::NetworkError;
use muxlayer_network::service::{ConnectOutcome, NetworkService, TransparentStatus, TunStatus};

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
pub fn network_disconnect_app_connections(
    app_key: String,
    state: State<'_, NetworkManager>,
) -> Result<usize, AppError> {
    let key = app_key.trim();
    if key.is_empty() || key.len() > 512 || key.chars().any(char::is_control) {
        return Err(AppError::new("invalid_app_key", "应用身份无效"));
    }
    Ok(service(&state)?.disconnect_app_connections(key))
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
    let service_instance = service(&state)?;
    let saved = service_instance
        .save_profile(profile)
        .await
        .map_err(to_app)?;
    if let Ok(status) = service_instance.transparent_status().await {
        if status.enabled && status.bridge_running {
            if let Ok(updated) = service_instance.get_active_profile() {
                let message = serde_json::json!({
                    "op": "policy_snapshot",
                    "snapshot": crate::app::network::NetworkManager::policy_snapshot(&updated),
                });
                let reply = crate::app::transparent_host::send_message("", &message).await;
                if reply.get("ok").and_then(|value| value.as_bool()) != Some(true) {
                    eprintln!("[transparent] policy snapshot push failed: {reply}");
                }
            }
        }
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransparentRestorePlan {
    Skip,
    ActivateAndStart,
}

/// Decide whether a running gateway with a persisted transparent intent needs
/// the host to (re)activate the extension and start its tunnel after launch,
/// auto-connect, or a reconnect. An already connected tunnel is left intact.
pub(crate) fn transparent_restore_plan(
    enabled: bool,
    bridge_running: bool,
    gateway_ready: bool,
    embedded: bool,
    entitlement: bool,
    connection_state: &str,
    connected_clients: u64,
) -> TransparentRestorePlan {
    if !enabled || !bridge_running || !gateway_ready || !embedded || !entitlement {
        return TransparentRestorePlan::Skip;
    }
    // A tunnel that survived a host crash still points at the previous bridge
    // token/socket. Only skip when the extension is actually attached to this
    // bridge; otherwise reactivate and restart it with fresh options.
    if connection_state == "connected" && connected_clients > 0 {
        return TransparentRestorePlan::Skip;
    }
    TransparentRestorePlan::ActivateAndStart
}

fn require_transparent_start(
    platform_supported: bool,
    gateway_ready: bool,
    owns_tun: bool,
) -> Result<(), AppError> {
    if !platform_supported {
        return Err(AppError::new(
            "platform_unsupported",
            "当前平台不支持 macOS 透明应用代理",
        ));
    }
    if !gateway_ready {
        return Err(AppError::new(
            "gateway_not_running",
            "请先连接本地代理，再开启透明应用代理",
        ));
    }
    if owns_tun {
        return Err(AppError::new(
            "network_mode_conflict",
            "请先停止 MuxLayer 原生 TUN，等待资源释放后再开启透明应用代理",
        ));
    }
    Ok(())
}

async fn check_transparent_start(service: &NetworkService) -> Result<(), AppError> {
    let status = service.transparent_status().await.map_err(to_app)?;
    require_transparent_start(
        status.platform_supported,
        status.gateway_ready,
        service.owns_tun(),
    )
}

async fn pending_transparent_restore<'a>(
    lifecycle: &'a tokio::sync::Mutex<()>,
    service_status: impl std::future::Future<
        Output = muxlayer_network::NetworkResult<TransparentStatus>,
    >,
    host_status: impl std::future::Future<Output = serde_json::Value>,
) -> Option<(tokio::sync::MutexGuard<'a, ()>, TransparentStatus)> {
    // Let a user stop finish while macOS reads preferences. Read intent only
    // under the shared lock and keep the lock through activation and start.
    let host = host_status.await;
    let guard = lifecycle.lock().await;
    let status = service_status.await.ok()?;
    let plan = transparent_restore_plan(
        status.enabled,
        status.bridge_running,
        status.gateway_ready,
        host.get("embedded").and_then(|value| value.as_bool()) == Some(true),
        host.get("host_entitlement")
            .and_then(|value| value.as_bool())
            == Some(true),
        host.get("connection_state")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown"),
        status.connected_clients,
    );
    (plan == TransparentRestorePlan::ActivateAndStart).then_some((guard, status))
}

/// Restore the host-side transparent tunnel after the service connected on its
/// own (persisted auto-connect). Failures are logged, never fatal to startup.
pub async fn restore_transparent_host_after_connect(
    service_instance: &NetworkService,
    lifecycle: &tokio::sync::Mutex<()>,
) {
    let Some((_guard, status)) = pending_transparent_restore(
        lifecycle,
        service_instance.transparent_status(),
        crate::app::transparent_host::status(""),
    )
    .await
    else {
        return;
    };
    if let Err(error) = check_transparent_start(service_instance).await {
        eprintln!("[transparent] restore blocked {}", error.message);
        return;
    }
    let activated = crate::app::transparent_host::activate("").await;
    if activated.get("ok").and_then(|value| value.as_bool()) != Some(true) {
        eprintln!("[transparent] restore activate failed: {activated}");
        return;
    }
    if let Err(error) = start_transparent_host_from_status(service_instance, &status).await {
        eprintln!("[transparent] restore failed: {}", error.message);
    }
}

async fn start_transparent_host_from_status(
    service: &NetworkService,
    status: &muxlayer_network::service::TransparentStatus,
) -> Result<(), AppError> {
    check_transparent_start(service).await?;
    // Never attach the gateway bridge to an extension copy that does not match
    // the extension embedded in this signed app build (for example a leftover
    // copy from an earlier release activated by macOS).
    let verified = crate::app::transparent_host::status("").await;
    if let Some(error) = transparent_identity_error(&verified) {
        return Err(error);
    }
    let bridge = status.bridge.as_ref().ok_or_else(|| {
        AppError::new("transparent_bridge_unavailable", "透明代理本地桥接未能启动")
    })?;
    let token = std::fs::read_to_string(&bridge.token_path).map_err(|error| {
        AppError::new("transparent_bridge_unavailable", "无法读取透明代理本地令牌")
            .with_detail(error.to_string())
    })?;
    let profile = service.get_active_profile().map_err(to_app)?;
    let options = serde_json::json!({
        "socketPath": bridge.socket_path,
        "token": token,
        "snapshot": NetworkManager::policy_snapshot(&profile),
    });
    let started = crate::app::transparent_host::start("", &options).await;
    if started.get("ok").and_then(|value| value.as_bool()) != Some(true) {
        return Err(transparent_host_error("transparent_start_failed", &started));
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn network_set_connected(
    enabled: bool,
    force_proxy: bool,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let _guard = state.lifecycle.lock().await;
    let service = service(&state)?;
    json(&set_gateway_connected(&service, enabled, force_proxy).await?)
}

/// Both tray and window must release system traffic before closing the listener.
pub(crate) async fn set_gateway_connected(
    service: &NetworkService,
    enabled: bool,
    force_proxy: bool,
) -> Result<ConnectOutcome, AppError> {
    if !enabled {
        if service.owns_tun() {
            stop_tun(service).await?;
        }
        let transparent = service.transparent_status().await.map_err(to_app)?;
        if transparent.enabled && transparent.bridge_running {
            stop_transparent_host(service).await?;
        }
    }
    let mut outcome = service
        .set_connected(enabled, force_proxy)
        .await
        .map_err(to_app)?;
    if enabled {
        let transparent = service.transparent_status().await.map_err(to_app)?;
        if transparent.enabled && transparent.bridge_running {
            if let Err(error) = start_transparent_host_from_status(service, &transparent).await {
                outcome
                    .warnings
                    .push(format!("透明应用代理未接管：{}", error.message));
            }
        }
        let tun = service.tun_status().await.map_err(to_app)?;
        if tun.enabled && tun.gateway_ready && !service.owns_tun() {
            if let Err(error) = start_tun(service).await {
                outcome
                    .warnings
                    .push(format!("TUN 未接管：{}", error.message));
            }
        }
    }
    Ok(outcome)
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

#[tauri::command]
#[specta::specta]
pub async fn network_tun_status(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let service_instance = service(&state)?;
    let service_status = service_instance.tun_status().await.map_err(to_app)?;
    let host = tun_host_status().await;
    tun_view(service_status, host)
}

/// Real multi-network coexistence assessment for Native TUN: observed routes,
/// DNS resolvers, detected VPN hints and typed conflict evidence.
#[tauri::command]
#[specta::specta]
pub async fn network_tun_coexistence(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let service_instance = service(&state)?;
    let view = service_instance
        .tun_coexistence_status()
        .await
        .map_err(to_app)?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub async fn network_set_tun_enabled(
    enabled: bool,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let _guard = state.lifecycle.lock().await;
    let service = service(&state)?;
    let status = if enabled {
        start_tun(&service).await?
    } else {
        stop_tun(&service).await?
    };
    tun_view(status, tun_host_status().await)
}

async fn stop_tun(service_instance: &NetworkService) -> Result<TunStatus, AppError> {
    #[cfg(debug_assertions)]
    if crate::app::dev_tun::enabled() {
        service_instance.begin_tun_stop().await.map_err(to_app)?;
        let stopped = crate::app::dev_tun::stop().await;
        let stopped_ok = stopped.get("ok").and_then(|value| value.as_bool()) == Some(true);
        if !stopped_ok {
            service_instance
                .fail_tun_stop("dev_sim_stop_failed")
                .await
                .map_err(to_app)?;
            return Err(
                AppError::new("tun_stop_incomplete", "本地 TUN 会话模拟器未能确认停止")
                    .with_detail(stopped.to_string()),
            );
        }
        let host = crate::app::dev_tun::status();
        if !host_stop_confirmed(&host) {
            service_instance
                .fail_tun_stop("dev_sim_stop_unconfirmed")
                .await
                .map_err(to_app)?;
            return Err(
                AppError::new("tun_stop_incomplete", "未能确认本地 TUN 会话模拟器已停止")
                    .with_detail(host.to_string()),
            );
        }
        return service_instance.finish_tun_stop().await.map_err(to_app);
    }
    service_instance.stop_native_tun().await.map_err(to_app)
}

async fn start_tun(service_instance: &NetworkService) -> Result<TunStatus, AppError> {
    let current = service_instance.tun_status().await.map_err(to_app)?;
    if !current.platform_supported {
        return Err(AppError::new(
            "platform_unsupported",
            "当前平台不支持原生 TUN",
        ));
    }
    if !current.gateway_ready {
        return Err(AppError::new(
            "gateway_not_running",
            "请先连接本地代理，再开启 TUN",
        ));
    }
    #[cfg(debug_assertions)]
    if crate::app::dev_tun::enabled() {
        let bridge = service_instance.prepare_tun_start().await.map_err(to_app)?;
        let token = match std::fs::read_to_string(&bridge.token_path) {
            Ok(token) => token,
            Err(error) => {
                let _ = service_instance.abort_tun_start("token_read_failed").await;
                return Err(
                    AppError::new("tun_bridge_unavailable", "无法读取 TUN 本地令牌")
                        .with_detail(error.to_string()),
                );
            }
        };
        let options = serde_json::json!({
            "socketPath": bridge.socket_path,
            "token": token,
        });
        let started = crate::app::dev_tun::start(&options).await;
        if started.get("ok").and_then(|value| value.as_bool()) != Some(true) {
            let _ = service_instance
                .abort_tun_start("dev_sim_start_failed")
                .await;
            return Err(
                AppError::new("tun_start_failed", "本地 TUN 会话模拟器启动失败")
                    .with_detail(started.to_string()),
            );
        }
        return match service_instance.confirm_tun_started().await {
            Ok(status) => Ok(status),
            Err(error) => {
                let _ = crate::app::dev_tun::stop().await;
                Err(to_app(error))
            }
        };
    }
    // Production path: native Darwin utun through the independent privileged
    // helper. The unprivileged host runs the existing TunDataPlane over the
    // helper's framed packet stream; no Packet Tunnel extension is involved.
    #[cfg(target_os = "macos")]
    {
        let helper = muxlayer_network::native_tun::helper_client_from_env();
        let host = native_tun_host_status(&helper).await;
        if host.get("embedded").and_then(|value| value.as_bool()) != Some(true) {
            return Err(AppError::new(
                "tun_helper_unavailable",
                "当前未安装或未运行原生 TUN 特权服务",
            )
            .with_detail(host.to_string()));
        }
        let config = service_instance
            .prepare_native_tun_start()
            .await
            .map_err(to_app)?;
        let session = match muxlayer_network::native_tun::open_session(
            service_instance.runtime(),
            &helper,
            config,
        )
        .await
        {
            Ok(session) => session,
            Err(error) => {
                let _ = service_instance.abort_tun_start("helper_open_failed").await;
                return Err(to_app(error));
            }
        };
        service_instance
            .complete_native_tun_start(session)
            .await
            .map_err(to_app)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(AppError::new(
            "platform_unsupported",
            "当前平台不支持原生 TUN",
        ))
    }
}

/// Classify a pasted/Opend import input (subscription URL, import link, node
/// link, URI list, Base64, Clash YAML) without touching the network. Returns
/// JSON `{kind: "subscription", url} | {kind: "config_text", format, text}`.
fn transparent_host_error(code: &str, host: &serde_json::Value) -> AppError {
    let raw_code = host
        .get("error")
        .and_then(|value| value.as_str())
        .unwrap_or("transparent_host_failed");
    let raw_message = host
        .get("message")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let (message, mapped) = match raw_code {
        "user_approval_required" | "needs_user_approval" => (
            "需要在系统设置中批准 MuxLayer 的网络扩展，然后重试",
            true,
        ),
        "extension_not_embedded" => (
            "当前应用包未内置透明代理系统扩展（需要 Developer ID 签名与 Network Extension provisioning profile）",
            true,
        ),
        "missing_entitlement" => (
            "应用缺少 Network Extension 权限配置（entitlement / provisioning profile）",
            true,
        ),
        "missing_system_extension_entitlement" => (
            "应用缺少系统扩展安装权限（com.apple.developer.system-extension.install），请使用包含该能力的 Developer ID provisioning profile 重新签名",
            true,
        ),
        "validation_failed" if raw_message.trim().is_empty() => ("macOS 未通过网络扩展配置校验", true),
        "validation_failed" => (raw_message, false),
        "signing_invalid" => ("系统扩展签名或 provisioning profile 无效", true),
        "unsupported_bundle_location" => {
            ("请先把 MuxLayer 安装到 /Applications，再启用系统扩展", true)
        }
        "forbidden_by_system_policy" => ("系统策略禁止加载该网络扩展", true),
        "preferences_save_failed" | "tunnel_start_failed" | "provider_message_failed" => (
            "macOS 未授权 MuxLayer 配置网络扩展（请检查系统设置中的网络扩展权限）",
            true,
        ),
        _ if raw_message.is_empty() => ("透明代理系统扩展操作失败", false),
        _ => (raw_message, false),
    };
    let error = AppError::new(code, message);
    if mapped || raw_message.trim().is_empty() {
        error
    } else {
        error.with_detail(format!("{raw_code}: {raw_message}"))
    }
}

/// Host status source: debug builds may opt into the local TUN session
/// simulator (no privileged helper required); production uses the native
/// Darwin utun helper. A Release build never falls back to the simulator.
async fn tun_host_status() -> serde_json::Value {
    #[cfg(debug_assertions)]
    if crate::app::dev_tun::enabled() {
        return crate::app::dev_tun::status();
    }
    #[cfg(target_os = "macos")]
    {
        let helper = muxlayer_network::native_tun::helper_client_from_env();
        return native_tun_host_status(&helper).await;
    }
    #[cfg(not(target_os = "macos"))]
    {
        serde_json::json!({
            "ok": false,
            "error": "platform_unsupported",
            "provider": "native_utun",
            "simulated": false,
            "embedded": false,
            "host_entitlement": false,
            "system_extension_install_entitlement": false,
            "activation_state": "unavailable",
            "configured": false,
            "enabled": false,
            "connection_state": "unconfigured",
        })
    }
}

#[cfg(target_os = "macos")]
async fn native_tun_host_status(
    client: &muxlayer_network::native_tun::HelperClient,
) -> serde_json::Value {
    match muxlayer_network::native_tun::helper_status(client).await {
        Ok(status) => serde_json::json!({
            "ok": true,
            "provider": "native_utun",
            "simulated": false,
            "embedded": true,
            "host_entitlement": true,
            "system_extension_install_entitlement": true,
            "activation_state": "native_utun",
            "configured": status.active,
            "enabled": status.active,
            "connection_state": if status.active { "connected" } else { "disconnected" },
            "ifname": status.ifname,
            "mtu": status.mtu,
            "addresses": status.addresses,
            "tunnel_routes": status.tunnel_routes,
            "bypass_routes": status.bypass_routes,
            "dns_servers": status.dns_servers,
            "packets_in": status.packets_in,
            "packets_out": status.packets_out,
            "bytes_in": status.bytes_in,
            "bytes_out": status.bytes_out,
            "journal_pending": status.journal_pending,
            "last_recovery": status.last_recovery,
            "health_state": status.health_state,
            "health_detail": status.health_detail,
            "health_consecutive_failures": status.health_consecutive_failures,
        }),
        Err(error) => serde_json::json!({
            "ok": false,
            "error": "native_tun_helper_unavailable",
            "message": error.message,
            "provider": "native_utun",
            "simulated": false,
            "embedded": false,
            "host_entitlement": false,
            "system_extension_install_entitlement": false,
            "activation_state": "unavailable",
            "configured": false,
            "enabled": false,
            "connection_state": "unconfigured",
        }),
    }
}

fn tun_view(
    service_status: muxlayer_network::service::TunStatus,
    host: serde_json::Value,
) -> Result<String, AppError> {
    let transitional = transparent_host_transitional(&host);
    json(&serde_json::json!({
        "service": service_status,
        "host": host,
        "host_transitional": transitional,
    }))
}

/// Host connection states that mean the tunnel has not finished stopping.
pub(crate) fn transparent_host_transitional(host: &serde_json::Value) -> bool {
    matches!(
        host.get("connection_state")
            .and_then(|value| value.as_str())
            .unwrap_or(""),
        "connected" | "connecting" | "reasserting" | "disconnecting"
    )
}

fn host_stop_confirmed(host: &serde_json::Value) -> bool {
    host.get("load_error").is_none()
        && host.get("ok").and_then(|value| value.as_bool()) != Some(false)
        && matches!(
            host.get("connection_state")
                .and_then(|value| value.as_str()),
            Some("disconnected" | "unconfigured" | "invalid")
        )
}

async fn stop_transparent_host(service: &NetworkService) -> Result<serde_json::Value, AppError> {
    service.begin_transparent_stop().await.map_err(to_app)?;
    let stopped = crate::app::transparent_host::stop("").await;
    if stopped.get("ok").and_then(|value| value.as_bool()) != Some(true) {
        return Err(AppError::new(
            "transparent_stop_incomplete",
            "透明应用代理停止失败，请重试",
        )
        .with_detail(stopped.to_string()));
    }
    let mut host = crate::app::transparent_host::status("").await;
    for _ in 0..15 {
        if !transparent_host_transitional(&host) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        host = crate::app::transparent_host::status("").await;
    }
    if !host_stop_confirmed(&host) {
        return Err(AppError::new(
            "transparent_stop_incomplete",
            "未能确认透明应用代理已停止，请重试",
        )
        .with_detail(host.to_string()));
    }
    Ok(host)
}

/// Uninstall is a destructive advanced operation: a missing explicit
/// confirmation must fail before any host or service side effect runs.
pub(crate) fn require_uninstall_confirmation(confirm: bool) -> Result<(), AppError> {
    if confirm {
        Ok(())
    } else {
        Err(AppError::new(
            "confirmation_required",
            "卸载系统扩展需要明确的二次确认",
        ))
    }
}

pub(crate) fn uninstall_failure(
    removed: &serde_json::Value,
    deactivated: &serde_json::Value,
) -> Option<AppError> {
    let removed_ok = removed.get("ok").and_then(|value| value.as_bool()) == Some(true);
    let deactivated_ok = deactivated.get("ok").and_then(|value| value.as_bool()) == Some(true);
    if removed_ok && deactivated_ok {
        return None;
    }
    Some(
        AppError::new("transparent_uninstall_incomplete", "系统扩展卸载未完成").with_detail(
            serde_json::json!({
                "removed": removed,
                "deactivated": deactivated,
            })
            .to_string(),
        ),
    )
}

/// Fail closed when the system reports an active transparent extension whose
/// identity does not match the extension embedded in this app build.
pub(crate) fn transparent_identity_error(host: &serde_json::Value) -> Option<AppError> {
    let identity_match = host.get("identity_match").and_then(|value| value.as_bool());
    if identity_match == Some(true) {
        return None;
    }
    let installed_version = host
        .get("installed_version")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let embedded_version = host
        .get("embedded_version")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let detail = serde_json::json!({
        "installed_state": host.get("installed_state"),
        "identity_state": host.get("identity_state"),
        "installed_version": host.get("installed_version"),
        "embedded_version": host.get("embedded_version"),
    })
    .to_string();
    if identity_match == Some(false) {
        let message = if !installed_version.is_empty()
            && !embedded_version.is_empty()
            && installed_version != embedded_version
        {
            format!(
                "已安装的系统扩展 {installed_version} 与当前应用 {embedded_version} 不一致，请重新开启透明应用代理并在系统设置中批准更新"
            )
        } else {
            "已安装的系统扩展与当前应用不一致，请重新开启透明应用代理并在系统设置中批准更新"
                .to_owned()
        };
        return Some(AppError::new("transparent_extension_outdated", message).with_detail(detail));
    }
    Some(
        AppError::new(
            "transparent_extension_unverified",
            "无法确认当前系统扩展与当前应用一致，请重新开启透明应用代理并在系统设置中批准",
        )
        .with_detail(detail),
    )
}

fn transparent_view(
    service_status: muxlayer_network::service::TransparentStatus,
    host: serde_json::Value,
) -> Result<String, AppError> {
    json(&serde_json::json!({
        "service": service_status,
        "host": host,
    }))
}

#[tauri::command]
#[specta::specta]
pub async fn network_transparent_status(
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let service_instance = service(&state)?;
    let service_status = service_instance
        .transparent_status()
        .await
        .map_err(to_app)?;
    let host = crate::app::transparent_host::status("").await;
    transparent_view(service_status, host)
}

#[tauri::command]
#[specta::specta]
pub async fn network_set_transparent_enabled(
    enabled: bool,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let _guard = state.lifecycle.lock().await;
    let service_instance = service(&state)?;
    if !enabled {
        let host = stop_transparent_host(&service_instance).await?;
        let status = service_instance
            .set_transparent_enabled(false)
            .await
            .map_err(to_app)?;
        return transparent_view(status, host);
    }

    check_transparent_start(&service_instance).await?;
    let host = crate::app::transparent_host::status("").await;
    if host.get("embedded").and_then(|value| value.as_bool()) != Some(true) {
        return Err(transparent_host_error(
            "transparent_extension_missing",
            &serde_json::json!({"error": "extension_not_embedded"}),
        ));
    }
    if host
        .get("host_entitlement")
        .and_then(|value| value.as_bool())
        != Some(true)
    {
        return Err(transparent_host_error(
            "transparent_entitlement_missing",
            &serde_json::json!({"error": "missing_entitlement"}),
        ));
    }
    if host
        .get("system_extension_install_entitlement")
        .and_then(|value| value.as_bool())
        != Some(true)
    {
        return Err(transparent_host_error(
            "transparent_entitlement_missing",
            &serde_json::json!({"error": "missing_system_extension_entitlement"}),
        ));
    }
    // The host status request may have waited on macOS. Check again before authorization.
    check_transparent_start(&service_instance).await?;
    let activated = crate::app::transparent_host::activate("").await;
    let state_name = activated
        .get("state")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    if state_name == "will_activate_after_reboot" {
        return Err(AppError::new(
            "transparent_reboot_required",
            "网络扩展将在下次重启后生效，请重启 Mac 后再开启透明应用代理",
        ));
    }
    if activated.get("ok").and_then(|value| value.as_bool()) != Some(true) {
        return Err(transparent_host_error(
            "transparent_activation_failed",
            &activated,
        ));
    }

    let service_status = service_instance
        .set_transparent_enabled(true)
        .await
        .map_err(to_app)?;
    if let Err(error) = start_transparent_host_from_status(&service_instance, &service_status).await
    {
        service_instance
            .set_transparent_enabled(false)
            .await
            .map_err(to_app)?;
        return Err(error);
    }
    let service_status = service_instance
        .transparent_status()
        .await
        .map_err(to_app)?;
    let host = crate::app::transparent_host::status("").await;
    transparent_view(service_status, host)
}

/// Advanced management only: stop the extension, clear preferences and
/// request deactivation. Requires an explicit `confirm = true` from a separate
/// confirmation flow; normal transparent on/off never calls this command.
#[tauri::command]
#[specta::specta]
pub async fn network_transparent_uninstall(
    confirm: bool,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    require_uninstall_confirmation(confirm)?;
    let _guard = state.lifecycle.lock().await;
    let service_instance = service(&state)?;
    service_instance
        .begin_transparent_stop()
        .await
        .map_err(to_app)?;
    let _ = crate::app::transparent_host::stop("").await;
    let _ = service_instance.set_transparent_enabled(false).await;
    let removed = crate::app::transparent_host::remove("").await;
    let deactivated =
        if removed.get("state").and_then(|value| value.as_str()) == Some("not_configured") {
            serde_json::json!({"ok": true, "state": "not_configured"})
        } else {
            crate::app::transparent_host::deactivate("").await
        };
    if let Some(error) = uninstall_failure(&removed, &deactivated) {
        return Err(error);
    }
    let host = crate::app::transparent_host::status("").await;
    json(&serde_json::json!({
        "removed": removed,
        "deactivated": deactivated,
        "host": host,
    }))
}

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

#[cfg(test)]
mod transparent_error_tests {
    use super::TransparentRestorePlan::*;
    use super::{
        require_uninstall_confirmation, transparent_host_transitional, transparent_identity_error,
        transparent_restore_plan, uninstall_failure,
    };

    #[test]
    fn transparent_activation_requires_ready_gateway_and_released_tun() {
        use super::require_transparent_start;

        assert_eq!(
            require_transparent_start(false, true, false)
                .unwrap_err()
                .code,
            "platform_unsupported"
        );
        assert_eq!(
            require_transparent_start(true, false, false)
                .unwrap_err()
                .code,
            "gateway_not_running"
        );
        assert!(require_transparent_start(true, true, false).is_ok());
        let conflict = require_transparent_start(true, true, true)
            .expect_err("an owned TUN must prevent extension authorization");
        assert_eq!(conflict.code, "network_mode_conflict");
        assert!(conflict.message.contains("TUN"));
    }

    #[test]
    fn extension_identity_mismatch_blocks_activation() {
        let matching = serde_json::json!({
            // The macOS host status payload has no top-level `ok` field.
            "identity_match": true,
            "identity_state": "match",
            "embedded_version": "2.0.22",
            "installed_version": "2.0.22",
            "installed_found": true,
        });
        assert!(transparent_identity_error(&matching).is_none());
        let outdated = serde_json::json!({
            "ok": true,
            "identity_match": false,
            "embedded_version": "2.0.22",
            "installed_version": "2.0.21",
            "installed_found": true,
        });
        let error = transparent_identity_error(&outdated)
            .expect("a mismatched active extension must block startup");
        assert_eq!(error.code, "transparent_extension_outdated");
        assert!(error.message.contains("系统扩展"));
        for host in [
            serde_json::json!({"ok": true, "embedded_version": "2.0.22", "installed_found": true}),
            serde_json::json!({"ok": false}),
        ] {
            let error = transparent_identity_error(&host)
                .expect("missing identity evidence must fail closed");
            assert_eq!(error.code, "transparent_extension_unverified");
        }
    }

    #[tokio::test]
    async fn transparent_restore_honors_disable_during_host_status() {
        let lifecycle = tokio::sync::Mutex::new(());
        let enabled = std::cell::Cell::new(true);
        let service_status = async {
            assert!(
                lifecycle.try_lock().is_err(),
                "restore must recheck intent under the lifecycle lock"
            );
            Ok(super::TransparentStatus {
                platform_supported: true,
                enabled: enabled.get(),
                bridge_running: enabled.get(),
                gateway_ready: true,
                socket_path: None,
                protocol_version: 1,
                peer_requirement_configured: true,
                connected_clients: 0,
                detail: None,
                bridge: None,
            })
        };
        let host_status = async {
            let _stop = lifecycle
                .try_lock()
                .expect("a user stop must not wait on host status");
            enabled.set(false);
            serde_json::json!({
                "embedded": true,
                "host_entitlement": true,
                "connection_state": "disconnected"
            })
        };

        let restore =
            super::pending_transparent_restore(&lifecycle, service_status, host_status).await;
        assert!(
            restore.is_none(),
            "a completed user stop must cancel startup activation"
        );
    }

    #[test]
    fn restore_requires_enabled_bridge_gateway_and_entitlements() {
        assert_eq!(
            transparent_restore_plan(false, true, true, true, true, "disconnected", 0),
            Skip
        );
        assert_eq!(
            transparent_restore_plan(true, false, true, true, true, "disconnected", 0),
            Skip
        );
        assert_eq!(
            transparent_restore_plan(true, true, false, true, true, "disconnected", 0),
            Skip
        );
        assert_eq!(
            transparent_restore_plan(true, true, true, false, true, "disconnected", 0),
            Skip
        );
        assert_eq!(
            transparent_restore_plan(true, true, true, true, false, "disconnected", 0),
            Skip
        );
    }

    #[test]
    fn restore_starts_tunnel_for_stale_or_absent_session_and_skips_attached_one() {
        assert_eq!(
            transparent_restore_plan(true, true, true, true, true, "disconnected", 0),
            ActivateAndStart
        );
        assert_eq!(
            transparent_restore_plan(true, true, true, true, true, "connecting", 0),
            ActivateAndStart
        );
        assert_eq!(
            transparent_restore_plan(true, true, true, true, true, "connected", 0),
            ActivateAndStart
        );
        assert_eq!(
            transparent_restore_plan(true, true, true, true, true, "connected", 1),
            Skip
        );
    }

    #[test]
    fn uninstall_requires_explicit_confirmation_before_any_side_effect() {
        let error = require_uninstall_confirmation(false).unwrap_err();
        assert_eq!(error.code, "confirmation_required");
        assert!(require_uninstall_confirmation(true).is_ok());
    }

    #[test]
    fn uninstall_failure_reports_incomplete_host_results() {
        let ok = serde_json::json!({"ok": true, "state": "removed"});
        assert!(uninstall_failure(&ok, &ok).is_none());
        let failed = serde_json::json!({"ok": false, "error": "user_approval_required"});
        let error = uninstall_failure(&failed, &ok).expect("must surface failure");
        assert_eq!(error.code, "transparent_uninstall_incomplete");
        let error = uninstall_failure(&ok, &failed).expect("must surface failure");
        assert_eq!(error.code, "transparent_uninstall_incomplete");
    }

    #[test]
    fn stop_verification_flags_transitional_and_connected_host_states() {
        for state in ["connected", "connecting", "reasserting", "disconnecting"] {
            assert!(transparent_host_transitional(&serde_json::json!({
                "connection_state": state
            })));
        }
        for state in ["disconnected", "unconfigured", "invalid", "unknown"] {
            assert!(!transparent_host_transitional(&serde_json::json!({
                "connection_state": state
            })));
        }
        assert!(!transparent_host_transitional(&serde_json::json!({})));
    }

    #[test]
    fn failed_host_read_cannot_confirm_stop() {
        let failed = serde_json::json!({"connection_state":"unconfigured","load_error":{"code":1}});
        assert!(!super::host_stop_confirmed(&failed));
        assert!(!super::host_stop_confirmed(
            &serde_json::json!({"ok":false,"error":"timeout"})
        ));
        for state in ["unknown", "connected", "disconnecting"] {
            assert!(!super::host_stop_confirmed(
                &serde_json::json!({"connection_state": state})
            ));
        }
        assert!(super::host_stop_confirmed(
            &serde_json::json!({"connection_state":"disconnected"})
        ));
    }

    #[test]
    fn validation_failure_does_not_blame_signing() {
        let error = super::transparent_host_error(
            "transparent_activation_failed",
            &serde_json::json!({"error":"validation_failed","message":"Invalid NEMachServiceName"}),
        );
        assert!(!error.message.contains("签名"));
        assert!(error.message.contains("NEMachServiceName"));
    }
}
