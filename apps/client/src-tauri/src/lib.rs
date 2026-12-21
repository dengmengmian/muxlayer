//! MeshVia Tauri backend.
//!
//! The WebView is presentation only. Every network, authorization and remote
//! action crosses a typed Tauri command into the desktop agent, which owns the
//! device identity, configuration, controller membership and the active
//! session. There is deliberately no simulated success path in this binary.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine;
use meshvia_connect::identity::DeviceId;
use meshvia_desktop::{DesktopService, RemoteService, SshError, SshErrorKind};
use meshvia_types::{ErrorCode, MeshError, NetworkId};
use serde::Serialize;
use tauri::{Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};

#[derive(Serialize)]
#[serde(untagged)]
enum AppError {
    Mesh(MeshError),
    Ssh(SshError),
}

impl From<MeshError> for AppError {
    fn from(error: MeshError) -> Self {
        Self::Mesh(error)
    }
}

impl From<SshError> for AppError {
    fn from(error: SshError) -> Self {
        Self::Ssh(error)
    }
}

fn invalid(context: impl AsRef<str>) -> AppError {
    AppError::Mesh(MeshError::with_context(
        ErrorCode::InvalidConfiguration,
        context,
    ))
}

fn parse_network(value: &str) -> Result<NetworkId, AppError> {
    NetworkId::from_hex(value.trim()).map_err(|_| invalid("network id must be 32 hex characters"))
}

fn parse_device(value: &str) -> Result<DeviceId, AppError> {
    DeviceId::parse(value.trim()).map_err(AppError::Mesh)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WindowContext {
    kind: String,
    device_id: String,
    device_name: String,
    session_id: Option<String>,
}

struct AppState {
    service: tokio::sync::OnceCell<Arc<DesktopService>>,
    windows: Mutex<HashMap<String, WindowContext>>,
}

/// Built-in Controller trust anchor for the normal first-run path. It is a
/// public key, not a secret; advanced settings may replace it with a
/// self-hosted Controller. Development harnesses override both values.
const DEFAULT_CONTROLLER_URL: &str = "https://controller.dengmengmian.com";
const DEFAULT_CONTROLLER_PUBLIC: &str =
    "3dac65fe291be007dd59514a453100c7af8bb36323863e8eda25607875af5fe0";

fn default_controller() -> (String, String) {
    (
        std::env::var("MESHVIA_DEFAULT_CONTROLLER")
            .unwrap_or_else(|_| DEFAULT_CONTROLLER_URL.to_owned()),
        std::env::var("MESHVIA_DEFAULT_CONTROLLER_PUBLIC")
            .unwrap_or_else(|_| DEFAULT_CONTROLLER_PUBLIC.to_owned()),
    )
}

impl AppState {
    fn new() -> Self {
        Self {
            service: tokio::sync::OnceCell::new(),
            windows: Mutex::new(HashMap::new()),
        }
    }

    async fn service(&self) -> Result<Arc<DesktopService>, AppError> {
        let service = self
            .service
            .get_or_try_init(|| async { DesktopService::open(DesktopService::default_dir()).await })
            .await?;
        Ok(service.clone())
    }
}

fn internal(context: impl AsRef<str>) -> AppError {
    AppError::Mesh(MeshError::with_context(ErrorCode::InternalError, context))
}

fn valid_window_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn window_context_for(app: &tauri::AppHandle, label: &str) -> Option<WindowContext> {
    app.state::<AppState>()
        .windows
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(label)
        .cloned()
}

#[tauri::command]
fn window_context(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<WindowContext, AppError> {
    window_context_for(&app, window.label())
        .ok_or_else(|| internal("this window has no MeshVia context"))
}

#[tauri::command]
fn register_window_session(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    session_id: String,
) -> Result<(), AppError> {
    if !valid_window_key(&session_id) {
        return Err(invalid("invalid session id"));
    }
    let state = app.state::<AppState>();
    let mut windows = state
        .windows
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let context = windows
        .get_mut(window.label())
        .ok_or_else(|| internal("this window has no MeshVia context"))?;
    context.session_id = Some(session_id);
    Ok(())
}

fn attach_window_cleanup(window: &tauri::WebviewWindow) {
    let label = window.label().to_owned();
    let app = window.app_handle().clone();
    window.on_window_event(move |event| {
        if !matches!(event, WindowEvent::Destroyed) {
            return;
        }
        let context = app
            .state::<AppState>()
            .windows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&label);
        let Some(context) = context else {
            return;
        };
        let Some(session_id) = context.session_id else {
            return;
        };
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let state = app.state::<AppState>();
            let Ok(service) = state.service().await else {
                return;
            };
            match context.kind.as_str() {
                "terminal" => {
                    let _ = service.terminal_close(&session_id);
                }
                "files" => service.sftp_close(&session_id).await,
                _ => {}
            }
        });
    });
}

fn window_spawn_position(app: &tauri::AppHandle) -> (f64, f64) {
    if let Some(main) = app.get_webview_window("main") {
        if let (Ok(position), Ok(scale)) = (main.outer_position(), main.scale_factor()) {
            let logical = position.to_logical::<f64>(scale);
            return (logical.x + 24.0, logical.y + 44.0);
        }
    }
    (120.0, 120.0)
}

#[tauri::command]
fn open_terminal_window(
    app: tauri::AppHandle,
    device_id: String,
    device_name: String,
    session_id: String,
) -> Result<(), AppError> {
    if !valid_window_key(&session_id) {
        return Err(invalid("invalid terminal session id"));
    }
    let label = format!("terminal-{session_id}");
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.set_focus();
        return Ok(());
    }
    app.state::<AppState>()
        .windows
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(
            label.clone(),
            WindowContext {
                kind: "terminal".to_owned(),
                device_id,
                device_name: device_name.clone(),
                session_id: Some(session_id),
            },
        );
    let (spawn_x, spawn_y) = window_spawn_position(&app);
    let window = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
        .title(format!("{device_name} — 终端"))
        .inner_size(980.0, 640.0)
        .min_inner_size(560.0, 360.0)
        .position(spawn_x, spawn_y)
        .build()
        .map_err(|error| {
            app.state::<AppState>()
                .windows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&label);
            internal(format!("creating the terminal window failed: {error}"))
        })?;
    attach_window_cleanup(&window);
    Ok(())
}

#[tauri::command]
fn open_files_window(
    app: tauri::AppHandle,
    device_id: String,
    device_name: String,
) -> Result<(), AppError> {
    let suffix = format!(
        "{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    );
    let label = format!("files-{suffix}");
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.set_focus();
        return Ok(());
    }
    app.state::<AppState>()
        .windows
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(
            label.clone(),
            WindowContext {
                kind: "files".to_owned(),
                device_id,
                device_name: device_name.clone(),
                session_id: None,
            },
        );
    let (spawn_x, spawn_y) = window_spawn_position(&app);
    let window = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
        .title(format!("{device_name} — 文件传输"))
        .inner_size(1100.0, 720.0)
        .min_inner_size(760.0, 480.0)
        .position(spawn_x, spawn_y)
        .build()
        .map_err(|error| {
            app.state::<AppState>()
                .windows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&label);
            internal(format!("creating the file transfer window failed: {error}"))
        })?;
    attach_window_cleanup(&window);
    Ok(())
}

#[tauri::command]
async fn desktop_snapshot(
    state: State<'_, AppState>,
) -> Result<meshvia_desktop::DesktopSnapshot, AppError> {
    Ok(state.service().await?.snapshot().await)
}

/// Read-only build identity. The same values are embedded in the helper,
/// controller, relay and CLI so an artifact can be matched to a source revision
/// without trusting a filename or a report.
#[tauri::command]
fn build_identity() -> meshvia_types::BuildIdentity {
    meshvia_types::BuildIdentity::current(env!("CARGO_PKG_VERSION"))
}

#[tauri::command]
async fn set_device_name(state: State<'_, AppState>, name: String) -> Result<(), AppError> {
    state.service().await?.set_device_name(name).await?;
    Ok(())
}

/// Pin the built-in Controller when this is a fresh install. It returns true
/// only when a new Controller was pinned; an existing custom Controller is
/// never replaced.
#[tauri::command]
async fn ensure_default_controller(state: State<'_, AppState>) -> Result<bool, AppError> {
    let (url, public) = default_controller();
    Ok(state
        .service()
        .await?
        .ensure_controller(url, public)
        .await?)
}

#[tauri::command]
async fn create_personal_group(
    state: State<'_, AppState>,
    allow_exit: bool,
) -> Result<meshvia_desktop::NetworkView, AppError> {
    Ok(state
        .service()
        .await?
        .create_personal_group(allow_exit)
        .await?)
}

#[tauri::command]
async fn set_network_personal(
    state: State<'_, AppState>,
    network_id: String,
    personal: bool,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .set_network_personal(parse_network(&network_id)?, personal)
        .await?;
    Ok(())
}

#[tauri::command]
async fn begin_personal_pairing(
    state: State<'_, AppState>,
    network_id: String,
    allow_exit: bool,
) -> Result<meshvia_desktop::PersonalPairingCodeView, AppError> {
    Ok(state
        .service()
        .await?
        .begin_personal_pairing(parse_network(&network_id)?, allow_exit)
        .await?)
}

#[tauri::command]
async fn cancel_personal_pairing(state: State<'_, AppState>) -> Result<(), AppError> {
    state.service().await?.cancel_personal_pairing().await?;
    Ok(())
}

#[tauri::command]
async fn join_personal_status(
    state: State<'_, AppState>,
    network_id: String,
    pending_id: String,
) -> Result<meshvia_desktop::JoinProgress, AppError> {
    Ok(state
        .service()
        .await?
        .join_personal_status(parse_network(&network_id)?, pending_id)
        .await?)
}

#[tauri::command]
async fn probe_peer_services(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<meshvia_desktop::RemoteServiceStatus, AppError> {
    Ok(state
        .service()
        .await?
        .probe_peer_services(parse_device(&device_id)?)
        .await?)
}

#[tauri::command]
async fn share_view(state: State<'_, AppState>) -> Result<meshvia_desktop::ShareView, AppError> {
    Ok(state.service().await?.share_view().await)
}

#[tauri::command]
async fn share_set_code(
    state: State<'_, AppState>,
    purpose: meshvia_desktop::SharePurpose,
    network_id: Option<String>,
) -> Result<meshvia_desktop::ShareCodeView, AppError> {
    let network_id = network_id
        .map(|value| parse_network(&value))
        .transpose()?;
    Ok(state
        .service()
        .await?
        .share_set_code(purpose, network_id)
        .await?)
}

#[tauri::command]
async fn share_clear_code(
    state: State<'_, AppState>,
    purpose: Option<meshvia_desktop::SharePurpose>,
) -> Result<meshvia_desktop::ShareCodeView, AppError> {
    Ok(state.service().await?.share_clear_code(purpose).await?)
}

#[tauri::command]
async fn share_request(
    state: State<'_, AppState>,
    code: String,
) -> Result<meshvia_desktop::ShareProgressView, AppError> {
    Ok(state.service().await?.share_request(code).await?)
}

#[tauri::command]
async fn share_status(
    state: State<'_, AppState>,
    request_id: String,
) -> Result<meshvia_desktop::ShareStatusView, AppError> {
    Ok(state.service().await?.share_status(request_id).await?)
}

#[tauri::command]
async fn share_approve(
    state: State<'_, AppState>,
    request_id: String,
    services: Vec<meshvia_desktop::ShareService>,
) -> Result<meshvia_desktop::ShareStatusView, AppError> {
    Ok(state
        .service()
        .await?
        .share_approve(request_id, services)
        .await?)
}

#[tauri::command]
async fn share_reject(
    state: State<'_, AppState>,
    request_id: String,
) -> Result<(), AppError> {
    state.service().await?.share_reject(request_id).await?;
    Ok(())
}

#[tauri::command]
async fn share_revoke(state: State<'_, AppState>, device_id: String) -> Result<(), AppError> {
    state
        .service()
        .await?
        .share_revoke(parse_device(&device_id)?)
        .await?;
    Ok(())
}

#[tauri::command]
async fn shared_devices(
    state: State<'_, AppState>,
) -> Result<Vec<meshvia_desktop::SharedDeviceView>, AppError> {
    Ok(state.service().await?.shared_devices().await)
}

#[tauri::command]
async fn probe_controller(
    state: State<'_, AppState>,
    url: String,
) -> Result<meshvia_desktop::ControllerProbe, AppError> {
    Ok(state.service().await?.probe_controller(url).await?)
}

#[tauri::command]
async fn set_controller(
    state: State<'_, AppState>,
    url: String,
    pinned_public_hex: String,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .set_controller(url, pinned_public_hex)
        .await?;
    Ok(())
}

#[tauri::command]
async fn set_auto_connect(state: State<'_, AppState>, enabled: bool) -> Result<(), AppError> {
    state.service().await?.set_auto_connect(enabled).await?;
    Ok(())
}

#[tauri::command]
async fn set_stun_server(
    state: State<'_, AppState>,
    server: Option<String>,
) -> Result<(), AppError> {
    state.service().await?.set_stun_server(server).await?;
    Ok(())
}

#[tauri::command]
async fn set_control_plane_proxy(
    state: State<'_, AppState>,
    policy: meshvia_desktop::ControlPlaneNetworkPolicy,
) -> Result<(), AppError> {
    state.service().await?.set_control_plane_proxy(policy).await?;
    Ok(())
}

#[tauri::command]
async fn inspect_network(
    state: State<'_, AppState>,
) -> Result<meshvia_desktop::NetworkInspectorView, AppError> {
    Ok(state.service().await?.inspect_network().await?)
}

#[tauri::command]
async fn trace_connection(
    state: State<'_, AppState>,
    target: String,
    proxy_mode: String,
) -> Result<meshvia_gateway::trace::ConnectionTrace, AppError> {
    Ok(state
        .service()
        .await?
        .trace_connection(&target, &proxy_mode)
        .await?)
}

#[tauri::command]
async fn discover_local_proxies(
    state: State<'_, AppState>,
    target: Option<String>,
) -> Result<meshvia_desktop::ProxyDiscoveryView, AppError> {
    Ok(state
        .service()
        .await?
        .discover_local_proxies(target)
        .await?)
}

#[tauri::command]
async fn gateway_view(
    state: State<'_, AppState>,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state.service().await?.gateway_view().await)
}

#[tauri::command]
async fn gateway_set_enabled(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state.service().await?.set_gateway_enabled(enabled).await?)
}

#[tauri::command]
async fn gateway_set_listen_port(
    state: State<'_, AppState>,
    port: u16,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state.service().await?.set_gateway_listen_port(port).await?)
}

#[tauri::command]
async fn gateway_set_default(
    state: State<'_, AppState>,
    id: Option<String>,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state.service().await?.set_gateway_default(id).await?)
}

#[tauri::command]
async fn gateway_set_outbound_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state
        .service()
        .await?
        .set_gateway_outbound_enabled(&id, enabled)
        .await?)
}

#[tauri::command]
async fn gateway_outbound_conflict(
    state: State<'_, AppState>,
    protocol: String,
    host: String,
    port: u16,
) -> Result<Option<meshvia_desktop::OutboundConflict>, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_outbound_conflict(protocol, host, port)
        .await?)
}

#[tauri::command]
async fn gateway_add_proxy(
    state: State<'_, AppState>,
    label: String,
    protocol: String,
    host: String,
    port: u16,
    username: Option<String>,
    password: Option<String>,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_add_proxy_with_auth(label, protocol, host, port, username, password)
        .await?)
}

#[tauri::command]
async fn gateway_add_shadowsocks(
    state: State<'_, AppState>,
    label: String,
    host: String,
    port: u16,
    method: String,
    password: String,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_add_shadowsocks(label, host, port, method, password)
        .await?)
}

#[tauri::command]
async fn gateway_import_access_key(
    state: State<'_, AppState>,
    link: String,
    label: Option<String>,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_import_access_key(link, label)
        .await?)
}

#[tauri::command]
async fn gateway_import_node(
    state: State<'_, AppState>,
    link: String,
    label: Option<String>,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_import_node(link, label)
        .await?)
}

#[tauri::command]
async fn gateway_set_mode(
    state: State<'_, AppState>,
    mode: meshvia_desktop::GatewayMode,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state.service().await?.set_gateway_mode(mode).await?)
}

#[tauri::command]
async fn gateway_add_rule(
    state: State<'_, AppState>,
    kind: meshvia_desktop::GatewayRuleKind,
    value: String,
    target: meshvia_desktop::RuleTarget,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_add_rule(kind, value, target)
        .await?)
}

#[tauri::command]
async fn gateway_update_rule(
    state: State<'_, AppState>,
    id: String,
    kind: meshvia_desktop::GatewayRuleKind,
    value: String,
    target: meshvia_desktop::RuleTarget,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_update_rule(&id, kind, value, target)
        .await?)
}

#[tauri::command]
async fn gateway_delete_rule(
    state: State<'_, AppState>,
    id: String,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state.service().await?.gateway_delete_rule(&id).await?)
}

#[tauri::command]
async fn gateway_move_rule(
    state: State<'_, AppState>,
    id: String,
    up: bool,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state.service().await?.gateway_move_rule(&id, up).await?)
}

#[tauri::command]
async fn gateway_set_default_target(
    state: State<'_, AppState>,
    target: meshvia_desktop::RuleTarget,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_set_default_target(target)
        .await?)
}

#[tauri::command]
async fn gateway_preview_subscription(
    state: State<'_, AppState>,
    url: Option<String>,
    text: Option<String>,
) -> Result<meshvia_desktop::SubscriptionPreview, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_preview_subscription(url, text)
        .await?)
}

#[tauri::command]
async fn gateway_apply_subscription(
    state: State<'_, AppState>,
    preview_id: String,
    name: String,
    subscription_id: Option<String>,
) -> Result<meshvia_desktop::SubscriptionApplyResult, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_apply_subscription(&preview_id, name, subscription_id)
        .await?)
}

#[tauri::command]
async fn gateway_refresh_subscription(
    state: State<'_, AppState>,
    id: String,
) -> Result<meshvia_desktop::SubscriptionApplyResult, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_refresh_subscription(&id)
        .await?)
}

#[tauri::command]
async fn gateway_delete_subscription(
    state: State<'_, AppState>,
    id: String,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_delete_subscription(&id)
        .await?)
}

#[tauri::command]
async fn gateway_connections(
    state: State<'_, AppState>,
) -> Result<meshvia_desktop::ConnectionSnapshot, AppError> {
    Ok(state.service().await?.gateway_connections())
}

#[tauri::command]
async fn gateway_disconnect_connection(
    state: State<'_, AppState>,
    id: u64,
) -> Result<bool, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_disconnect_connection(id))
}

#[tauri::command]
async fn system_processes(
    state: State<'_, AppState>,
) -> Result<meshvia_desktop::ProcessSnapshot, AppError> {
    Ok(state.service().await?.system_processes().await?)
}

#[tauri::command]
async fn system_kill_process(
    state: State<'_, AppState>,
    pid: u32,
    force: bool,
) -> Result<meshvia_desktop::ProcessKillResult, AppError> {
    Ok(state
        .service()
        .await?
        .system_kill_process(pid, force)
        .await?)
}

#[tauri::command]
async fn https_debug_view(
    state: State<'_, AppState>,
) -> Result<meshvia_gateway::https_debug::HttpsDebugView, AppError> {
    Ok(state.service().await?.https_debug_view())
}

#[tauri::command]
async fn https_debug_set_settings(
    state: State<'_, AppState>,
    settings: meshvia_gateway::https_debug::HttpsDebugSettings,
) -> Result<meshvia_gateway::https_debug::HttpsDebugView, AppError> {
    Ok(state
        .service()
        .await?
        .set_https_debug_settings(settings)
        .await?)
}

#[tauri::command]
async fn https_debug_generate_ca(
    state: State<'_, AppState>,
) -> Result<meshvia_gateway::https_debug::HttpsDebugView, AppError> {
    Ok(state.service().await?.generate_https_debug_ca().await?)
}

#[tauri::command]
async fn https_debug_remove_ca(
    state: State<'_, AppState>,
) -> Result<meshvia_gateway::https_debug::HttpsDebugView, AppError> {
    Ok(state.service().await?.remove_https_debug_ca().await?)
}

#[tauri::command]
async fn https_debug_requests(
    state: State<'_, AppState>,
) -> Result<Vec<meshvia_gateway::https_debug::HttpRequestView>, AppError> {
    Ok(state.service().await?.https_debug_requests())
}

#[tauri::command]
async fn https_debug_clear_capture(state: State<'_, AppState>) -> Result<usize, AppError> {
    Ok(state.service().await?.clear_https_debug_capture())
}

#[tauri::command]
async fn module_view(state: State<'_, AppState>) -> Result<meshvia_desktop::ModuleSetView, AppError> {
    Ok(state.service().await?.module_view())
}

#[tauri::command]
async fn module_preview(
    state: State<'_, AppState>,
    text: String,
) -> Result<meshvia_desktop::ModulePreviewView, AppError> {
    Ok(state.service().await?.preview_module(&text).await?)
}

#[tauri::command]
async fn module_import(
    state: State<'_, AppState>,
    text: String,
) -> Result<meshvia_desktop::ModuleSetView, AppError> {
    Ok(state.service().await?.import_module(&text).await?)
}

#[tauri::command]
async fn module_set_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<meshvia_desktop::ModuleSetView, AppError> {
    Ok(state.service().await?.set_module_enabled(&id, enabled).await?)
}

#[tauri::command]
async fn module_remove(
    state: State<'_, AppState>,
    id: String,
) -> Result<meshvia_desktop::ModuleSetView, AppError> {
    Ok(state.service().await?.remove_module(&id).await?)
}

#[tauri::command]
async fn system_proxy_status(
    state: State<'_, AppState>,
) -> Result<meshvia_desktop::SystemProxyStatus, AppError> {
    Ok(state.service().await?.system_proxy_status().await?)
}

#[tauri::command]
async fn system_proxy_set(
    state: State<'_, AppState>,
    enabled: bool,
    force: bool,
) -> Result<meshvia_desktop::SystemProxyStatus, AppError> {
    Ok(state
        .service()
        .await?
        .set_system_proxy(enabled, force)
        .await?)
}

#[tauri::command]
async fn gateway_remove_outbound(
    state: State<'_, AppState>,
    id: String,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_remove_outbound(&id)
        .await?)
}

#[tauri::command]
async fn gateway_probe_outbound(
    state: State<'_, AppState>,
    id: Option<String>,
    target: Option<String>,
) -> Result<meshvia_desktop::GatewayProbe, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_probe_outbound(id, target)
        .await?)
}

#[tauri::command]
async fn gateway_discovery(
    state: State<'_, AppState>,
) -> Result<meshvia_desktop::GatewayDiscoveryView, AppError> {
    Ok(state.service().await?.gateway_discovery().await)
}

#[tauri::command]
async fn gateway_adopt_discovered(
    state: State<'_, AppState>,
    candidate_id: String,
    protocol: String,
) -> Result<meshvia_desktop::GatewayView, AppError> {
    Ok(state
        .service()
        .await?
        .gateway_adopt_discovered(&candidate_id, &protocol)
        .await?)
}

#[tauri::command]
async fn exit_node_view(
    state: State<'_, AppState>,
    network_id: String,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_node_view(parse_network(&network_id)?)
        .await?)
}

#[tauri::command]
async fn exit_provider_set(
    state: State<'_, AppState>,
    network_id: String,
    enabled: bool,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_provider_set(parse_network(&network_id)?, enabled)
        .await?)
}

#[tauri::command]
async fn exit_provider_mode_set(
    state: State<'_, AppState>,
    network_id: String,
    full_tunnel: bool,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_provider_mode_set(parse_network(&network_id)?, full_tunnel)
        .await?)
}

#[tauri::command]
async fn exit_session_enable(
    state: State<'_, AppState>,
    network_id: String,
    egress_id: Option<String>,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_session_enable(parse_network(&network_id)?, egress_id)
        .await?)
}

#[tauri::command]
async fn exit_node_publish(
    state: State<'_, AppState>,
    network_id: String,
    display: String,
    scope: Option<String>,
    egress: Option<String>,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_node_publish(parse_network(&network_id)?, display, scope, egress)
        .await?)
}

#[tauri::command]
async fn exit_session_start(
    state: State<'_, AppState>,
    network_id: String,
    grant_id: Option<String>,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_session_start(parse_network(&network_id)?, grant_id)
        .await?)
}

#[tauri::command]
async fn exit_session_stop(
    state: State<'_, AppState>,
    network_id: String,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_session_stop(parse_network(&network_id)?)
        .await?)
}

#[tauri::command]
async fn exit_node_withdraw(
    state: State<'_, AppState>,
    network_id: String,
    egress_id: String,
    reason: Option<String>,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_node_withdraw(parse_network(&network_id)?, egress_id, reason)
        .await?)
}

#[tauri::command]
async fn exit_node_request(
    state: State<'_, AppState>,
    network_id: String,
    egress_id: String,
    consumer_ipv4: Option<String>,
    consumer_ipv6: Option<String>,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_node_request(
            parse_network(&network_id)?,
            egress_id,
            consumer_ipv4,
            consumer_ipv6,
        )
        .await?)
}

#[tauri::command]
async fn exit_node_approve(
    state: State<'_, AppState>,
    network_id: String,
    application_id: String,
    ttl_ms: Option<u64>,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_node_approve(parse_network(&network_id)?, application_id, ttl_ms)
        .await?)
}

#[tauri::command]
async fn exit_node_deny(
    state: State<'_, AppState>,
    network_id: String,
    application_id: String,
    reason: Option<String>,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_node_deny(parse_network(&network_id)?, application_id, reason)
        .await?)
}

#[tauri::command]
async fn exit_node_revoke(
    state: State<'_, AppState>,
    network_id: String,
    grant_id: String,
    reason: Option<String>,
) -> Result<meshvia_desktop::RemoteExitView, AppError> {
    Ok(state
        .service()
        .await?
        .exit_node_revoke(parse_network(&network_id)?, grant_id, reason)
        .await?)
}

#[tauri::command]
async fn open_sharing_settings() -> Result<(), AppError> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.Sharing-Settings.extension")
        .status()
        .map_err(|error| invalid(format!("opening System Settings failed: {error}")))?;
    if !status.success() {
        return Err(invalid("System Settings could not be opened"));
    }
    Ok(())
}

#[tauri::command]
async fn complete_onboarding(state: State<'_, AppState>) -> Result<(), AppError> {
    state.service().await?.complete_onboarding().await?;
    Ok(())
}

#[tauri::command]
async fn set_inbound_remote(
    state: State<'_, AppState>,
    policy: meshvia_desktop::InboundRemotePolicy,
) -> Result<(), AppError> {
    state.service().await?.set_inbound_remote(policy).await?;
    Ok(())
}

#[tauri::command]
async fn create_network(
    state: State<'_, AppState>,
    name: String,
) -> Result<meshvia_desktop::NetworkView, AppError> {
    Ok(state.service().await?.create_network(name).await?)
}

#[tauri::command]
async fn create_invite(
    state: State<'_, AppState>,
    network_id: String,
) -> Result<meshvia_desktop::InviteView, AppError> {
    Ok(state
        .service()
        .await?
        .create_invite(parse_network(&network_id)?)
        .await?)
}

#[tauri::command]
async fn request_join(
    state: State<'_, AppState>,
    invite_code: String,
) -> Result<meshvia_desktop::JoinProgress, AppError> {
    Ok(state.service().await?.request_join(invite_code).await?)
}

#[tauri::command]
async fn join_status(
    state: State<'_, AppState>,
    network_id: String,
    pending_id: String,
) -> Result<meshvia_desktop::JoinProgress, AppError> {
    Ok(state
        .service()
        .await?
        .join_status(parse_network(&network_id)?, pending_id)
        .await?)
}

#[tauri::command]
async fn pending_joins(
    state: State<'_, AppState>,
    network_id: String,
) -> Result<Vec<meshvia_desktop::PendingJoinView>, AppError> {
    Ok(state
        .service()
        .await?
        .pending_joins(parse_network(&network_id)?)
        .await?)
}

#[tauri::command]
async fn approve_join(
    state: State<'_, AppState>,
    network_id: String,
    pending_id: String,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .approve_join(parse_network(&network_id)?, pending_id)
        .await?;
    Ok(())
}

#[tauri::command]
async fn reject_join(
    state: State<'_, AppState>,
    network_id: String,
    pending_id: String,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .reject_join(parse_network(&network_id)?, pending_id)
        .await?;
    Ok(())
}

#[tauri::command]
async fn voice_room(
    state: State<'_, AppState>,
    request: meshvia_connect::voice::VoiceRequest,
) -> Result<meshvia_connect::voice::VoiceResponse, AppError> {
    Ok(state.service().await?.voice_room(request).await?)
}

#[tauri::command]
async fn members_view(
    state: State<'_, AppState>,
    network_id: String,
) -> Result<meshvia_desktop::MembersView, AppError> {
    Ok(state
        .service()
        .await?
        .members_view(parse_network(&network_id)?)
        .await?)
}

#[tauri::command]
async fn revoke_device(
    state: State<'_, AppState>,
    network_id: String,
    device_id: String,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .revoke_device(parse_network(&network_id)?, parse_device(&device_id)?)
        .await?;
    Ok(())
}

#[tauri::command]
async fn leave_network(state: State<'_, AppState>, network_id: String) -> Result<(), AppError> {
    state
        .service()
        .await?
        .leave_network(parse_network(&network_id)?)
        .await?;
    Ok(())
}

#[tauri::command]
async fn refresh_directory(state: State<'_, AppState>) -> Result<(), AppError> {
    state.service().await?.refresh_directory().await?;
    Ok(())
}

#[tauri::command]
async fn connect_device(
    state: State<'_, AppState>,
    network_id: String,
    device_id: String,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .connect(parse_network(&network_id)?, parse_device(&device_id)?)
        .await?;
    Ok(())
}

#[tauri::command]
async fn disconnect_device(state: State<'_, AppState>) -> Result<(), AppError> {
    state.service().await?.disconnect().await?;
    Ok(())
}

#[tauri::command]
async fn trust_device(state: State<'_, AppState>, device_id: String) -> Result<(), AppError> {
    state
        .service()
        .await?
        .trust_device(parse_device(&device_id)?)
        .await?;
    Ok(())
}

#[tauri::command]
async fn untrust_device(state: State<'_, AppState>, device_id: String) -> Result<(), AppError> {
    state
        .service()
        .await?
        .untrust_device(parse_device(&device_id)?)
        .await?;
    Ok(())
}

#[tauri::command]
async fn grant_remote(
    state: State<'_, AppState>,
    device_id: String,
    service: RemoteService,
    ttl_seconds: u64,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .grant_remote(parse_device(&device_id)?, service, ttl_seconds)
        .await?;
    Ok(())
}

#[tauri::command]
async fn revoke_remote(
    state: State<'_, AppState>,
    device_id: String,
    service: RemoteService,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .revoke_remote(parse_device(&device_id)?, service)
        .await?;
    Ok(())
}

#[tauri::command]
async fn remote_service_status(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<meshvia_desktop::RemoteServiceStatus, AppError> {
    Ok(state
        .service()
        .await?
        .remote_service_status(parse_device(&device_id)?)
        .await?)
}

#[tauri::command]
async fn open_screen_sharing(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<String, AppError> {
    let url = state
        .service()
        .await?
        .screen_sharing_url(parse_device(&device_id)?)
        .await?;
    let status = std::process::Command::new("/usr/bin/open")
        .arg(&url)
        .status()
        .map_err(|error| {
            AppError::from(SshError::new(
                SshErrorKind::Io,
                format!("starting Screen Sharing failed: {error}"),
            ))
        })?;
    if !status.success() {
        return Err(AppError::from(SshError::new(
            SshErrorKind::Io,
            "the system refused to open the Screen Sharing URL",
        )));
    }
    Ok(url)
}

#[tauri::command]
async fn trust_ssh_host(
    state: State<'_, AppState>,
    device_id: String,
    fingerprint: String,
    accept_changed: bool,
) -> Result<(), AppError> {
    state.service().await?.trust_ssh_host(
        parse_device(&device_id)?,
        &fingerprint,
        accept_changed,
    )?;
    Ok(())
}

#[tauri::command]
async fn ssh_setup(
    state: State<'_, AppState>,
    device_id: String,
    username: String,
    password: Option<String>,
    host_key_fingerprint: Option<String>,
    accept_changed: bool,
    install_alias: bool,
) -> Result<meshvia_desktop::SshProfileView, AppError> {
    Ok(state
        .service()
        .await?
        .ssh_setup(
            parse_device(&device_id)?,
            username,
            password,
            host_key_fingerprint,
            accept_changed,
            install_alias,
        )
        .await?)
}

#[tauri::command]
async fn ssh_revoke(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<meshvia_desktop::SshRevokeOutcome, AppError> {
    Ok(state
        .service()
        .await?
        .ssh_revoke(parse_device(&device_id)?)
        .await?)
}

#[tauri::command]
async fn set_ssh_alias_enabled(
    state: State<'_, AppState>,
    device_id: String,
    enabled: bool,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .set_ssh_alias_enabled(parse_device(&device_id)?, enabled)
        .await?;
    Ok(())
}

#[tauri::command]
async fn open_terminal(
    state: State<'_, AppState>,
    device_id: String,
    cols: u32,
    rows: u32,
    session_id: Option<String>,
    on_event: tauri::ipc::Channel<meshvia_desktop::TerminalEvent>,
) -> Result<String, AppError> {
    let meshvia_desktop::TerminalSession {
        id,
        mut events,
        flow: _,
    } = state
        .service()
        .await?
        .open_terminal(parse_device(&device_id)?, cols, rows, session_id)
        .await?;
    let session_id = id.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(event) = events.recv().await {
            if on_event.send(event).is_err() {
                // The window is gone; the terminal window cleanup closes the
                // SSH session, so there is nothing left to deliver.
                break;
            }
        }
    });
    Ok(session_id)
}

#[tauri::command]
async fn terminal_ack(
    state: State<'_, AppState>,
    session_id: String,
    bytes: usize,
    stage: String,
) -> Result<(), AppError> {
    if bytes > 16 * 1024 * 1024 {
        return Err(invalid("invalid terminal acknowledgement size"));
    }
    if stage != "received" && stage != "parsed" {
        return Err(invalid("invalid terminal acknowledgement stage"));
    }
    state
        .service()
        .await?
        .terminal_ack(&session_id, bytes, &stage)?;
    Ok(())
}

#[tauri::command]
async fn terminal_diag_note(
    state: State<'_, AppState>,
    session_id: String,
    message: String,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .terminal_diag_note(&session_id, &message)?;
    Ok(())
}

#[tauri::command]
async fn terminal_diag_event(
    state: State<'_, AppState>,
    session_id: String,
    event: String,
    value: u64,
    detail: String,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .terminal_diag_event(&session_id, &event, value, &detail)?;
    Ok(())
}

#[tauri::command]
async fn terminal_write(
    state: State<'_, AppState>,
    session_id: String,
    data_base64: String,
) -> Result<(), AppError> {
    if data_base64.len() > 4 * 1024 * 1024 {
        return Err(invalid("terminal input is too large"));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data_base64)
        .map_err(|_| invalid("terminal input is not valid base64"))?;
    if bytes.len() > 1024 * 1024 {
        return Err(invalid("terminal input is too large"));
    }
    state.service().await?.terminal_write(&session_id, bytes)?;
    Ok(())
}

#[tauri::command]
async fn terminal_resize(
    state: State<'_, AppState>,
    session_id: String,
    cols: u32,
    rows: u32,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .terminal_resize(&session_id, cols, rows)?;
    Ok(())
}

#[tauri::command]
async fn terminal_close(state: State<'_, AppState>, session_id: String) -> Result<(), AppError> {
    state.service().await?.terminal_close(&session_id)?;
    Ok(())
}

#[tauri::command]
async fn terminal_end_remote(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .terminal_end_remote(&session_id)
        .await?;
    Ok(())
}

#[tauri::command]
async fn list_remote_sessions(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<Vec<meshvia_desktop::RemoteTerminalSession>, AppError> {
    Ok(state
        .service()
        .await?
        .list_remote_sessions(parse_device(&device_id)?)
        .await?)
}

#[tauri::command]
async fn end_remote_session_by_id(
    state: State<'_, AppState>,
    device_id: String,
    session_id: String,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .end_remote_session_by_id(parse_device(&device_id)?, &session_id)
        .await?;
    Ok(())
}

#[derive(Serialize)]
struct SftpOpenView {
    session_id: String,
    home: String,
}

#[tauri::command]
async fn open_sftp(
    state: State<'_, AppState>,
    device_id: String,
) -> Result<SftpOpenView, AppError> {
    let (session_id, home) = state
        .service()
        .await?
        .open_sftp_profile(parse_device(&device_id)?)
        .await?;
    Ok(SftpOpenView { session_id, home })
}

#[tauri::command]
async fn sftp_list(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<meshvia_desktop::RemoteListing, AppError> {
    Ok(state.service().await?.sftp_list(&session_id, &path).await?)
}

#[tauri::command]
async fn sftp_mkdir(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .sftp_mkdir(&session_id, &path)
        .await?;
    Ok(())
}

#[tauri::command]
async fn sftp_remove(
    state: State<'_, AppState>,
    session_id: String,
    path: String,
    is_dir: bool,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .sftp_remove(&session_id, &path, is_dir)
        .await?;
    Ok(())
}

#[tauri::command]
async fn sftp_rename(
    state: State<'_, AppState>,
    session_id: String,
    from: String,
    to: String,
) -> Result<(), AppError> {
    state
        .service()
        .await?
        .sftp_rename(&session_id, &from, &to)
        .await?;
    Ok(())
}

#[tauri::command]
async fn sftp_download(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    remote: String,
    local: String,
    overwrite: bool,
) -> Result<String, AppError> {
    if !std::path::Path::new(&local).is_absolute() {
        return Err(invalid("the local destination must be an absolute path"));
    }
    let transfer = state
        .service()
        .await?
        .sftp_download(&session_id, &remote, local.into(), overwrite)
        .await?;
    let id = transfer.id.clone();
    spawn_transfer_events(app, transfer);
    Ok(id)
}

#[tauri::command]
async fn sftp_upload(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    local: String,
    remote: String,
    overwrite: bool,
) -> Result<String, AppError> {
    if !std::path::Path::new(&local).is_absolute() {
        return Err(invalid("the local file path must be absolute"));
    }
    let transfer = state
        .service()
        .await?
        .sftp_upload(&session_id, local.into(), &remote, overwrite)
        .await?;
    let id = transfer.id.clone();
    spawn_transfer_events(app, transfer);
    Ok(id)
}

fn spawn_transfer_events(app: tauri::AppHandle, mut transfer: meshvia_desktop::Transfer) {
    tauri::async_runtime::spawn(async move {
        while let Some(event) = transfer.events.recv().await {
            let payload = serde_json::json!({ "transferId": transfer.id, "event": event });
            let _ = app.emit("meshvia://transfer-event", payload);
        }
    });
}

#[tauri::command]
async fn sftp_cancel(state: State<'_, AppState>, transfer_id: String) -> Result<bool, AppError> {
    Ok(state.service().await?.sftp_cancel(&transfer_id))
}

#[tauri::command]
async fn sftp_close(state: State<'_, AppState>, session_id: String) -> Result<(), AppError> {
    state.service().await?.sftp_close(&session_id).await;
    Ok(())
}

#[tauri::command]
fn local_list(path: Option<String>) -> Result<meshvia_desktop::LocalListing, AppError> {
    meshvia_desktop::local_fs::list(path.as_deref()).map_err(internal)
}

#[tauri::command]
fn local_mkdir(path: String) -> Result<(), AppError> {
    meshvia_desktop::local_fs::mkdir(&path).map_err(internal)
}

#[tauri::command]
fn local_rename(from: String, to: String) -> Result<(), AppError> {
    meshvia_desktop::local_fs::rename(&from, &to).map_err(internal)
}

#[tauri::command]
fn local_trash(path: String) -> Result<String, AppError> {
    meshvia_desktop::local_fs::trash(&path).map_err(internal)
}

static EXIT_CLEANUP_STARTED: AtomicBool = AtomicBool::new(false);

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            desktop_snapshot,
            build_identity,
            set_device_name,
            ensure_default_controller,
            create_personal_group,
            set_network_personal,
            begin_personal_pairing,
            cancel_personal_pairing,
            join_personal_status,
            probe_peer_services,
            share_view,
            share_set_code,
            share_clear_code,
            share_request,
            share_status,
            share_approve,
            share_reject,
            share_revoke,
            shared_devices,
            probe_controller,
            set_controller,
            set_auto_connect,
            set_stun_server,
            set_control_plane_proxy,
            inspect_network,
            trace_connection,
            discover_local_proxies,
            gateway_view,
            gateway_set_enabled,
            gateway_set_listen_port,
            gateway_set_default,
            gateway_set_outbound_enabled,
            gateway_outbound_conflict,
            gateway_add_proxy,
            gateway_add_shadowsocks,
            gateway_import_access_key,
            gateway_import_node,
            gateway_set_mode,
            gateway_add_rule,
            gateway_update_rule,
            gateway_delete_rule,
            gateway_move_rule,
            gateway_set_default_target,
            gateway_preview_subscription,
            gateway_apply_subscription,
            gateway_refresh_subscription,
            gateway_delete_subscription,
            gateway_connections,
            gateway_disconnect_connection,
            system_processes,
            system_kill_process,
            https_debug_view,
            https_debug_set_settings,
            https_debug_generate_ca,
            https_debug_remove_ca,
            https_debug_requests,
            https_debug_clear_capture,
            module_view,
            module_preview,
            module_import,
            module_set_enabled,
            module_remove,
            system_proxy_status,
            system_proxy_set,
            gateway_remove_outbound,
            gateway_probe_outbound,
            gateway_discovery,
            gateway_adopt_discovered,
            exit_node_view,
            exit_provider_set,
            exit_provider_mode_set,
            exit_session_enable,
            exit_node_publish,
            exit_session_start,
            exit_session_stop,
            exit_node_withdraw,
            exit_node_request,
            exit_node_approve,
            exit_node_deny,
            exit_node_revoke,
            open_sharing_settings,
            complete_onboarding,
            set_inbound_remote,
            create_network,
            create_invite,
            request_join,
            join_status,
            pending_joins,
            approve_join,
            reject_join,
            members_view,
            voice_room,
            revoke_device,
            leave_network,
            refresh_directory,
            connect_device,
            disconnect_device,
            trust_device,
            untrust_device,
            grant_remote,
            revoke_remote,
            remote_service_status,
            open_screen_sharing,
            trust_ssh_host,
            ssh_setup,
            ssh_revoke,
            set_ssh_alias_enabled,
            open_terminal,
            terminal_write,
            terminal_resize,
            terminal_ack,
            terminal_diag_note,
            terminal_diag_event,
            terminal_close,
            terminal_end_remote,
            list_remote_sessions,
            end_remote_session_by_id,
            open_terminal_window,
            open_files_window,
            window_context,
            register_window_session,
            open_sftp,
            local_list,
            local_mkdir,
            local_rename,
            local_trash,
            sftp_list,
            sftp_mkdir,
            sftp_remove,
            sftp_rename,
            sftp_download,
            sftp_upload,
            sftp_cancel,
            sftp_close
        ])
        .build(tauri::generate_context!())
        .expect("failed to build MeshVia client");
    app.run(|app_handle, event| match event {
        // Window close and any in-app `app.exit()` request. Keep the event loop
        // alive until the shared cleanup pass finished.
        tauri::RunEvent::ExitRequested { api, .. } => {
            if EXIT_CLEANUP_STARTED.swap(true, Ordering::SeqCst) {
                return;
            }
            api.prevent_exit();
            let app = app_handle.clone();
            tauri::async_runtime::spawn(async move {
                if let Some(state) = app.try_state::<AppState>() {
                    if let Some(service) = state.service.get() {
                        let _ = service.shutdown_cleanup().await;
                    }
                }
                app.exit(0);
            });
        }
        // macOS terminates `Cmd+Q`, the Dock "Quit" item and an AppleScript
        // `quit` through `applicationWillTerminate:`; that path never emits
        // `ExitRequested`, so the listener and the system proxy used to survive
        // the process. Run the same idempotent pass synchronously here: after
        // this callback the process is gone and nothing may be deferred.
        tauri::RunEvent::Exit => {
            if let Some(state) = app_handle.try_state::<AppState>() {
                if let Some(service) = state.service.get() {
                    let report = service.shutdown_cleanup_blocking();
                    eprintln!(
                        "meshvia exit cleanup: gateway_stopped={} timed_out={} {}",
                        report.gateway_stopped, report.timed_out, report.detail
                    );
                }
            }
        }
        _ => {}
    });
}
