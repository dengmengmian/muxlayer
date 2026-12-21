//! Same-user Unix control server for the macOS UTUN development backend.
//!
//! The protocol is the existing `meshvia-control` newline-delimited JSON
//! protocol. The server accepts only Probe/Status/Capabilities/Snapshot/Start/
//! Stop/SelfTest, validates every Start against the fixed development ranges,
//! and authenticates the peer with `getpeereid` (same invoking UID).

use crate::Args;
use meshvia_control::{
    decode_request, encode_frame, Command, HostProbe, NativeCapabilities, NativeStatus, Response,
    ResponseBody, VpnStatus, MAX_FRAME_BYTES,
};
use meshvia_core::{InstanceConfig, MeshRuntime};
use meshvia_macos_utun::{
    chown_path, default_ranges, invoking_identity, peer_uid, DevRanges, Identity, UtunHost,
};
use meshvia_platform::{NetworkHost, TunConfig};
use meshvia_types::{ErrorCode, IpFamily, MeshError, PlatformKind, RuntimeState};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Mutex;

struct Active {
    runtime: Arc<MeshRuntime>,
    host: Arc<UtunHost>,
}

impl Clone for Active {
    fn clone(&self) -> Self {
        Self {
            runtime: self.runtime.clone(),
            host: self.host.clone(),
        }
    }
}

struct Server {
    socket: PathBuf,
    identity: Identity,
    ranges: DevRanges,
    state_path: PathBuf,
    state: Mutex<Option<Active>>,
    operation: Mutex<()>,
}

pub async fn run(args: Args) -> Result<(), MeshError> {
    let identity = invoking_identity()?;
    let socket = args
        .socket
        .clone()
        .unwrap_or_else(|| identity.socket_path());
    let state_path = identity.state_path();
    let server = Arc::new(Server {
        socket: socket.clone(),
        identity,
        ranges: default_ranges(),
        state_path: state_path.clone(),
        state: Mutex::new(None),
        operation: Mutex::new(()),
    });
    let listener = server.prepare_socket()?;
    println!(
        "backend=utun socket={} invoking_uid={}",
        socket.display(),
        server.identity.uid
    );
    if unsafe { libc::geteuid() } != 0 {
        eprintln!(
            "meshvia-dev-host: warning: not running as root; Probe works but Start will return PermissionDenied"
        );
    }
    let result = server.serve(listener).await;
    let _ = std::fs::remove_file(&socket);
    result
}

impl Server {
    fn prepare_socket(&self) -> Result<UnixListener, MeshError> {
        let Some(directory) = self.socket.parent() else {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "control socket has no parent directory",
            ));
        };
        let is_meshvia_directory =
            directory.file_name().and_then(|name| name.to_str()) == Some("MeshVia");
        let directory_existed = directory.exists();
        std::fs::create_dir_all(directory).map_err(|error| {
            MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                format!("creating {} failed: {error}", directory.display()),
            )
        })?;
        if std::fs::symlink_metadata(directory)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                format!(
                    "{} is a symlink; refusing to configure it as root",
                    directory.display()
                ),
            ));
        }
        if is_meshvia_directory || !directory_existed {
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).map_err(
                |error| {
                    MeshError::with_context(
                        ErrorCode::ControlUnauthorized,
                        format!("chmod {} failed: {error}", directory.display()),
                    )
                },
            )?;
        }
        if is_meshvia_directory {
            chown_path(directory, self.identity.uid, self.identity.gid)?;
        }
        if self.socket.exists() {
            if std::fs::symlink_metadata(&self.socket)
                .map(|metadata| metadata.file_type().is_symlink())
                .unwrap_or(false)
            {
                return Err(MeshError::with_context(
                    ErrorCode::ControlUnauthorized,
                    format!(
                        "{} is a symlink; refusing to replace it",
                        self.socket.display()
                    ),
                ));
            }
            match std::os::unix::net::UnixStream::connect(&self.socket) {
                Ok(_) => {
                    return Err(MeshError::with_context(
                        ErrorCode::AlreadyRunning,
                        format!(
                            "another MeshVia host is listening at {}; refusing to replace it",
                            self.socket.display()
                        ),
                    ));
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    let _ = std::fs::remove_file(&self.socket);
                }
                Err(error) => {
                    return Err(MeshError::with_context(
                        ErrorCode::ControlUnauthorized,
                        format!(
                            "cannot prove {} is stale ({error}); refusing to replace it",
                            self.socket.display()
                        ),
                    ));
                }
            }
        }
        if self.socket.as_os_str().as_encoded_bytes().len() >= 104 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "control socket path exceeds the Unix socket limit",
            ));
        }
        let listener = UnixListener::bind(&self.socket).map_err(|error| {
            MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                format!("binding {} failed: {error}", self.socket.display()),
            )
        })?;
        std::fs::set_permissions(&self.socket, std::fs::Permissions::from_mode(0o600)).map_err(
            |error| {
                MeshError::with_context(
                    ErrorCode::ControlUnauthorized,
                    format!("chmod {} failed: {error}", self.socket.display()),
                )
            },
        )?;
        chown_path(&self.socket, self.identity.uid, self.identity.gid)?;
        Ok(listener)
    }

    async fn serve(self: Arc<Self>, listener: UnixListener) -> Result<(), MeshError> {
        let mut terminate = tokio::signal::unix::signal(
            tokio::signal::unix::SignalKind::terminate(),
        )
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                format!("installing SIGTERM handler failed: {error}"),
            )
        })?;
        loop {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    println!("shutdown=signal");
                    break;
                }
                _ = terminate.recv() => {
                    println!("shutdown=sigterm");
                    break;
                }
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let server = self.clone();
                            tokio::spawn(async move {
                                server.handle_connection(stream).await;
                            });
                        }
                        Err(error) => {
                            eprintln!("meshvia-dev-host: accept failed: {error}");
                        }
                    }
                }
            }
        }
        self.shutdown().await;
        Ok(())
    }

    async fn shutdown(&self) {
        let _operation = self.operation.lock().await;
        let active = { self.state.lock().await.take() };
        if let Some(active) = active {
            match tokio::time::timeout(Duration::from_secs(15), active.runtime.stop()).await {
                Ok(Ok(())) => println!("shutdown_runtime=stopped"),
                Ok(Err(error)) => println!(
                    "shutdown_runtime_error={}",
                    serde_json::to_string(&error).unwrap_or_default()
                ),
                Err(_) => println!("shutdown_runtime_error=timeout"),
            }
        }
    }

    async fn handle_connection(&self, mut stream: UnixStream) {
        let uid = match peer_uid(stream.as_raw_fd()) {
            Ok(uid) => uid,
            Err(error) => {
                let _ = send_response(
                    &mut stream,
                    Response::error(
                        "unknown",
                        MeshError::with_context(
                            ErrorCode::ControlUnauthorized,
                            format!("getpeereid failed: {error}"),
                        ),
                    ),
                )
                .await;
                return;
            }
        };
        if uid != self.identity.uid {
            let _ = send_response(
                &mut stream,
                Response::error(
                    "unknown",
                    MeshError::with_context(
                        ErrorCode::ControlUnauthorized,
                        format!(
                            "peer uid {uid} does not match invoking uid {}",
                            self.identity.uid
                        ),
                    ),
                ),
            )
            .await;
            return;
        }
        let mut frame = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stream.read(&mut chunk).await {
                Ok(0) => break,
                Ok(count) => {
                    frame.extend_from_slice(&chunk[..count]);
                    if frame.len() > MAX_FRAME_BYTES + 1 {
                        let _ = send_response(
                            &mut stream,
                            Response::error(
                                "unknown",
                                MeshError::new(ErrorCode::ControlFrameTooLarge),
                            ),
                        )
                        .await;
                        return;
                    }
                    if frame.contains(&b'\n') {
                        break;
                    }
                }
                Err(error) => {
                    let _ = send_response(
                        &mut stream,
                        Response::error(
                            "unknown",
                            MeshError::with_context(
                                ErrorCode::ControlDisconnected,
                                error.to_string(),
                            ),
                        ),
                    )
                    .await;
                    return;
                }
            }
        }
        let request = match decode_request(&frame) {
            Ok(request) => request,
            Err(error) => {
                let _ = send_response(&mut stream, Response::error("unknown", error)).await;
                return;
            }
        };
        let body = self.handle(request.command).await;
        let _ = send_response(&mut stream, Response::new(request.id, body)).await;
    }

    async fn handle(&self, command: Command) -> ResponseBody {
        match command {
            Command::Probe => ResponseBody::Probe {
                probe: self.probe().await,
            },
            Command::Status => ResponseBody::Status {
                status: self.status().await,
            },
            Command::Capabilities => ResponseBody::Capabilities {
                capabilities: capabilities(),
            },
            Command::Snapshot => ResponseBody::Snapshot {
                snapshot: self.snapshot().await,
            },
            Command::Start { tunnel } => match self.start(tunnel).await {
                Ok(()) => ResponseBody::Accepted,
                Err(error) => ResponseBody::Error { error },
            },
            Command::Stop => match self.stop().await {
                Ok(()) => ResponseBody::Accepted,
                Err(error) => ResponseBody::Error { error },
            },
            Command::SelfTest { family, timeout_ms } => {
                match self.selftest(family, timeout_ms).await {
                    Ok(report) => ResponseBody::SelfTest { report },
                    Err(error) => ResponseBody::Error { error },
                }
            }
        }
    }

    async fn probe(&self) -> HostProbe {
        let active = { self.state.lock().await.clone() };
        HostProbe {
            status: status(active.as_ref()),
            capabilities: capabilities(),
            runtime: active.as_ref().map(|active| active.runtime.snapshot()),
        }
    }

    async fn status(&self) -> NativeStatus {
        let active = { self.state.lock().await.clone() };
        status(active.as_ref())
    }

    async fn snapshot(&self) -> Option<meshvia_core::RuntimeSnapshot> {
        let active = { self.state.lock().await.clone() };
        active.as_ref().map(|active| active.runtime.snapshot())
    }

    async fn start(&self, tunnel: TunConfig) -> Result<(), MeshError> {
        self.ranges.validate_tunnel(&tunnel)?;
        let _operation = self.operation.lock().await;
        if self.state.lock().await.is_some() {
            return Err(MeshError::new(ErrorCode::AlreadyRunning));
        }
        let mut config = InstanceConfig::new(
            tunnel.instance_id.clone(),
            tunnel.network_id,
            None,
            tunnel.display_name.clone(),
        );
        config.addresses = tunnel.addresses;
        config.mtu = tunnel.mtu;
        config.routes = tunnel.routes;
        config.dns_servers = tunnel.dns_servers;
        config.split_tunnel = tunnel.split_tunnel;
        config.packet_queue_capacity = 256;
        config.start_timeout = Duration::from_secs(20);
        config.stop_timeout = Duration::from_secs(10);
        config.selftest_timeout = Duration::from_secs(8);
        config.validate()?;
        let runtime = Arc::new(MeshRuntime::new(config)?);
        let host = Arc::new(UtunHost::new(
            self.ranges.clone(),
            self.state_path.clone(),
            (self.identity.uid, self.identity.gid),
        ));
        runtime.start(host.clone() as Arc<dyn NetworkHost>).await?;
        *self.state.lock().await = Some(Active { runtime, host });
        Ok(())
    }

    async fn stop(&self) -> Result<(), MeshError> {
        let _operation = self.operation.lock().await;
        let active = { self.state.lock().await.take() };
        let Some(active) = active else {
            return Ok(());
        };
        match active.runtime.stop().await {
            Ok(()) => Ok(()),
            Err(error) => {
                *self.state.lock().await = Some(active);
                Err(error)
            }
        }
    }

    async fn selftest(
        &self,
        family: IpFamily,
        timeout_ms: u32,
    ) -> Result<meshvia_types::SelfTestReport, MeshError> {
        let _operation = self.operation.lock().await;
        let active = { self.state.lock().await.clone() };
        let Some(active) = active else {
            return Err(MeshError::new(ErrorCode::NotRunning));
        };
        let timeout = Duration::from_millis(u64::from(timeout_ms.clamp(100, 60_000)));
        active
            .runtime
            .run_self_test_with_timeout(family, timeout)
            .await
    }
}

fn status(active: Option<&Active>) -> NativeStatus {
    let vpn_status = match active.map(|active| active.runtime.state()) {
        Some(RuntimeState::Running) => VpnStatus::Connected,
        Some(RuntimeState::Starting) => VpnStatus::Connecting,
        Some(RuntimeState::Stopping) => VpnStatus::Disconnecting,
        Some(RuntimeState::Failed) => VpnStatus::Invalid,
        Some(_) | None => VpnStatus::Disconnected,
    };
    let detail = match active.and_then(|active| active.host.interface_name()) {
        Some(ifname) => {
            format!("development backend: utun {ifname} (raw utun; no Network Extension)")
        }
        None => "development backend: utun (not started; no Network Extension)".to_owned(),
    };
    NativeStatus {
        platform: PlatformKind::MacOs,
        vpn_management_available: true,
        vpn_configured: active.is_some(),
        vpn_status,
        signed_build: false,
        detail: Some(detail),
    }
}

fn capabilities() -> NativeCapabilities {
    NativeCapabilities {
        platform: PlatformKind::MacOs,
        vpn_management: true,
        packet_tunnel: true,
        signed_build: false,
        host_version: "0.1.0-utun-dev".to_owned(),
    }
}

async fn send_response(stream: &mut UnixStream, response: Response) -> Result<(), MeshError> {
    let frame = encode_frame(&response)?;
    stream.write_all(&frame).await.map_err(|error| {
        MeshError::with_context(ErrorCode::ControlDisconnected, error.to_string())
    })?;
    let _ = stream.shutdown().await;
    Ok(())
}
