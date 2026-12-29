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

// A pending installation has no matching active CDHash yet. After a
// relaunch only the installed state retains the pending approval.
fn transparent_approval_pending(host: &serde_json::Value) -> bool {
    matches!(
        field_str(host, "activation_state").as_str(),
        "needs_user_approval" | "user_approval_required"
    ) || field_str(host, "installed_state") == "activated_waiting_for_user"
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
    // Installation, approval and extension replacement require a user action.
    if !field_bool(&host, "identity_match")
        || !field_bool(&host, "configured")
        || transparent_approval_pending(&host)
        || matches!(
            field_str(&host, "activation_state").as_str(),
            "will_activate_after_reboot" | "deactivation_pending_reboot"
        )
    {
        return None;
    }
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

async fn collect_takeover_signals(service: &NetworkService) -> Result<serde_json::Value, AppError> {
    let profile = service.get_active_profile().map_err(to_app)?;
    let center = service.proxy_center().await.map_err(to_app)?;
    let transparent = service.transparent_status().await.map_err(to_app)?;
    let transparent_host = crate::app::transparent_host::status("").await;
    let tun = service.tun_status().await.map_err(to_app)?;
    let tun_host = tun_host_status().await;
    Ok(serde_json::json!({
        "gateway": center.gateway,
        "auto_connect": profile.inbound.auto_connect,
        "inbound": {
            "system_proxy": profile.inbound.system_proxy,
            "transparent_enabled": profile.inbound.transparent_enabled,
            "tun_enabled": profile.inbound.tun_enabled,
        },
        "system_proxy": center.system_proxy,
        "transparent_service": transparent,
        "transparent_host": transparent_host,
        "tun_service": tun,
        "tun_host": tun_host,
    }))
}

use muxlayer_network::diagnosis::{Check, State as DiagnosisState};
use std::time::Duration;

fn automatic_check(signals: &serde_json::Value) -> Check {
    use DiagnosisState::*;
    let view = compute_takeover_view(signals);
    let system = &signals["system_proxy"];
    let ext = &signals["transparent_host"];
    let tun = &signals["tun_host"];
    let config = &signals["inbound"];
    let configured = if field_bool(config, "tun_enabled") {
        "tun"
    } else if field_bool(config, "transparent_enabled") {
        "transparent"
    } else if field_bool(config, "system_proxy") {
        "system_proxy"
    } else {
        "local_proxy"
    };
    let active = field_str(&view, "active_mode");
    let recovery = field_str(&view["recovery"], "state");
    let (state, reason, action) =
        if matches!(recovery.as_str(), "failed" | "conflict" | "needs_action") {
            (Warning, "restore", Some("takeover"))
        } else if field_bool(&view, "transitional") {
            (Unknown, "changing", Some("takeover"))
        } else if configured == "transparent"
            && view["modes"]["transparent"]["state"] == "needs_approval"
        {
            (Warning, "approval", Some("extensions"))
        } else if configured == "local_proxy" && matches!(active.as_str(), "none" | "local_proxy") {
            (Skipped, "off", None)
        } else if configured != active || !field_bool(&view["proxy_service"], "running") {
            (Warning, "mismatch", Some("takeover"))
        } else if active == "tun"
            && (tun["ifname"].as_str().unwrap_or_default().is_empty()
                || !tun["tunnel_routes"]
                    .as_array()
                    .is_some_and(|routes| !routes.is_empty()))
        {
            (Unknown, "uncertain", Some("takeover"))
        } else if active == "system_proxy" {
            let listen = signals["gateway"]["listen"]
                .as_str()
                .and_then(|s| s.parse::<std::net::SocketAddr>().ok());
            let mut enabled = system["endpoints"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| field_bool(v, "enabled"))
                .peekable();
            if enabled.peek().is_none() {
                (Unknown, "uncertain", Some("takeover"))
            } else if enabled.all(|v| {
                listen.is_some_and(|addr| {
                    v["port"] == addr.port() && v["host"] == addr.ip().to_string()
                })
            }) {
                (Normal, "system", None)
            } else {
                (Warning, "mismatch", Some("takeover"))
            }
        } else if active == "transparent" {
            (Normal, "smart", None)
        } else {
            (Normal, "tun", None)
        };
    let endpoints=system["endpoints"].as_array().into_iter().flatten().map(|v|serde_json::json!({"protocol":v["protocol"],"host":v["host"].as_str().and_then(|h|h.parse::<std::net::IpAddr>().ok()),"enabled":v["enabled"],"port":v["port"]})).collect::<Vec<_>>();
    Check::new(
        "automatic",
        state,
        reason,
        action,
        serde_json::json!({
            "configured":configured,"active":active,"recovery":recovery,
            "system":{"state":system["state"],"owned":system["owned"],"endpoints":endpoints,"pac":system["pac_enabled"]},
            "extension":{"embedded":ext["embedded"],"installed":ext["installed_found"],"approval":ext["activation_state"],"connection":ext["connection_state"],"identity":ext["identity_state"]},
            "tun":{"interface":tun["ifname"],"routes":tun["tunnel_routes"],"bypass":tun["bypass_routes"],"connection":tun["connection_state"],"health":tun["health_state"]}
        }),
    )
}

async fn inspect_host(service: &NetworkService) -> Check {
    match tokio::time::timeout(Duration::from_secs(4), collect_takeover_signals(service)).await {
        Ok(Ok(signals)) => automatic_check(&signals),
        Ok(Err(_)) => Check::unknown("automatic", "unavailable"),
        Err(_) => Check::unknown("automatic", "timeout"),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn network_cancel_diagnosis(
    run_id: String,
    state: State<'_, NetworkManager>,
) -> Result<(), AppError> {
    let mut active = state.diagnosis.lock().await;
    if active.as_ref().is_some_and(|(id, _)| id == &run_id) {
        active.take();
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn network_diagnose(
    run_id: String,
    window: tauri::WebviewWindow,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    use tauri::Emitter;
    if run_id.is_empty()
        || run_id.len() > 64
        || !run_id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        return Err(AppError::new("diagnosis_id", "无效的检查编号"));
    }
    let service = service(&state)?;
    let profile = service.get_active_profile().map_err(to_app)?;
    let (sender, cancel) = tokio::sync::oneshot::channel::<()>();
    // Replacing the sender drops the previous future, including open sockets.
    *state.diagnosis.lock().await = Some((run_id.clone(), sender));
    let work = async {
        let before = service.runtime().status().await;
        let results = std::sync::Mutex::new(Vec::new());
        let emit = |check: Check| {
            if let Err(e) = window.emit_to(
                tauri::EventTarget::WebviewWindow {
                    label: window.label().to_string(),
                },
                "network://diagnosis",
                serde_json::json!({"id":run_id,"check":check}),
            ) {
                eprintln!("[network] diagnostic progress delivery failed: {e}");
            }
            results
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(check);
        };
        let host = async {
            let item = inspect_host(&service).await;
            let snapshot = item.evidence.clone();
            emit(item);
            snapshot
        };
        let ((), initial) = tokio::join!(
            muxlayer_network::diagnosis::run(&service, &profile, emit),
            host
        );
        let end = inspect_host(&service).await;
        let now = service.get_active_profile().map_err(to_app)?;
        let after = service.runtime().status().await;
        if profile.id != now.id
            || profile.revision != now.revision
            || profile.inbound != now.inbound
            || before.generation != after.generation
            || before.state != after.state
            || initial["active"] != end.evidence["active"]
        {
            return Err(AppError::new(
                "diagnosis_changed",
                "网络设置已变化，请重新诊断",
            ));
        }
        json(&results.into_inner().unwrap_or_else(|e| e.into_inner()))
    };
    let result = tokio::select! {
        _=cancel=>Err(AppError::new("diagnosis_cancelled","检查已取消")),
        result=tokio::time::timeout(Duration::from_secs(16),work)=>result.unwrap_or_else(|_|Err(AppError::new("diagnosis_timeout","检查超时"))),
    };
    let mut active = state.diagnosis.lock().await;
    if active.as_ref().is_some_and(|(id, _)| id == &run_id) {
        active.take();
    }
    result
}

async fn collect_takeover_view(service: &NetworkService) -> Result<serde_json::Value, AppError> {
    let signals = collect_takeover_signals(service).await?;
    Ok(compute_takeover_view(&signals))
}

pub(crate) async fn takeover_view_for_service(
    service: &NetworkService,
) -> Result<serde_json::Value, AppError> {
    collect_takeover_view(service).await
}

pub(crate) async fn apply_takeover_mode_for_service(
    service: &NetworkService,
    mode: &str,
) -> Result<(), AppError> {
    let target = parse_takeover_mode(mode)?;
    apply_takeover_mode_locked(service, target, false).await
}

#[tauri::command]
#[specta::specta]
pub async fn network_takeover_view(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let service_instance = service(&state)?;
    let view = collect_takeover_view(&service_instance).await?;
    json(&view)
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
/// Starting this way is always local-listener only; applying a takeover mode is
/// a separate explicit unified operation.
pub(crate) async fn set_gateway_connected(
    service: &NetworkService,
    enabled: bool,
    force_proxy: bool,
) -> Result<ConnectOutcome, AppError> {
    if enabled {
        let outcome = service.connect_local_only().await.map_err(to_app)?;
        return Ok(outcome);
    }
    let before = service.get_active_profile().map_err(to_app)?;
    let preserve = (
        before.inbound.system_proxy,
        before.inbound.transparent_enabled,
        before.inbound.tun_enabled,
    );
    // Stop dependent takeovers before the shared listener disappears.
    if service.owns_tun() {
        stop_tun(service).await?;
    }
    let transparent = service.transparent_status().await.map_err(to_app)?;
    let host = crate::app::transparent_host::status("").await;
    let host_state = field_str(&host, "connection_state");
    if transparent.bridge_running
        || matches!(
            host_state.as_str(),
            "connected" | "connecting" | "reasserting" | "disconnecting"
        )
    {
        stop_transparent_host(service).await?;
    }
    let mut outcome = service
        .set_connected(false, force_proxy)
        .await
        .map_err(to_app)?;
    // Stopping the proxy service pauses the configured selection without
    // forgetting it, except TUN stop clears its own intent: restore the
    // pre-stop intent flags after runtime cleanup succeeded.
    service
        .set_inbound_takeover_intents(preserve.0, preserve.1, preserve.2)
        .map_err(to_app)?;
    // Outcome warnings from the service remain truthful.
    if outcome.warnings.is_empty() && service.owns_tun() {
        outcome.warnings.push("TUN 接管资源尚未释放".to_owned());
    }
    Ok(outcome)
}

fn transparent_status_live(
    service: &muxlayer_network::service::TransparentStatus,
    host: &serde_json::Value,
) -> bool {
    service.enabled
        && service.gateway_ready
        && service.bridge_running
        && service.connected_clients > 0
        && field_str(host, "connection_state") == "connected"
}

async fn preflight_system_proxy(service: &NetworkService, force: bool) -> Result<(), AppError> {
    let status = service.system_proxy_status().await.map_err(to_app)?;
    let raw_state = serde_json::to_value(status.state)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    if !status.supported || raw_state == "unsupported" {
        return Err(AppError::new(
            "system_proxy_unsupported",
            "当前平台不支持系统代理接管",
        ));
    }
    if !status.owned && raw_state == "occupied" && !force {
        return Err(AppError::new(
            "system_proxy_occupied",
            "系统代理已被其他应用占用，请先确认是否覆盖",
        )
        .with_detail(status.detail));
    }
    Ok(())
}

async fn activate_transparent_extension(service: &NetworkService) -> Result<(), AppError> {
    let status = service.transparent_status().await.map_err(to_app)?;
    if !status.platform_supported {
        return Err(AppError::new(
            "platform_unsupported",
            "当前平台不支持 macOS 透明应用代理",
        ));
    }
    let host = crate::app::transparent_host::status("").await;
    if !field_bool(&host, "embedded") {
        return Err(transparent_host_error(
            "transparent_extension_missing",
            &serde_json::json!({"error": "extension_not_embedded"}),
        ));
    }
    if !field_bool(&host, "host_entitlement") {
        return Err(transparent_host_error(
            "transparent_entitlement_missing",
            &serde_json::json!({"error": "missing_entitlement"}),
        ));
    }
    if !host
        .get("system_extension_install_entitlement")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
    {
        return Err(transparent_host_error(
            "transparent_entitlement_missing",
            &serde_json::json!({"error": "missing_system_extension_entitlement"}),
        ));
    }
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
    Ok(())
}

async fn preflight_tun(service: &NetworkService) -> Result<(), AppError> {
    let status = service.tun_status().await.map_err(to_app)?;
    if !status.platform_supported {
        return Err(AppError::new(
            "platform_unsupported",
            "当前平台不支持原生 TUN",
        ));
    }
    #[cfg(debug_assertions)]
    if crate::app::dev_tun::enabled() {
        return Ok(());
    }
    let host = tun_host_status().await;
    let helper_state = field_str(&host, "helper_state");
    if !field_bool(&host, "embedded") {
        let (code, message) = match helper_state.as_str() {
            "not_installed" => (
                "tun_helper_not_installed",
                "尚未安装网络服务，请先点击“安装网络服务”",
            ),
            "version_mismatch" => (
                "tun_helper_version_mismatch",
                "网络服务版本与当前应用不一致，请重新安装网络服务",
            ),
            _ => (
                "tun_helper_unavailable",
                "网络服务当前不可用，请重新安装或检查系统服务",
            ),
        };
        let detail = first_text(&[
            field_trimmed(&host, "helper_detail"),
            field_trimmed(&host, "message"),
        ])
        .unwrap_or_else(|| helper_state.clone());
        return Err(AppError::new(code, message).with_detail(detail));
    }
    let coexistence = service.tun_coexistence_status().await.map_err(to_app)?;
    if let Some(finding) = coexistence.findings.iter().find(|finding| finding.blocking) {
        let detail = first_text(&[Some(finding.summary.clone()), finding.detail.clone()])
            .unwrap_or_default();
        return Err(AppError::new(
            "tun_coexistence_conflict",
            "当前网络环境与第三方 VPN 或既有路由存在冲突，未启用 TUN，原接管保持不变",
        )
        .with_detail(detail));
    }
    Ok(())
}

async fn release_active_runtime(service: &NetworkService) -> Result<(), AppError> {
    // Stop native TUN first: its helper restores routes/DNS before other
    // takeover state changes.
    let tun = service.tun_status().await.map_err(to_app)?;
    let tun_mode = serde_json::to_value(tun.mode_state)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    if service.owns_tun()
        || tun.bridge_running
        || (tun.platform_supported && tun_mode == "connected")
    {
        stop_tun(service).await?;
    }
    let transparent = service.transparent_status().await.map_err(to_app)?;
    let host = crate::app::transparent_host::status("").await;
    let host_state = field_str(&host, "connection_state");
    let host_active = matches!(
        host_state.as_str(),
        "connected" | "connecting" | "reasserting" | "disconnecting"
    );
    if transparent.bridge_running || host_active {
        stop_transparent_host(service).await?;
        service
            .set_transparent_enabled(false)
            .await
            .map_err(to_app)?;
    }
    let system = service.system_proxy_status().await.map_err(to_app)?;
    let system_state = serde_json::to_value(system.state)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    if system.owned || system_state == "active" {
        service
            .set_system_proxy(false, false)
            .await
            .map_err(to_app)?;
    }
    Ok(())
}

async fn ensure_gateway_local(service: &NetworkService) -> Result<(), AppError> {
    let center = service.proxy_center().await.map_err(to_app)?;
    if center.gateway.state == muxlayer_network::GatewayState::Running {
        return Ok(());
    }
    let outcome = service.connect_local_only().await.map_err(to_app)?;
    if outcome.status.state != muxlayer_network::GatewayState::Running {
        return Err(AppError::new(
            "gateway_start_incomplete",
            "代理服务未能启动，未能确认本地监听已就绪",
        ));
    }
    Ok(())
}

async fn wait_transparent_live(service: &NetworkService) -> Result<(), AppError> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(6);
    loop {
        let status = service.transparent_status().await.map_err(to_app)?;
        let host = crate::app::transparent_host::status("").await;
        if transparent_status_live(&status, &host) {
            return Ok(());
        }
        let connection = field_str(&host, "connection_state");
        let last_detail = serde_json::json!({
            "connection_state": connection,
            "connected_clients": status.connected_clients,
            "bridge_running": status.bridge_running,
            "gateway_ready": status.gateway_ready,
            "host_error": first_text(&[
                field_trimmed(&host, "last_error"),
                field_trimmed(&host, "error"),
                field_trimmed(&host, "message"),
            ]),
        });
        if tokio::time::Instant::now() >= deadline {
            return Err(AppError::new(
                "transparent_start_timeout",
                "透明应用代理启动超时，未能确认实际接管",
            )
            .with_detail(last_detail.to_string()));
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

async fn enable_transparent_after_activation(service: &NetworkService) -> Result<(), AppError> {
    check_transparent_start(service).await?;
    let status = service
        .set_transparent_enabled(true)
        .await
        .map_err(to_app)?;
    if let Err(error) = start_transparent_host_from_status(service, &status).await {
        let _ = service.set_transparent_enabled(false).await;
        return Err(error);
    }
    Ok(())
}

async fn verify_target_active(
    service: &NetworkService,
    target: TakeoverMode,
) -> Result<(), AppError> {
    match target {
        TakeoverMode::LocalProxy => {
            let view = collect_takeover_view(service).await?;
            if view["active_mode"].as_str() == Some("local_proxy") {
                Ok(())
            } else {
                Err(
                    AppError::new("takeover_verify_failed", "未能确认仅本地代理模式已就绪")
                        .with_detail(view.to_string()),
                )
            }
        }
        TakeoverMode::SystemProxy => {
            let center = service.proxy_center().await.map_err(to_app)?;
            if center.gateway.state == muxlayer_network::GatewayState::Running
                && center.system_proxy.owned
            {
                Ok(())
            } else {
                Err(
                    AppError::new("takeover_verify_failed", "未能确认系统代理实际接管")
                        .with_detail(center.system_proxy.detail),
                )
            }
        }
        TakeoverMode::Transparent => {
            wait_transparent_live(service).await?;
            let view = collect_takeover_view(service).await?;
            if view["active_mode"].as_str() == Some("transparent") {
                Ok(())
            } else {
                Err(
                    AppError::new("takeover_verify_failed", "未能确认透明应用代理实际接管")
                        .with_detail(view.to_string()),
                )
            }
        }
        TakeoverMode::Tun => {
            let tun = service.tun_status().await.map_err(to_app)?;
            let host = tun_host_status().await;
            let tun_mode = serde_json::to_value(tun.mode_state)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default();
            if tun_mode == "connected" && field_str(&host, "connection_state") == "connected" {
                Ok(())
            } else {
                Err(
                    AppError::new("takeover_verify_failed", "未能确认原生 TUN 实际接管")
                        .with_detail(
                            serde_json::json!({
                                "mode_state": tun.mode_state,
                                "mode_detail": tun.mode_detail,
                                "connection_state": field_str(&host, "connection_state"),
                            })
                            .to_string(),
                        ),
                )
            }
        }
    }
}

async fn rollback_switch(
    service: &NetworkService,
    previous_mode: &str,
    previous_gateway_running: bool,
    initial_intents: (bool, bool, bool),
) -> Result<(), AppError> {
    release_active_runtime(service).await?;
    service
        .set_inbound_takeover_intents(false, false, false)
        .map_err(to_app)?;
    match previous_mode {
        "system_proxy" => {
            ensure_gateway_local(service).await?;
            service
                .set_system_proxy(true, false)
                .await
                .map_err(to_app)?;
        }
        "transparent" => {
            ensure_gateway_local(service).await?;
            enable_transparent_after_activation(service).await?;
            wait_transparent_live(service).await?;
        }
        "tun" => {
            ensure_gateway_local(service).await?;
            start_tun(service).await?;
        }
        "local_proxy" => {
            ensure_gateway_local(service).await?;
        }
        _ => {
            if !previous_gateway_running {
                service.set_connected(false, false).await.map_err(to_app)?;
            } else {
                ensure_gateway_local(service).await?;
            }
        }
    }
    service
        .set_inbound_takeover_intents(initial_intents.0, initial_intents.1, initial_intents.2)
        .map_err(to_app)?;
    Ok(())
}

async fn rollback_and_merge(
    service: &NetworkService,
    previous_mode: &str,
    previous_gateway_running: bool,
    initial_intents: (bool, bool, bool),
    original: AppError,
) -> AppError {
    match rollback_switch(
        service,
        previous_mode,
        previous_gateway_running,
        initial_intents,
    )
    .await
    {
        Ok(()) => original,
        Err(rollback) => {
            let mut detail = format!("回滚到之前状态失败：{}", rollback.message);
            if let Some(rollback_detail) = rollback.detail {
                detail.push_str(&format!(
                    "（{}）",
                    rollback_detail.chars().take(400).collect::<String>()
                ));
            }
            if let Some(original_detail) = original.detail.clone() {
                detail.push_str(&format!(
                    "；原始错误：{}",
                    original_detail.chars().take(400).collect::<String>()
                ));
            }
            AppError::new(original.code.clone(), original.message.clone()).with_detail(detail)
        }
    }
}

async fn apply_takeover_mode_locked(
    service: &NetworkService,
    target: TakeoverMode,
    force_system_proxy: bool,
) -> Result<(), AppError> {
    let initial_view = collect_takeover_view(service).await?;
    let previous_mode = field_str(&initial_view, "active_mode");
    let previous_mode = if previous_mode.is_empty() {
        "none".to_owned()
    } else {
        previous_mode
    };
    let previous_gateway_running = field_bool(&initial_view["proxy_service"], "running");
    let profile = service.get_active_profile().map_err(to_app)?;
    let initial_intents = (
        profile.inbound.system_proxy,
        profile.inbound.transparent_enabled,
        profile.inbound.tun_enabled,
    );

    if target == TakeoverMode::LocalProxy {
        release_active_runtime(service).await?;
        if let Err(error) = service.set_inbound_takeover_intents(false, false, false) {
            return Err(rollback_and_merge(
                service,
                &previous_mode,
                previous_gateway_running,
                initial_intents,
                to_app(error),
            )
            .await);
        }
        if let Err(error) = ensure_gateway_local(service).await {
            return Err(rollback_and_merge(
                service,
                &previous_mode,
                previous_gateway_running,
                initial_intents,
                error,
            )
            .await);
        }
        return Ok(());
    }

    if previous_mode == target.as_str() && previous_gateway_running {
        let intents = match target {
            TakeoverMode::SystemProxy => (true, false, false),
            TakeoverMode::Transparent => (false, true, false),
            TakeoverMode::Tun => (false, false, true),
            TakeoverMode::LocalProxy => (false, false, false),
        };
        service
            .set_inbound_takeover_intents(intents.0, intents.1, intents.2)
            .map_err(to_app)?;
        return Ok(());
    }

    // Preflight before touching the previous takeover so permission/conflict
    // failures leave the current usable network untouched.
    let preflight = match target {
        TakeoverMode::SystemProxy => preflight_system_proxy(service, force_system_proxy).await,
        TakeoverMode::Transparent => activate_transparent_extension(service).await,
        TakeoverMode::Tun => preflight_tun(service).await,
        TakeoverMode::LocalProxy => Ok(()),
    };
    preflight?;

    if let Err(error) = release_active_runtime(service).await {
        let still_active = collect_takeover_view(service)
            .await
            .ok()
            .and_then(|view| view["active_mode"].as_str().map(str::to_owned))
            .unwrap_or_default();
        if still_active == previous_mode {
            return Err(error);
        }
        return Err(rollback_and_merge(
            service,
            &previous_mode,
            previous_gateway_running,
            initial_intents,
            error,
        )
        .await);
    }
    if let Err(error) = service.set_inbound_takeover_intents(false, false, false) {
        return Err(rollback_and_merge(
            service,
            &previous_mode,
            previous_gateway_running,
            initial_intents,
            to_app(error),
        )
        .await);
    }
    if let Err(error) = ensure_gateway_local(service).await {
        return Err(rollback_and_merge(
            service,
            &previous_mode,
            previous_gateway_running,
            initial_intents,
            error,
        )
        .await);
    }
    let applied = match target {
        TakeoverMode::SystemProxy => service
            .set_system_proxy(true, force_system_proxy)
            .await
            .map(|_| ())
            .map_err(to_app),
        TakeoverMode::Transparent => enable_transparent_after_activation(service).await,
        TakeoverMode::Tun => start_tun(service).await.map(|_| ()),
        TakeoverMode::LocalProxy => Ok(()),
    };
    if let Err(error) = applied {
        return Err(rollback_and_merge(
            service,
            &previous_mode,
            previous_gateway_running,
            initial_intents,
            error,
        )
        .await);
    }
    if let Err(error) = verify_target_active(service, target).await {
        return Err(rollback_and_merge(
            service,
            &previous_mode,
            previous_gateway_running,
            initial_intents,
            error,
        )
        .await);
    }
    let intents = match target {
        TakeoverMode::SystemProxy => (true, false, false),
        TakeoverMode::Transparent => (false, true, false),
        TakeoverMode::Tun => (false, false, true),
        TakeoverMode::LocalProxy => (false, false, false),
    };
    if let Err(error) = service.set_inbound_takeover_intents(intents.0, intents.1, intents.2) {
        return Err(rollback_and_merge(
            service,
            &previous_mode,
            previous_gateway_running,
            initial_intents,
            to_app(error),
        )
        .await);
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn network_apply_takeover_mode(
    mode: String,
    force: bool,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let target = parse_takeover_mode(&mode)?;
    let _guard = state.lifecycle.lock().await;
    let service_instance = service(&state)?;
    apply_takeover_mode_locked(&service_instance, target, force).await?;
    let view = collect_takeover_view(&service_instance).await?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub async fn network_retry_recovery(state: State<'_, NetworkManager>) -> Result<String, AppError> {
    let _guard = state.lifecycle.lock().await;
    let service_instance = service(&state)?;
    let system = service_instance
        .system_proxy_status()
        .await
        .map_err(to_app)?;
    let raw_state = serde_json::to_value(system.state)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    if raw_state == "overridden" {
        return Err(AppError::new(
            "network_recovery_conflict",
            "当前系统网络设置已被其他应用修改，MuxLayer 不会覆盖；请检查后运行系统恢复脚本",
        ));
    }
    if system.recovery_pending || system.pending_restore {
        service_instance
            .set_system_proxy(false, false)
            .await
            .map_err(to_app)?;
    }
    let view = collect_takeover_view(&service_instance).await?;
    json(&view)
}

#[tauri::command]
#[specta::specta]
pub async fn network_open_extension_settings() -> Result<(), AppError> {
    let status = tokio::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.LoginItems-Settings.extension")
        .status()
        .await
        .map_err(|error| {
            AppError::new("system_settings_unavailable", "无法打开系统设置")
                .with_detail(error.to_string())
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(
            AppError::new("system_settings_unavailable", "无法打开系统设置")
                .with_detail(format!("open exit status {status}")),
        )
    }
}

async fn current_os_user() -> Result<String, AppError> {
    if let Ok(output) = tokio::process::Command::new("/usr/bin/id")
        .arg("-un")
        .output()
        .await
    {
        if output.status.success() {
            let name = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !name.is_empty() {
                return Ok(name);
            }
        }
    }
    std::env::var("USER").map_err(|_| {
        AppError::new(
            "tun_helper_install_invalid",
            "无法确认当前桌面用户，不能安装网络服务",
        )
    })
}

#[tauri::command]
#[specta::specta]
pub async fn network_install_tun_helper(
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let _guard = state.lifecycle.lock().await;
    let service_instance = service(&state)?;
    let tun = service_instance.tun_status().await.map_err(to_app)?;
    if service_instance.owns_tun() || tun.bridge_running {
        return Err(AppError::new(
            "tun_helper_install_busy",
            "请先停止 TUN 接管，再安装或更新网络服务",
        ));
    }
    let executable = std::env::current_exe().map_err(|error| {
        AppError::new("tun_helper_bundle_invalid", "无法定位当前应用")
            .with_detail(error.to_string())
    })?;
    let (helper, script) = tun_helper_install_paths(&executable)?;
    let helper_meta = std::fs::symlink_metadata(&helper).map_err(|error| {
        AppError::new(
            "tun_helper_bundle_invalid",
            "当前应用未内置可安装的网络服务",
        )
        .with_detail(error.to_string())
    })?;
    if !helper_meta.file_type().is_file() {
        return Err(AppError::new(
            "tun_helper_bundle_invalid",
            "当前应用内置的网络服务文件不安全",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if helper_meta.permissions().mode() & 0o111 == 0 {
            return Err(AppError::new(
                "tun_helper_bundle_invalid",
                "当前应用内置的网络服务文件不可执行",
            ));
        }
    }
    let script_meta = std::fs::symlink_metadata(&script).map_err(|error| {
        AppError::new("tun_helper_bundle_invalid", "当前应用缺少网络服务安装脚本")
            .with_detail(error.to_string())
    })?;
    if !script_meta.file_type().is_file() || script_meta.len() > 512 * 1024 {
        return Err(AppError::new(
            "tun_helper_bundle_invalid",
            "当前应用内置的网络服务安装脚本无效",
        ));
    }
    let user = current_os_user().await?;
    let applescript = build_admin_install_applescript(&script, &helper, &user)?;
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(300),
        tokio::process::Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(&applescript)
            .output(),
    )
    .await
    .map_err(|_| AppError::new("tun_helper_install_failed", "安装网络服务超时"))?
    .map_err(|error| {
        AppError::new("tun_helper_install_failed", "无法启动管理员授权安装")
            .with_detail(error.to_string())
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let combined = if stderr.trim().is_empty() {
            stdout
        } else if stdout.trim().is_empty() {
            stderr
        } else {
            format!("{stdout}\n{stderr}")
        };
        return Err(install_failure(
            &format!("osascript exit {}", output.status.code().unwrap_or(-1)),
            &combined,
        ));
    }
    // Re-detect the real host state: success of the installer exit is never
    // treated as availability until the helper responds as ready.
    let host = tun_host_status().await;
    if field_str(&host, "helper_state") != "ready" || !field_bool(&host, "embedded") {
        let detail = first_text(&[
            field_trimmed(&host, "helper_detail"),
            field_trimmed(&host, "message"),
            field_trimmed(&host, "last_error"),
        ])
        .unwrap_or_else(|| {
            serde_json::json!({"helper_state": field_str(&host, "helper_state")}).to_string()
        });
        return Err(AppError::new(
            "tun_helper_install_unverified",
            "安装脚本已完成，但未能确认网络服务就绪",
        )
        .with_detail(detail));
    }
    json(&host)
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
    let _guard = state.lifecycle.lock().await;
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
            let helper_state = field_str(&host, "helper_state");
            let (code, message) = match helper_state.as_str() {
                "not_installed" => (
                    "tun_helper_not_installed",
                    "尚未安装网络服务，请先点击“安装网络服务”",
                ),
                "version_mismatch" => (
                    "tun_helper_version_mismatch",
                    "网络服务版本与当前应用不一致，请重新安装网络服务",
                ),
                _ => (
                    "tun_helper_unavailable",
                    "网络服务当前不可用，请重新安装或检查系统服务",
                ),
            };
            let detail = first_text(&[
                field_trimmed(&host, "helper_detail"),
                field_trimmed(&host, "message"),
                field_trimmed(&host, "last_error"),
            ])
            .unwrap_or(helper_state);
            return Err(AppError::new(code, message).with_detail(detail));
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
        "user_approval_required" | "needs_user_approval" => {
            return AppError::new(
                "transparent_approval_required",
                "需要在系统设置中批准 MuxLayer 的网络扩展",
            );
        }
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
fn merge_json_fields(payload: &mut serde_json::Value, fields: &serde_json::Value) {
    if let (Some(target), Some(extra)) = (payload.as_object_mut(), fields.as_object()) {
        for (key, value) in extra {
            target.insert(key.clone(), value.clone());
        }
    }
}

#[cfg(target_os = "macos")]
async fn native_tun_host_status(
    client: &muxlayer_network::native_tun::HelperClient,
) -> serde_json::Value {
    let bundled = std::env::current_exe().ok().and_then(|executable| {
        executable
            .parent()
            .map(|dir| dir.join("muxlayer-tun-helper"))
    });
    let identity = tokio::task::spawn_blocking(move || {
        muxlayer_network::native_tun::probe_helper_identity(
            bundled.as_deref(),
            std::path::Path::new(muxlayer_network::native_tun::INSTALLED_HELPER_PATH),
        )
    })
    .await
    .unwrap_or_default();
    let result = muxlayer_network::native_tun::helper_status(client).await;
    let availability = muxlayer_network::native_tun::classify_helper_availability(
        result.is_ok(),
        result.as_ref().ok().map(|status| status.version),
        &identity,
    );
    let fields = serde_json::json!({
        "helper_state": availability.state,
        "helper_bundled_present": availability.bundled_present,
        "helper_installed_present": availability.installed_present,
        "helper_installable": availability.installable,
        "helper_detail": availability.detail,
        "helper_identity": {
            "bundled_trusted": identity.bundled.trusted,
            "bundled_cdhash": identity.bundled.cdhash,
            "installed_trusted": identity.installed.trusted,
            "installed_file_secure": identity.installed_file_secure,
            "installed_cdhash": identity.installed.cdhash,
            "helper_job_configured": identity.helper_job.configured,
            "helper_job_running": identity.helper_job.running,
            "watchdog_job_configured": identity.watchdog_job.configured,
            "watchdog_job_running": identity.watchdog_job.running,
            "helper_runtime_trusted": identity.helper_runtime.trusted,
            "watchdog_runtime_trusted": identity.watchdog_runtime.trusted,
            "detail": identity.detail,
        },
    });
    match result {
        Ok(status) if availability.state == "ready" => {
            let mut payload = serde_json::json!({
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
            });
            merge_json_fields(&mut payload, &fields);
            payload
        }
        Ok(status) => {
            // A responding helper that does not match this app build is not
            // usable, but its active transaction/recovery evidence is still
            // surfaced truthfully for diagnostics.
            let mut payload = serde_json::json!({
                "ok": false,
                "error": if availability.state == "version_mismatch" {
                    "native_tun_helper_version_mismatch"
                } else {
                    "native_tun_helper_unavailable"
                },
                "message": availability.detail.clone().unwrap_or_else(|| "网络服务与当前应用不一致".to_owned()),
                "provider": "native_utun",
                "simulated": false,
                "embedded": false,
                "host_entitlement": false,
                "system_extension_install_entitlement": false,
                "activation_state": "unavailable",
                "configured": status.active,
                "enabled": status.active,
                "connection_state": if status.active { "connected" } else { "disconnected" },
                "ifname": status.ifname,
                "mtu": status.mtu,
                "journal_pending": status.journal_pending,
                "last_recovery": status.last_recovery,
                "health_state": status.health_state,
                "health_detail": status.health_detail,
                "health_consecutive_failures": status.health_consecutive_failures,
            });
            merge_json_fields(&mut payload, &fields);
            payload
        }
        Err(error) => {
            let mut payload = serde_json::json!({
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
            });
            merge_json_fields(&mut payload, &fields);
            payload
        }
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
    activate_transparent_extension(&service_instance).await?;
    // The host status request may have waited on macOS. Check again before authorization.
    check_transparent_start(&service_instance).await?;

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
pub async fn network_restart_app(
    policy_id: String,
    state: State<'_, NetworkManager>,
) -> Result<String, AppError> {
    let result = service(&state)?
        .restart_app(&policy_id)
        .await
        .map_err(to_app)?;
    json(&result)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TakeoverMode {
    LocalProxy,
    SystemProxy,
    Transparent,
    Tun,
}

impl TakeoverMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::LocalProxy => "local_proxy",
            Self::SystemProxy => "system_proxy",
            Self::Transparent => "transparent",
            Self::Tun => "tun",
        }
    }
}

pub(crate) fn parse_takeover_mode(value: &str) -> Result<TakeoverMode, AppError> {
    match value {
        "local_proxy" => Ok(TakeoverMode::LocalProxy),
        "system_proxy" => Ok(TakeoverMode::SystemProxy),
        "transparent" => Ok(TakeoverMode::Transparent),
        "tun" => Ok(TakeoverMode::Tun),
        _ => Err(AppError::new("takeover_mode_invalid", "未知的网络接管方式")),
    }
}

fn field_bool(object: &serde_json::Value, key: &str) -> bool {
    object.get(key).and_then(|value| value.as_bool()) == Some(true)
}

fn field_str(object: &serde_json::Value, key: &str) -> String {
    object
        .get(key)
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_owned()
}

fn field_trimmed(object: &serde_json::Value, key: &str) -> Option<String> {
    let value = field_str(object, key);
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn first_text(candidates: &[Option<String>]) -> Option<String> {
    candidates.iter().find_map(|value| value.clone())
}

/// Derive the unified takeover view from one backend snapshot. The result is
/// purely a projection of live evidence: an installed extension, a running
/// process or a persisted intent never by itself marks a mode as active.
pub(crate) fn compute_takeover_view(signals: &serde_json::Value) -> serde_json::Value {
    let gateway = &signals["gateway"];
    let inbound = &signals["inbound"];
    let system = &signals["system_proxy"];
    let transparent_service = &signals["transparent_service"];
    let transparent_host = &signals["transparent_host"];
    let tun_service = &signals["tun_service"];
    let tun_host = &signals["tun_host"];

    let gateway_state = field_str(gateway, "state");
    let gateway_running = gateway_state == "running";
    let gateway_listen = gateway
        .get("listen")
        .filter(|value| !value.is_null())
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let auto_connect = field_bool(signals, "auto_connect");

    let system_owned = field_bool(system, "owned");
    let system_recovery_pending = field_bool(system, "recovery_pending");
    let transparent_live = field_bool(transparent_service, "enabled")
        && field_bool(transparent_host, "identity_match")
        && !transparent_approval_pending(transparent_host)
        && !matches!(
            field_str(transparent_host, "activation_state").as_str(),
            "will_activate_after_reboot" | "deactivation_pending_reboot"
        )
        && field_bool(transparent_service, "bridge_running")
        && field_bool(transparent_service, "gateway_ready")
        && transparent_service
            .get("connected_clients")
            .and_then(|value| value.as_u64())
            .unwrap_or(0)
            > 0
        && field_str(transparent_host, "connection_state") == "connected";
    let tun_enabled_status = field_bool(tun_service, "enabled");
    let tun_mode_state = field_str(tun_service, "mode_state");
    let tun_simulated = field_bool(tun_host, "simulated");
    let tun_live = !tun_simulated
        && tun_enabled_status
        && field_bool(tun_service, "bridge_running")
        && tun_mode_state == "connected"
        && field_str(tun_host, "connection_state") == "connected";

    let active_mode = if system_owned {
        "system_proxy"
    } else if transparent_live {
        "transparent"
    } else if tun_live {
        "tun"
    } else if gateway_running {
        "local_proxy"
    } else {
        "none"
    };
    let configured_from_flags = if field_bool(inbound, "transparent_enabled") {
        "transparent"
    } else if field_bool(inbound, "tun_enabled") {
        "tun"
    } else if field_bool(inbound, "system_proxy") {
        "system_proxy"
    } else {
        "local_proxy"
    };
    let configured_mode = if matches!(active_mode, "system_proxy" | "transparent" | "tun") {
        active_mode
    } else {
        configured_from_flags
    };

    // ── system proxy card ──
    let system_supported = field_bool(system, "supported");
    let system_raw_state = field_str(system, "state");
    let system_detail = field_trimmed(system, "detail").or_else(|| {
        system
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(|value| value.as_str())
            .map(str::to_owned)
    });
    let (system_mode_state, system_available) =
        if !system_supported || system_raw_state == "unsupported" {
            ("unsupported", false)
        } else if system_owned {
            ("active", true)
        } else if system_raw_state == "occupied" || system_raw_state == "overridden" {
            ("conflict", false)
        } else if system_raw_state == "failed" {
            ("error", false)
        } else if !gateway_running {
            ("service_stopped", true)
        } else {
            ("ready", true)
        };

    // ── transparent app proxy card ──
    let transparent_platform = field_bool(transparent_service, "platform_supported");
    let transparent_intent = field_bool(transparent_service, "enabled");
    let transparent_bridge = field_bool(transparent_service, "bridge_running");
    let transparent_gateway_ready = field_bool(transparent_service, "gateway_ready");
    let transparent_activation = {
        let value = field_str(transparent_host, "activation_state");
        if value.is_empty() {
            "unknown".to_owned()
        } else {
            value
        }
    };
    let transparent_connection = field_str(transparent_host, "connection_state");
    let transparent_embedded = field_bool(transparent_host, "embedded");
    let transparent_host_entitlement = field_bool(transparent_host, "host_entitlement");
    let transparent_install_entitlement = transparent_host
        .get("system_extension_install_entitlement")
        .and_then(|value| value.as_bool())
        .unwrap_or(transparent_host_entitlement);
    let identity_match = transparent_host
        .get("identity_match")
        .and_then(|value| value.as_bool());
    let installed_found = field_bool(transparent_host, "installed_found");
    let transparent_configured = field_bool(transparent_host, "configured");
    let transparent_enabled_host = field_bool(transparent_host, "enabled");
    let transparent_host_error = first_text(&[
        field_trimmed(transparent_host, "last_error"),
        field_trimmed(transparent_host, "error"),
        field_trimmed(transparent_host, "message"),
    ]);
    let reboot_required = matches!(
        transparent_activation.as_str(),
        "will_activate_after_reboot" | "deactivation_pending_reboot"
    );
    let (
        transparent_mode_state,
        transparent_available,
        transparent_requires_approval,
        transparent_starting,
    ) = if !transparent_platform {
        ("unsupported", false, false, false)
    } else if !transparent_embedded {
        ("unsupported_build", false, false, false)
    } else if !transparent_host_entitlement || !transparent_install_entitlement {
        ("permission_missing", false, false, false)
    } else if reboot_required {
        ("reboot_required", false, false, false)
    } else if transparent_activation == "requesting" {
        ("starting", false, false, true)
    } else if transparent_approval_pending(transparent_host) {
        ("needs_approval", false, true, false)
    } else if identity_match == Some(false) && installed_found {
        ("outdated", true, false, false)
    } else if !transparent_configured
        && !transparent_enabled_host
        && !installed_found
        && identity_match != Some(true)
        && transparent_activation != "activated"
    {
        ("not_installed", true, false, false)
    } else if transparent_live {
        ("active", true, false, false)
    } else if transparent_intent {
        if transparent_connection == "connecting" || transparent_connection == "reasserting" {
            ("starting", false, false, true)
        } else if !transparent_gateway_ready {
            ("service_stopped", true, false, false)
        } else if transparent_bridge
            && (transparent_connection == "disconnected"
                // The first approved installation has no saved manager until
                // we start it. A preferences read failure is not approval.
                || (transparent_connection == "unconfigured"
                    && identity_match == Some(true)
                    && !transparent_configured
                    && transparent_host.get("load_error").is_none()))
        {
            ("ready", true, false, false)
        } else if transparent_bridge {
            ("error", true, false, false)
        } else {
            ("ready", true, false, false)
        }
    } else if !transparent_gateway_ready {
        ("service_stopped", true, false, false)
    } else {
        ("ready", true, false, false)
    };
    let transparent_detail = match transparent_mode_state {
        "error" | "needs_approval" => first_text(&[
            transparent_host_error.clone(),
            field_trimmed(transparent_service, "detail"),
        ]),
        "unsupported" => field_trimmed(transparent_service, "detail"),
        _ => None,
    };

    // ── native TUN card ──
    let tun_platform = field_bool(tun_service, "platform_supported");
    let tun_gateway_ready = field_bool(tun_service, "gateway_ready");
    let tun_mode_detail = field_trimmed(tun_service, "mode_detail");
    let mut helper_state = field_str(tun_host, "helper_state");
    if helper_state.is_empty() {
        helper_state = if tun_simulated || field_bool(tun_host, "embedded") {
            "ready".to_owned()
        } else {
            "unavailable".to_owned()
        };
    }
    let helper_installable = field_bool(tun_host, "helper_installable");
    let helper_detail = first_text(&[
        field_trimmed(tun_host, "helper_detail"),
        field_trimmed(tun_host, "message"),
        field_trimmed(tun_host, "last_error"),
    ]);
    let helper_blocked = !tun_simulated
        && matches!(
            helper_state.as_str(),
            "not_installed" | "version_mismatch" | "unavailable"
        );
    let (tun_mode_state_view, tun_available, tun_installable, _tun_starting) = if !tun_platform {
        ("unsupported", false, false, false)
    } else if helper_blocked {
        (
            match helper_state.as_str() {
                "not_installed" => "not_installed",
                "version_mismatch" => "version_mismatch",
                _ => "unavailable",
            },
            false,
            helper_installable,
            false,
        )
    } else if tun_simulated
        && (tun_enabled_status
            || tun_mode_state != "disconnected"
            || field_str(tun_host, "connection_state") == "connected")
    {
        ("simulated", true, false, false)
    } else if tun_mode_state == "conflict" {
        ("conflict", false, false, false)
    } else if tun_live {
        ("active", true, false, false)
    } else if matches!(
        tun_mode_state.as_str(),
        "starting" | "recovering" | "stopping"
    ) {
        (
            tun_mode_state.as_str(),
            false,
            false,
            tun_mode_state == "starting" || tun_mode_state == "recovering",
        )
    } else if tun_mode_state == "error" {
        ("error", true, false, false)
    } else if !tun_gateway_ready {
        ("service_stopped", true, false, false)
    } else {
        ("ready", true, false, false)
    };
    let tun_detail = match tun_mode_state_view {
        "conflict" | "error" | "not_installed" | "version_mismatch" | "unavailable" => {
            first_text(&[
                helper_detail.clone(),
                tun_mode_detail.clone(),
                field_trimmed(tun_service, "detail"),
            ])
        }
        "unsupported" => field_trimmed(tun_service, "detail"),
        _ => None,
    };

    let starting_mode = if matches!(tun_mode_state.as_str(), "starting" | "recovering") {
        Some("tun")
    } else if transparent_starting && (transparent_intent || transparent_activation == "requesting")
    {
        Some("transparent")
    } else {
        None
    };
    let transitional = starting_mode.is_some()
        || tun_mode_state == "stopping"
        || transparent_activation == "requesting"
        || matches!(
            transparent_connection.as_str(),
            "connecting" | "reasserting" | "disconnecting"
        );

    // ── recovery state (system proxy journal, TUN watchdog, transparent) ──
    let system_raw_state = system_raw_state.as_str();
    let system_overridden = system_raw_state == "overridden";
    let tun_health = field_str(tun_host, "health_state");
    let tun_health_detail = field_trimmed(tun_host, "health_detail");
    let tun_last_recovery = field_trimmed(tun_host, "last_recovery");
    let tun_journal_pending = field_bool(tun_host, "journal_pending");
    let tun_recovery_conflict = tun_health == "recovery_conflict"
        || tun_last_recovery.as_deref().is_some_and(|detail| {
            detail.starts_with("cleanup_conflicts=") || detail.starts_with("recovery_conflicts=")
        });
    let tun_recovery_completed = tun_health == "recovered"
        || tun_last_recovery.as_deref().is_some_and(|detail| {
            detail.starts_with("cleanup: removed=") || detail.starts_with("recovered: removed=")
        });
    let tun_recovering = !tun_simulated
        && tun_health != "recovery_failed"
        && !tun_recovery_conflict
        && (tun_health == "recovering"
            || tun_mode_state == "recovering"
            || (tun_journal_pending && tun_mode_state != "error"));
    let tun_recovery_failed = !tun_simulated
        && !tun_recovering
        && !tun_recovery_conflict
        && (tun_health == "recovery_failed"
            || tun_mode_state == "error"
            || (tun_journal_pending && !tun_recovery_completed));

    let (recovery_state, recovery_can_retry, recovery_detail) =
        if system_recovery_pending && !system_overridden {
            ("failed", true, system_detail.clone())
        } else if system_overridden {
            ("conflict", false, system_detail.clone())
        } else if system_raw_state == "failed" {
            ("failed", false, system_detail.clone())
        } else if tun_recovery_conflict {
            (
                "conflict",
                false,
                first_text(&[tun_health_detail.clone(), tun_last_recovery.clone()]),
            )
        } else if tun_health == "recovery_failed" {
            (
                "failed",
                false,
                first_text(&[
                    tun_health_detail.clone(),
                    tun_last_recovery.clone(),
                    tun_mode_detail.clone(),
                ]),
            )
        } else if tun_recovering {
            (
                "recovering",
                false,
                first_text(&[tun_health_detail.clone(), tun_last_recovery.clone()]),
            )
        } else if tun_recovery_failed {
            (
                "failed",
                false,
                first_text(&[
                    tun_health_detail.clone(),
                    tun_mode_detail.clone(),
                    tun_last_recovery.clone(),
                ]),
            )
        } else if tun_recovery_completed && tun_health == "recovered" {
            (
                "done",
                false,
                first_text(&[tun_health_detail.clone(), tun_last_recovery.clone()]),
            )
        } else if matches!(
            tun_health.as_str(),
            "health_anomaly" | "external_outage" | "third_party_change"
        ) {
            ("needs_action", false, tun_health_detail.clone())
        } else if tun_recovery_completed {
            (
                "done",
                false,
                first_text(&[tun_health_detail.clone(), tun_last_recovery.clone()]),
            )
        } else if system_owned || transparent_live || tun_live {
            ("ready", false, None)
        } else {
            ("idle", false, None)
        };

    let transparent_installed_version = transparent_host
        .get("installed_version")
        .filter(|value| !value.is_null())
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let transparent_embedded_version = transparent_host
        .get("embedded_version")
        .filter(|value| !value.is_null())
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let transparent_identity_state = transparent_host
        .get("identity_state")
        .filter(|value| !value.is_null())
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    serde_json::json!({
        "proxy_service": {
            "running": gateway_running,
            "state": gateway_state,
            "listen": gateway_listen,
            "auto_connect": auto_connect,
        },
        "active_mode": active_mode,
        "configured_mode": configured_mode,
        "transitional": transitional,
        "starting_mode": starting_mode,
        "modes": {
            "local_proxy": {
                "available": true,
                "state": if gateway_running { "ready" } else { "service_stopped" },
                "detail": serde_json::Value::Null,
            },
            "system_proxy": {
                "available": system_available,
                "state": system_mode_state,
                "detail": system_detail,
                "raw_state": system_raw_state,
                "supported": system_supported,
            },
            "transparent": {
                "available": transparent_available,
                "state": transparent_mode_state,
                "requires_approval": transparent_requires_approval,
                "detail": transparent_detail,
                "identity_state": transparent_identity_state,
                "installed_version": transparent_installed_version,
                "embedded_version": transparent_embedded_version,
            },
            "tun": {
                "available": tun_available,
                "state": tun_mode_state_view,
                "installable": tun_installable,
                "helper_state": helper_state,
                "bundled_present": field_bool(tun_host, "helper_bundled_present"),
                "installed_present": field_bool(tun_host, "helper_installed_present"),
                "simulated": tun_simulated,
                "detail": tun_detail,
            },
        },
        "recovery": {
            "state": recovery_state,
            "can_retry": recovery_can_retry,
            "detail": recovery_detail,
        },
    })
}

pub(crate) fn tun_helper_install_paths(
    executable: &std::path::Path,
) -> Result<(std::path::PathBuf, std::path::PathBuf), AppError> {
    use std::path::Component;
    let clean_absolute = executable.is_absolute()
        && executable
            .components()
            .all(|component| matches!(component, Component::RootDir | Component::Normal(_)));
    if !clean_absolute {
        return Err(AppError::new("tun_helper_bundle_invalid", "应用包结构无效"));
    }
    let macos_dir = executable
        .parent()
        .ok_or_else(|| AppError::new("tun_helper_bundle_invalid", "应用包结构无效"))?;
    if macos_dir.file_name().and_then(|name| name.to_str()) != Some("MacOS") {
        return Err(AppError::new("tun_helper_bundle_invalid", "应用包结构无效"));
    }
    let contents_dir = macos_dir
        .parent()
        .ok_or_else(|| AppError::new("tun_helper_bundle_invalid", "应用包结构无效"))?;
    if contents_dir.file_name().and_then(|name| name.to_str()) != Some("Contents") {
        return Err(AppError::new("tun_helper_bundle_invalid", "应用包结构无效"));
    }
    Ok((
        macos_dir.join("muxlayer-tun-helper"),
        contents_dir
            .join("Resources")
            .join("scripts")
            .join("install-muxlayer-tun-helper.sh"),
    ))
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn applescript_string_literal(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn validate_install_user(user: &str) -> Result<(), AppError> {
    let valid = !user.is_empty()
        && user.len() <= 64
        && user != "root"
        && !user.starts_with('-')
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    if valid {
        Ok(())
    } else {
        Err(AppError::new(
            "tun_helper_install_invalid",
            "无法确认当前桌面用户，不能安装网络服务",
        ))
    }
}

pub(crate) fn build_admin_install_applescript(
    script: &std::path::Path,
    helper: &std::path::Path,
    user: &str,
) -> Result<String, AppError> {
    validate_install_user(user)?;
    let safe_path = |path: &std::path::Path| -> Result<String, AppError> {
        if !path.is_absolute()
            || path.components().any(|component| {
                !matches!(
                    component,
                    std::path::Component::RootDir | std::path::Component::Normal(_)
                )
            })
        {
            return Err(AppError::new("tun_helper_install_invalid", "安装路径无效"));
        }
        let text = path
            .to_str()
            .ok_or_else(|| AppError::new("tun_helper_install_invalid", "安装路径无效"))?;
        if text.is_empty() || text.chars().any(char::is_control) {
            return Err(AppError::new("tun_helper_install_invalid", "安装路径无效"));
        }
        Ok(text.to_owned())
    };
    let script = safe_path(script)?;
    let helper = safe_path(helper)?;
    let shell_command = format!(
        "/bin/bash {} {} --user {}",
        shell_quote(&script),
        shell_quote(&helper),
        shell_quote(user)
    );
    Ok(format!(
        "do shell script {} with administrator privileges",
        applescript_string_literal(&shell_command)
    ))
}

pub(crate) fn install_failure(error: &str, output: &str) -> AppError {
    if output.contains("(-128)") || output.to_ascii_lowercase().contains("user canceled") {
        return AppError::new("tun_helper_install_cancelled", "已取消管理员授权");
    }
    let normalized: String = output.split_whitespace().collect::<Vec<_>>().join(" ");
    let detail: String = if normalized.is_empty() {
        error.chars().take(400).collect()
    } else {
        normalized.chars().take(400).collect()
    };
    AppError::new("tun_helper_install_failed", "安装网络服务失败").with_detail(detail)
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
    async fn transparent_restore_never_installs_an_unapproved_extension() {
        let lifecycle = tokio::sync::Mutex::new(());
        let status = super::TransparentStatus {
            platform_supported: true,
            enabled: true,
            bridge_running: true,
            gateway_ready: true,
            socket_path: None,
            protocol_version: 1,
            peer_requirement_configured: true,
            connected_clients: 0,
            detail: None,
            bridge: None,
        };
        let host = serde_json::json!({"embedded":true,"host_entitlement":true,"connection_state":"disconnected","activation_state":"needs_user_approval"});
        assert!(
            super::pending_transparent_restore(&lifecycle, async { Ok(status) }, async { host })
                .await
                .is_none()
        );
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
                "identity_match":true, "configured":true,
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

#[cfg(test)]
mod takeover_contract_tests {
    use super::*;

    fn signals() -> serde_json::Value {
        serde_json::json!({
            "gateway": {"state": "running", "listen": "127.0.0.1:5353"},
            "auto_connect": false,
            "inbound": {"system_proxy": false, "transparent_enabled": false, "tun_enabled": false},
            "system_proxy": {"supported": true, "state": "disabled", "owned": false, "pending_restore": false, "recovery_pending": false, "detail": ""},
            "transparent_service": {"platform_supported": true, "enabled": false, "bridge_running": false, "gateway_ready": true, "connected_clients": 0},
            "transparent_host": {"ok": true, "embedded": true, "host_entitlement": true, "system_extension_install_entitlement": true, "activation_state": "activated", "configured": true, "enabled": true, "connection_state": "disconnected", "identity_match": true, "installed_found": true, "identity_state": "match"},
            "tun_service": {"platform_supported": true, "enabled": false, "bridge_running": false, "gateway_ready": true, "mode_state": "disconnected", "mode_detail": null},
            "tun_host": {"ok": true, "embedded": true, "host_entitlement": true, "connection_state": "disconnected", "helper_state": "ready", "helper_bundled_present": true, "helper_installed_present": true, "helper_installable": false, "simulated": false}
        })
    }

    fn mode<'a>(view: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
        &view["modes"][name]
    }

    #[test]
    fn rejects_unknown_takeover_modes() {
        assert_eq!(
            parse_takeover_mode("local_proxy").unwrap(),
            TakeoverMode::LocalProxy
        );
        assert_eq!(
            parse_takeover_mode("system_proxy").unwrap(),
            TakeoverMode::SystemProxy
        );
        assert_eq!(
            parse_takeover_mode("transparent").unwrap(),
            TakeoverMode::Transparent
        );
        assert_eq!(parse_takeover_mode("tun").unwrap(), TakeoverMode::Tun);
        assert_eq!(
            parse_takeover_mode("transparent;rm").unwrap_err().code,
            "takeover_mode_invalid"
        );
        assert_eq!(
            parse_takeover_mode("").unwrap_err().code,
            "takeover_mode_invalid"
        );
    }

    #[test]
    fn diagnosis_distinguishes_off_permissions_and_unverified_routes() {
        let mut input = signals();
        assert_eq!(automatic_check(&input).state, DiagnosisState::Skipped);
        input["inbound"]["transparent_enabled"] = true.into();
        input["transparent_host"]["activation_state"] = "needs_user_approval".into();
        assert_eq!(automatic_check(&input).action, Some("extensions"));
        let mut input = signals();
        input["inbound"]["system_proxy"] = true.into();
        input["system_proxy"]["owned"] = true.into();
        input["system_proxy"]["state"] = "active".into();
        input["system_proxy"]["endpoints"] =
            serde_json::json!([{"protocol":"http","enabled":true,"host":"127.0.0.1","port":9999}]);
        assert_ne!(automatic_check(&input).state, DiagnosisState::Normal);
        input["system_proxy"]["endpoints"][0]["port"] = 5353.into();
        assert_eq!(automatic_check(&input).state, DiagnosisState::Normal);
    }

    #[test]
    fn local_running_service_is_truthful_and_not_claimed_as_takeover() {
        let view = compute_takeover_view(&signals());
        assert_eq!(view["active_mode"], "local_proxy");
        assert_eq!(view["configured_mode"], "local_proxy");
        assert_eq!(view["proxy_service"]["running"], true);
        assert_eq!(view["proxy_service"]["listen"], "127.0.0.1:5353");
        assert_eq!(view["recovery"]["state"], "idle");
        assert_eq!(mode(&view, "transparent")["state"], "ready");
        assert_eq!(mode(&view, "tun")["state"], "ready");
        assert_eq!(mode(&view, "system_proxy")["state"], "ready");
    }

    #[test]
    fn stopped_service_keeps_configured_selection_but_active_mode_is_none() {
        let mut input = signals();
        input["gateway"]["state"] = "disabled".into();
        input["gateway"]["listen"] = serde_json::Value::Null;
        input["inbound"]["system_proxy"] = true.into();
        input["system_proxy"]["state"] = "disabled".into();
        input["transparent_service"]["gateway_ready"] = false.into();
        input["tun_service"]["gateway_ready"] = false.into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["active_mode"], "none");
        assert_eq!(view["configured_mode"], "system_proxy");
        assert_eq!(view["proxy_service"]["running"], false);
        assert_eq!(view["recovery"]["state"], "idle");
        assert_eq!(mode(&view, "system_proxy")["state"], "service_stopped");
        assert_eq!(mode(&view, "system_proxy")["available"], true);
    }

    #[test]
    fn extension_guide_can_continue_after_first_approval_before_manager_creation() {
        let mut input = signals();
        input["inbound"]["transparent_enabled"] = true.into();
        input["transparent_service"]["enabled"] = true.into();
        input["transparent_service"]["bridge_running"] = true.into();
        input["transparent_host"]["configured"] = false.into();
        input["transparent_host"]["enabled"] = false.into();
        input["transparent_host"]["connection_state"] = "unconfigured".into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["active_mode"], "local_proxy");
        assert_eq!(mode(&view, "transparent")["state"], "ready");
        input["transparent_host"]["load_error"] = serde_json::json!({"code":1});
        let view = compute_takeover_view(&input);
        assert_eq!(mode(&view, "transparent")["state"], "error");
    }

    #[test]
    fn extension_guide_prioritizes_approval_and_restart_over_version_mismatch() {
        let mut input = signals();
        input["transparent_host"]["identity_match"] = false.into();
        for (activation, installed, expected) in [
            ("needs_user_approval", "activated_enabled", "needs_approval"),
            (
                "user_approval_required",
                "activated_enabled",
                "needs_approval",
            ),
            ("unknown", "activated_waiting_for_user", "needs_approval"),
            (
                "will_activate_after_reboot",
                "activated_enabled",
                "reboot_required",
            ),
        ] {
            input["transparent_host"]["activation_state"] = activation.into();
            input["transparent_host"]["installed_state"] = installed.into();
            let view = compute_takeover_view(&input);
            assert_eq!(mode(&view, "transparent")["state"], expected);
            assert_eq!(mode(&view, "transparent")["available"], false);
            assert_eq!(view["active_mode"], "local_proxy");
        }
    }

    #[test]
    fn extension_guide_distinguishes_pending_approval_from_activation_failure() {
        let error = transparent_host_error(
            "transparent_activation_failed",
            &serde_json::json!({"error": "user_approval_required"}),
        );
        assert_eq!(error.code, "transparent_approval_required");
    }

    #[test]
    fn smart_launch_is_actionable_without_a_session_and_never_claims_pending_approval() {
        let mut input = signals();
        input["inbound"]["transparent_enabled"] = true.into();
        input["transparent_service"]["enabled"] = true.into();
        input["transparent_service"]["bridge_running"] = true.into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["active_mode"], "local_proxy");
        assert_eq!(view["transitional"], false);
        assert_eq!(mode(&view, "transparent")["available"], true);
        input["transparent_service"]["connected_clients"] = 1.into();
        input["transparent_host"]["connection_state"] = "connected".into();
        input["transparent_host"]["activation_state"] = "needs_user_approval".into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["active_mode"], "local_proxy");
        assert_eq!(mode(&view, "transparent")["state"], "needs_approval");
    }

    #[test]
    fn actual_active_modes_require_real_host_evidence() {
        let mut input = signals();
        input["inbound"]["system_proxy"] = true.into();
        input["system_proxy"]["owned"] = true.into();
        input["system_proxy"]["state"] = "active".into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["active_mode"], "system_proxy");
        assert_eq!(view["recovery"]["state"], "ready");

        let mut input = signals();
        input["inbound"]["transparent_enabled"] = true.into();
        input["transparent_service"]["enabled"] = true.into();
        input["transparent_service"]["bridge_running"] = true.into();
        input["transparent_service"]["connected_clients"] = 1.into();
        input["transparent_host"]["connection_state"] = "connected".into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["active_mode"], "transparent");
        assert_eq!(view["recovery"]["state"], "ready");

        let mut input = signals();
        input["inbound"]["tun_enabled"] = true.into();
        input["tun_service"]["enabled"] = true.into();
        input["tun_service"]["bridge_running"] = true.into();
        input["tun_service"]["mode_state"] = "connected".into();
        input["tun_host"]["connection_state"] = "connected".into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["active_mode"], "tun");
        assert_eq!(view["recovery"]["state"], "ready");

        // A persisted intent plus a disconnected host is not active takeover.
        input["tun_host"]["connection_state"] = "disconnected".into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["active_mode"], "local_proxy");
        assert_eq!(mode(&view, "tun")["state"], "ready");
    }

    #[test]
    fn transparent_onboarding_states_are_derived_from_host_and_identity() {
        let mut input = signals();
        input["transparent_host"]["embedded"] = false.into();
        assert_eq!(
            mode(&compute_takeover_view(&input), "transparent")["state"],
            "unsupported_build"
        );

        let mut input = signals();
        input["transparent_host"]["host_entitlement"] = false.into();
        let view = compute_takeover_view(&input);
        assert_eq!(mode(&view, "transparent")["state"], "permission_missing");
        assert_eq!(mode(&view, "transparent")["available"], false);

        let mut input = signals();
        input["transparent_host"]["identity_match"] = false.into();
        input["transparent_host"]["installed_found"] = true.into();
        input["transparent_host"]["installed_version"] = "2.0.21".into();
        input["transparent_host"]["embedded_version"] = "2.0.22".into();
        let view = compute_takeover_view(&input);
        assert_eq!(mode(&view, "transparent")["state"], "outdated");
        assert_eq!(mode(&view, "transparent")["available"], true);
        assert_eq!(mode(&view, "transparent")["installed_version"], "2.0.21");
        assert_eq!(mode(&view, "transparent")["embedded_version"], "2.0.22");

        let mut input = signals();
        input["transparent_host"]["activation_state"] = "needs_user_approval".into();
        let view = compute_takeover_view(&input);
        assert_eq!(mode(&view, "transparent")["state"], "needs_approval");
        assert_eq!(mode(&view, "transparent")["available"], false);
        assert_eq!(mode(&view, "transparent")["requires_approval"], true);

        let mut input = signals();
        input["transparent_host"]["configured"] = false.into();
        input["transparent_host"]["enabled"] = false.into();
        input["transparent_host"]["activation_state"] = "unknown".into();
        input["transparent_host"]["identity_match"] = false.into();
        input["transparent_host"]["installed_found"] = false.into();
        let view = compute_takeover_view(&input);
        assert_eq!(mode(&view, "transparent")["state"], "not_installed");
        assert_eq!(mode(&view, "transparent")["available"], true);
    }

    #[test]
    fn simulated_tun_never_reports_active_system_takeover() {
        let mut input = signals();
        input["inbound"]["tun_enabled"] = true.into();
        input["tun_service"]["enabled"] = true.into();
        input["tun_service"]["bridge_running"] = true.into();
        input["tun_service"]["mode_state"] = "connected".into();
        input["tun_host"]["connection_state"] = "connected".into();
        input["tun_host"]["simulated"] = true.into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["active_mode"], "local_proxy");
        assert_eq!(mode(&view, "tun")["state"], "simulated");
        assert_eq!(mode(&view, "tun")["simulated"], true);
        input["tun_service"]["mode_state"] = "conflict".into();
        let view = compute_takeover_view(&input);
        assert_eq!(mode(&view, "tun")["state"], "simulated");
    }

    #[test]
    fn tun_helper_onboarding_states_and_installability_are_truthful() {
        let mut input = signals();
        input["inbound"]["tun_enabled"] = false.into();
        input["tun_host"]["ok"] = false.into();
        input["tun_host"]["embedded"] = false.into();
        input["tun_host"]["helper_state"] = "not_installed".into();
        input["tun_host"]["helper_installed_present"] = false.into();
        input["tun_host"]["helper_installable"] = true.into();
        let view = compute_takeover_view(&input);
        assert_eq!(mode(&view, "tun")["state"], "not_installed");
        assert_eq!(mode(&view, "tun")["available"], false);
        assert_eq!(mode(&view, "tun")["installable"], true);

        input["tun_host"]["helper_state"] = "version_mismatch".into();
        let view = compute_takeover_view(&input);
        assert_eq!(mode(&view, "tun")["state"], "version_mismatch");
        assert_eq!(mode(&view, "tun")["installable"], true);

        input["tun_host"]["helper_state"] = "unavailable".into();
        input["tun_host"]["helper_installable"] = false.into();
        let view = compute_takeover_view(&input);
        assert_eq!(mode(&view, "tun")["state"], "unavailable");
        assert_eq!(mode(&view, "tun")["installable"], false);

        let mut conflict = signals();
        conflict["inbound"]["tun_enabled"] = true.into();
        conflict["tun_service"]["enabled"] = true.into();
        conflict["tun_service"]["mode_state"] = "conflict".into();
        conflict["tun_service"]["mode_detail"] = "third_party_vpn".into();
        let view = compute_takeover_view(&conflict);
        assert_eq!(mode(&view, "tun")["state"], "conflict");
        assert_eq!(mode(&view, "tun")["available"], false);
    }

    #[test]
    fn system_proxy_conflict_and_recovery_states_are_explicit() {
        let mut input = signals();
        input["system_proxy"]["state"] = "occupied".into();
        input["system_proxy"]["owned"] = false.into();
        input["system_proxy"]["detail"] = "被其他应用占用".into();
        let view = compute_takeover_view(&input);
        assert_eq!(mode(&view, "system_proxy")["state"], "conflict");
        assert_eq!(mode(&view, "system_proxy")["available"], false);

        let mut input = signals();
        input["system_proxy"]["recovery_pending"] = true.into();
        input["system_proxy"]["detail"] = "上次退出未恢复".into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["recovery"]["state"], "failed");
        assert_eq!(view["recovery"]["can_retry"], true);
        assert!(view["recovery"]["detail"]
            .as_str()
            .unwrap()
            .contains("上次退出未恢复"));

        input["system_proxy"]["state"] = "overridden".into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["recovery"]["state"], "conflict");
        assert_eq!(view["recovery"]["can_retry"], false);
    }

    #[test]
    fn tun_recovery_states_distinguish_recovered_failed_and_conflict() {
        let mut input = signals();
        input["tun_service"]["enabled"] = true.into();
        input["tun_service"]["mode_state"] = "recovering".into();
        input["tun_host"]["connection_state"] = "disconnected".into();
        input["tun_host"]["journal_pending"] = true.into();
        input["tun_host"]["health_state"] = "recovering".into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["recovery"]["state"], "recovering");
        assert_eq!(view["recovery"]["can_retry"], false);

        input["tun_host"]["health_state"] = "recovery_failed".into();
        input["tun_host"]["health_detail"] = "route restore failed".into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["recovery"]["state"], "failed");
        assert!(view["recovery"]["detail"]
            .as_str()
            .unwrap()
            .contains("route restore failed"));

        input["tun_host"]["health_state"] = "recovery_conflict".into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["recovery"]["state"], "conflict");

        input["tun_host"]["health_state"] = "recovered".into();
        input["tun_host"]["last_recovery"] = "cleanup: removed=3".into();
        input["tun_service"]["mode_state"] = "disconnected".into();
        input["tun_host"]["journal_pending"] = false.into();
        let view = compute_takeover_view(&input);
        assert_eq!(view["recovery"]["state"], "done");
    }

    #[test]
    fn install_paths_are_derived_strictly_from_the_app_bundle() {
        let exe = std::path::Path::new("/Applications/MuxLayer.app/Contents/MacOS/MuxLayer");
        let (helper, script) = tun_helper_install_paths(exe).unwrap();
        assert_eq!(
            helper,
            std::path::Path::new("/Applications/MuxLayer.app/Contents/MacOS/muxlayer-tun-helper")
        );
        assert_eq!(script, std::path::Path::new("/Applications/MuxLayer.app/Contents/Resources/scripts/install-muxlayer-tun-helper.sh"));
        assert!(tun_helper_install_paths(std::path::Path::new("relative/MuxLayer")).is_err());
        assert!(tun_helper_install_paths(std::path::Path::new("/tmp/evil/MuxLayer")).is_err());
    }

    #[test]
    fn admin_install_command_quotes_every_path_and_rejects_bad_users() {
        let script = std::path::Path::new("/Applications/Mux Layer's.app/Contents/Resources/scripts/install-muxlayer-tun-helper.sh");
        let helper = std::path::Path::new(
            "/Applications/Mux Layer's.app/Contents/MacOS/muxlayer-tun-helper",
        );
        let command = build_admin_install_applescript(script, helper, "mengmian").unwrap();
        assert!(command.starts_with("do shell script \""));
        assert!(command.ends_with("\" with administrator privileges"));
        assert!(command.contains("'\\\\''"));
        assert!(command.contains("--user 'mengmian'"));
        assert!(build_admin_install_applescript(script, helper, "root").is_err());
        assert!(build_admin_install_applescript(script, helper, "a b").is_err());
        assert!(build_admin_install_applescript(script, helper, "x';rm -rf /").is_err());
        assert!(build_admin_install_applescript(script, helper, "").is_err());
    }

    #[test]
    fn installer_cancellation_is_not_reported_as_generic_failure() {
        let cancelled =
            install_failure("osascript failed", "execution error: User canceled. (-128)");
        assert_eq!(cancelled.code, "tun_helper_install_cancelled");
        let failed = install_failure("exit 1", "MuxLayer installer: untrusted helper signature");
        assert_eq!(failed.code, "tun_helper_install_failed");
        assert!(failed
            .detail
            .unwrap_or_default()
            .contains("untrusted helper signature"));
    }
}
