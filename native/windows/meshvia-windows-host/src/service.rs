use crate::WintunHost;
use meshvia_control::{
    decode_request, encode_frame, Command, HostProbe, NativeCapabilities, NativeStatus, Response,
    ResponseBody, VpnStatus, CONTROL_PIPE_NAME, MAX_FRAME_BYTES,
};
use meshvia_core::{InstanceConfig, MeshRuntime};
use meshvia_platform::TunConfig;
use meshvia_types::{ErrorCode, IpFamily, MeshError, PlatformKind, SelfTestReport};
use serde::Deserialize;
use std::ffi::{c_void, OsString};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

pub const SERVICE_NAME: &str = "MeshViaVpnHost";
pub const SERVICE_DISPLAY_NAME: &str = "MeshVia VPN Host";
const SERVICE_TYPE: ServiceType = ServiceType::OWN_PROCESS;

define_windows_service!(ffi_service_main, service_main);

pub fn run_service() -> windows_service::Result<()> {
    service_dispatcher::start(SERVICE_NAME, ffi_service_main)
}

fn service_main(_arguments: Vec<OsString>) {
    if let Err(error) = run_service_inner() {
        log(&format!("service failed: {error}"));
    }
}

#[derive(Debug, Deserialize)]
struct ServiceConfig {
    allowed_sid: String,
}

fn load_service_config() -> Result<ServiceConfig, MeshError> {
    let program_data = std::env::var_os("ProgramData").ok_or_else(|| {
        MeshError::with_context(ErrorCode::InvalidConfiguration, "ProgramData is not set")
    })?;
    let path = PathBuf::from(program_data)
        .join("MeshVia")
        .join("service.json");
    let bytes = std::fs::read(&path).map_err(|error| {
        MeshError::with_context(
            ErrorCode::NativeHostUnavailable,
            format!("cannot read {}: {error}", path.display()),
        )
    })?;
    let config: ServiceConfig = serde_json::from_slice(&bytes).map_err(|error| {
        MeshError::with_context(ErrorCode::InvalidConfiguration, error.to_string())
    })?;
    if !valid_sid(&config.allowed_sid) {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "allowed_sid is not a valid SID",
        ));
    }
    Ok(config)
}

/// SID characters are restricted so the value cannot inject extra SDDL ACEs.
fn valid_sid(sid: &str) -> bool {
    sid.starts_with("S-1-")
        && sid.len() <= 184
        && sid
            .chars()
            .all(|c| c.is_ascii_digit() || c == '-' || c == 'S')
}

struct PipeSecurity {
    attributes: SECURITY_ATTRIBUTES,
}

unsafe impl Send for PipeSecurity {}
unsafe impl Sync for PipeSecurity {}

impl PipeSecurity {
    fn new(allowed_sid: &str) -> Result<Self, MeshError> {
        // SYSTEM and Administrators retain full control; the installing user can
        // connect. No other local user is granted access.
        let sddl = format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{allowed_sid})");
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let converted = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if converted == 0 || descriptor.is_null() {
            return Err(MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                "failed to build the control pipe security descriptor",
            ));
        }
        // The descriptor is intentionally kept for the service lifetime. The
        // kernel copies it when each pipe instance is created.
        Ok(Self {
            attributes: SECURITY_ATTRIBUTES {
                nLength: u32::try_from(std::mem::size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            },
        })
    }

    fn raw(&mut self) -> *mut c_void {
        &mut self.attributes as *mut SECURITY_ATTRIBUTES as *mut c_void
    }
}

struct ServiceRuntime {
    operation: tokio::sync::Mutex<()>,
    runtime: Mutex<Option<Arc<MeshRuntime>>>,
}

impl ServiceRuntime {
    fn new() -> Self {
        Self {
            operation: tokio::sync::Mutex::new(()),
            runtime: Mutex::new(None),
        }
    }

    fn current(&self) -> Option<Arc<MeshRuntime>> {
        self.runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn set(&self, runtime: Option<Arc<MeshRuntime>>) {
        *self
            .runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = runtime;
    }
}

fn run_service_inner() -> Result<(), Box<dyn std::error::Error>> {
    let config = load_service_config().map_err(|error| format!("{error}"))?;
    let mut security = PipeSecurity::new(&config.allowed_sid).map_err(|e| format!("{e}"))?;
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let event_handler = move |control| -> ServiceControlHandlerResult {
        match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                let _ = shutdown_tx.send(true);
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    };
    let status_handle = service_control_handler::register(SERVICE_NAME, event_handler)?;
    status_handle.set_service_status(ServiceStatus {
        service_type: SERVICE_TYPE,
        current_state: ServiceState::Running,
        controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    })?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let state = Arc::new(ServiceRuntime::new());
    log("VPN host service started");
    runtime.block_on(pipe_loop(state.clone(), &mut security, shutdown_rx))?;
    // Stop the active runtime before the process exits so leases revert and the
    // Wintun adapter is closed. A failure is logged but the service still exits.
    runtime.block_on(async {
        if let Some(active) = state.current() {
            if let Err(error) = active.stop().await {
                log(&format!(
                    "runtime stop during service shutdown failed: {error}"
                ));
            }
            state.set(None);
        }
    });
    log("VPN host service stopped");
    status_handle.set_service_status(ServiceStatus {
        service_type: SERVICE_TYPE,
        current_state: ServiceState::Stopped,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    })?;
    Ok(())
}

async fn pipe_loop(
    state: Arc<ServiceRuntime>,
    security: &mut PipeSecurity,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut first = true;
    loop {
        if *shutdown.borrow() {
            break;
        }
        let mut options = ServerOptions::new();
        if first {
            options.first_pipe_instance(true);
            first = false;
        }
        let server = unsafe {
            options.create_with_security_attributes_raw(CONTROL_PIPE_NAME, security.raw())
        }?;
        tokio::select! {
            changed = shutdown.changed() => {
                let _ = changed;
                break;
            }
            connection = server.connect() => {
                if let Err(error) = connection {
                    log(&format!("pipe accept failed: {error}"));
                    continue;
                }
                let state = state.clone();
                tokio::spawn(async move {
                    handle_connection(server, state).await;
                });
            }
        }
    }
    Ok(())
}

async fn handle_connection(mut server: NamedPipeServer, state: Arc<ServiceRuntime>) {
    let frame = match tokio::time::timeout(Duration::from_secs(10), read_frame(&mut server)).await {
        Ok(Ok(Some(frame))) => frame,
        Ok(Ok(None)) => return,
        Ok(Err(error)) => {
            let _ = write_response(&mut server, Response::error("unknown", error)).await;
            return;
        }
        Err(_) => return,
    };
    let request = match decode_request(&frame) {
        Ok(request) => request,
        Err(error) => {
            let _ = write_response(&mut server, Response::error("unknown", error)).await;
            return;
        }
    };
    let body = dispatch(&state, request.command).await;
    let _ = write_response(&mut server, Response::new(request.id, body)).await;
}

async fn read_frame(server: &mut NamedPipeServer) -> Result<Option<Vec<u8>>, MeshError> {
    let mut data = Vec::new();
    let mut buffer = [0u8; 4096];
    while data.len() <= MAX_FRAME_BYTES {
        let read = server.read(&mut buffer).await.map_err(|error| {
            MeshError::with_context(ErrorCode::ControlDisconnected, error.to_string())
        })?;
        if read == 0 {
            return Ok(None);
        }
        data.extend_from_slice(&buffer[..read]);
        if let Some(newline) = data.iter().position(|byte| *byte == b'\n') {
            data.truncate(newline + 1);
            return Ok(Some(data));
        }
    }
    Err(MeshError::new(ErrorCode::ControlFrameTooLarge))
}

async fn write_response(server: &mut NamedPipeServer, response: Response) -> Result<(), MeshError> {
    let frame = encode_frame(&response)?;
    server.write_all(&frame).await.map_err(|error| {
        MeshError::with_context(ErrorCode::ControlDisconnected, error.to_string())
    })?;
    server
        .flush()
        .await
        .map_err(|error| MeshError::with_context(ErrorCode::ControlDisconnected, error.to_string()))
}

async fn dispatch(state: &ServiceRuntime, command: Command) -> ResponseBody {
    match command {
        Command::Probe => ResponseBody::Probe {
            probe: probe(state).await,
        },
        Command::Status => ResponseBody::Status {
            status: status(state),
        },
        Command::Capabilities => ResponseBody::Capabilities {
            capabilities: capabilities(),
        },
        Command::Snapshot => ResponseBody::Snapshot {
            snapshot: state.current().map(|runtime| runtime.snapshot()),
        },
        Command::Start { tunnel } => match start(state, tunnel).await {
            Ok(()) => ResponseBody::Accepted,
            Err(error) => ResponseBody::Error { error },
        },
        Command::Stop => match stop(state).await {
            Ok(()) => ResponseBody::Accepted,
            Err(error) => ResponseBody::Error { error },
        },
        Command::SelfTest { family, timeout_ms } => match selftest(state, family, timeout_ms).await
        {
            Ok(report) => ResponseBody::SelfTest { report },
            Err(error) => ResponseBody::Error { error },
        },
    }
}

async fn probe(state: &ServiceRuntime) -> HostProbe {
    HostProbe {
        status: status(state),
        capabilities: capabilities(),
        runtime: state.current().map(|runtime| runtime.snapshot()),
    }
}

fn status(state: &ServiceRuntime) -> NativeStatus {
    let runtime = state.current();
    let vpn_status = match runtime.as_ref().map(|runtime| runtime.state()) {
        None => VpnStatus::Disconnected,
        Some(meshvia_types::RuntimeState::Running) => VpnStatus::Connected,
        Some(meshvia_types::RuntimeState::Starting) => VpnStatus::Connecting,
        Some(meshvia_types::RuntimeState::Stopping) => VpnStatus::Disconnecting,
        Some(meshvia_types::RuntimeState::Failed) => VpnStatus::Invalid,
        Some(_) => VpnStatus::Disconnected,
    };
    let detail = if !WintunHost::available() {
        Some("wintun.dll is not available; install a licensed Wintun binary".to_owned())
    } else {
        None
    };
    NativeStatus {
        platform: PlatformKind::Windows,
        vpn_management_available: true,
        vpn_configured: runtime.is_some(),
        vpn_status,
        // Authenticode verification is not implemented in P0. Never claim a
        // signed build without checking it.
        signed_build: false,
        detail,
    }
}

fn capabilities() -> NativeCapabilities {
    NativeCapabilities {
        platform: PlatformKind::Windows,
        vpn_management: true,
        packet_tunnel: WintunHost::available(),
        signed_build: false,
        host_version: env!("CARGO_PKG_VERSION").to_owned(),
    }
}

async fn start(state: &ServiceRuntime, tunnel: TunConfig) -> Result<(), MeshError> {
    let _operation = state.operation.lock().await;
    if state.current().is_some() {
        return Err(MeshError::new(ErrorCode::AlreadyRunning));
    }
    tunnel.validate()?;
    let instance_id = tunnel.instance_id.clone();
    let mut config = InstanceConfig::new(
        instance_id,
        tunnel.network_id,
        None,
        tunnel.display_name.clone(),
    );
    config.addresses = tunnel.addresses;
    config.mtu = tunnel.mtu;
    config.routes = tunnel.routes;
    config.dns_servers = tunnel.dns_servers;
    config.split_tunnel = tunnel.split_tunnel;
    config.validate()?;
    let runtime = MeshRuntime::new(config)?;
    let runtime = Arc::new(runtime);
    let host = Arc::new(WintunHost::new());
    runtime.start(host).await?;
    state.set(Some(runtime));
    Ok(())
}

async fn stop(state: &ServiceRuntime) -> Result<(), MeshError> {
    let _operation = state.operation.lock().await;
    let Some(runtime) = state.current() else {
        return Ok(());
    };
    runtime.stop().await?;
    state.set(None);
    Ok(())
}

async fn selftest(
    state: &ServiceRuntime,
    family: IpFamily,
    timeout_ms: u32,
) -> Result<SelfTestReport, MeshError> {
    let _operation = state.operation.lock().await;
    let runtime = state
        .current()
        .ok_or_else(|| MeshError::new(ErrorCode::NotRunning))?;
    let timeout = Duration::from_millis(u64::from(timeout_ms.clamp(100, 60_000)));
    runtime.run_self_test_with_timeout(family, timeout).await
}

fn log(message: &str) {
    let Some(program_data) = std::env::var_os("ProgramData") else {
        return;
    };
    let path = PathBuf::from(program_data)
        .join("MeshVia")
        .join("service.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{}", message);
    }
}
