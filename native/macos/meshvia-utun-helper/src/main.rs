//! `meshvia-utun-helper`: minimal-privilege UTUN broker.
//!
//! The only privileged operation this process performs is creating a utun
//! interface with one IPv4 and one IPv6 address from the fixed development
//! ranges, then relaying IP packets over an authenticated Unix socket. It does
//! not read device keys, does not execute commands, does not modify DNS or the
//! default route, and never accepts an address outside the development ranges.
//!
//! The desktop agent runs as the logged-in user; this helper runs as root
//! under a LaunchDaemon and accepts only the configured user (peer UID). One
//! tunnel is served at a time. When the agent disconnects or crashes, the
//! socket closes, the utun fd is dropped, and the interface disappears.

#![cfg(target_os = "macos")]

mod exit;

use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use exit::{
    ExitActivateRequest, ExitCapabilitiesView, ExitDiagnosticsView, ExitManager, ExitReleaseMode,
    ExitRenewRequest, ExitStatusView, RealExitSystem, TunnelBinding,
};
use meshvia_macos_utun::{default_ranges, UtunHost};
use meshvia_platform::utun_frame::{write_frame, FrameReader, MAX_FRAME_LEN};
use meshvia_platform::{NetworkHost, TunConfig};
use meshvia_types::{ErrorCode, MeshError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::timeout;

const MAX_REQUEST: usize = 64 * 1024;
/// Bounded hand-off per direction. A full queue is explicit backpressure; it
/// must never turn into a blocking write that stops the opposite direction.
const TUNNEL_QUEUE: usize = 256;
/// A write that cannot complete in this window means the peer or the utun is
/// wedged. Closing the tunnel lets the agent's supervisor recover it instead
/// of leaving a silent, permanently connected session.
const WRITE_STALL_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Status,
    Open {
        config: TunConfig,
    },
    ExitCapabilities,
    ExitActivate {
        request: ExitActivateRequest,
    },
    ExitRenew {
        request: ExitRenewRequest,
    },
    ExitStatus,
    ExitDiagnostics,
    ExitDeactivate {
        /// When set, only this exact activation may be released. The desktop
        /// sends the id it owns so a late stop cannot tear down a replacement.
        #[serde(default)]
        activation_id: Option<u64>,
        #[serde(default = "default_release_mode")]
        mode: ExitReleaseMode,
    },
}

fn default_release_mode() -> ExitReleaseMode {
    ExitReleaseMode::Stop
}

#[derive(Debug, Default, serde::Serialize)]
struct Reply {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    ifname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<MeshError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    capabilities: Option<ExitCapabilitiesView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit_status: Option<ExitStatusView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostics: Option<ExitDiagnosticsView>,
}

impl Reply {
    fn success() -> Self {
        Self {
            ok: true,
            ..Self::default()
        }
    }

    fn failure(error: MeshError) -> Self {
        Self {
            ok: false,
            error: Some(error),
            ..Self::default()
        }
    }
}

struct Args {
    socket: PathBuf,
    uid: u32,
    gid: u32,
    state: PathBuf,
    exit_journal: PathBuf,
    exit_log: PathBuf,
    controller_public: Option<[u8; 32]>,
}

fn usage() -> &'static str {
    "usage: meshvia-utun-helper --socket PATH --uid UID --gid GID --state PATH\n       [--exit-journal PATH] [--exit-log PATH] [--controller-pubkey HEX]\n       meshvia-utun-helper --emergency-stop-exit [--exit-journal PATH] [--exit-log PATH]\n       meshvia-utun-helper --version"
}

fn parse_args() -> Result<Args, String> {
    let mut socket = None;
    let mut uid = None;
    let mut gid = None;
    let mut state = None;
    let mut exit_journal = None;
    let mut exit_log = None;
    let mut controller_public = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--socket" => {
                socket = Some(PathBuf::from(
                    arguments.next().ok_or("--socket needs a value")?,
                ))
            }
            "--uid" => {
                uid = Some(
                    arguments
                        .next()
                        .ok_or("--uid needs a value")?
                        .parse()
                        .map_err(|_| "--uid must be a number")?,
                )
            }
            "--gid" => {
                gid = Some(
                    arguments
                        .next()
                        .ok_or("--gid needs a value")?
                        .parse()
                        .map_err(|_| "--gid must be a number")?,
                )
            }
            "--state" => {
                state = Some(PathBuf::from(
                    arguments.next().ok_or("--state needs a value")?,
                ))
            }
            "--exit-journal" => {
                exit_journal = Some(PathBuf::from(
                    arguments.next().ok_or("--exit-journal needs a value")?,
                ))
            }
            "--exit-log" => {
                exit_log = Some(PathBuf::from(
                    arguments.next().ok_or("--exit-log needs a value")?,
                ))
            }
            "--controller-pubkey" => {
                let raw = arguments
                    .next()
                    .ok_or("--controller-pubkey needs a value")?;
                let bytes = hex::decode(&raw).map_err(|_| "--controller-pubkey must be hex")?;
                controller_public = Some(
                    bytes
                        .try_into()
                        .map_err(|_| "--controller-pubkey must be exactly 32 bytes")?,
                );
            }
            "--help" | "-h" => return Err("help".to_owned()),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    let state = state.ok_or("--state is required")?;
    Ok(Args {
        socket: socket.ok_or("--socket is required")?,
        uid: uid.ok_or("--uid is required")?,
        gid: gid.ok_or("--gid is required")?,
        exit_journal: exit_journal.unwrap_or_else(|| {
            PathBuf::from("/Library/Application Support/MeshVia/exit-state.json")
        }),
        exit_log: exit_log.unwrap_or_else(|| PathBuf::from("/var/log/meshvia-exit-events.log")),
        state,
        controller_public,
    })
}

fn prepare_socket(socket: &Path, uid: u32, gid: u32) -> Result<UnixListener, MeshError> {
    if let Some(parent) = socket.parent() {
        if !parent.exists() {
            std::fs::create_dir_all(parent).map_err(|error| {
                MeshError::with_context(
                    ErrorCode::ControlUnauthorized,
                    format!("creating {} failed: {error}", parent.display()),
                )
            })?;
        }
        if std::fs::symlink_metadata(parent)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                format!("{} is a symlink; refusing to use it", parent.display()),
            ));
        }
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755)).map_err(
            |error| {
                MeshError::with_context(
                    ErrorCode::ControlUnauthorized,
                    format!("chmod {} failed: {error}", parent.display()),
                )
            },
        )?;
    }
    if socket.exists() {
        match std::os::unix::net::UnixStream::connect(socket) {
            Ok(_) => {
                return Err(MeshError::with_context(
                    ErrorCode::AlreadyRunning,
                    format!("another helper is listening at {}", socket.display()),
                ))
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                let _ = std::fs::remove_file(socket);
            }
            Err(error) => {
                return Err(MeshError::with_context(
                    ErrorCode::ControlUnauthorized,
                    format!("cannot prove {} is stale: {error}", socket.display()),
                ))
            }
        }
    }
    let listener = UnixListener::bind(socket).map_err(|error| {
        MeshError::with_context(
            ErrorCode::NativeHostUnavailable,
            format!("binding {} failed: {error}", socket.display()),
        )
    })?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600)).map_err(|error| {
        MeshError::with_context(
            ErrorCode::ControlUnauthorized,
            format!("chmod {} failed: {error}", socket.display()),
        )
    })?;
    chown(socket, uid, gid)?;
    Ok(listener)
}

fn chown(path: &Path, uid: u32, gid: u32) -> Result<(), MeshError> {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    let result = unsafe { libc::chown(bytes.as_ptr() as *const libc::c_char, uid, gid) };
    if result != 0 {
        return Err(MeshError::with_context(
            ErrorCode::ControlUnauthorized,
            format!(
                "chown {} failed: {}",
                path.display(),
                std::io::Error::last_os_error()
            ),
        ));
    }
    Ok(())
}

fn peer_uid(stream: &UnixStream) -> Result<u32, MeshError> {
    let mut uid = 0;
    let mut gid = 0;
    let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    if result != 0 {
        return Err(MeshError::with_context(
            ErrorCode::ControlUnauthorized,
            format!("getpeereid failed: {}", std::io::Error::last_os_error()),
        ));
    }
    Ok(uid)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn expiry_deadline(expires_at_ms: u64) -> tokio::time::Instant {
    tokio::time::Instant::now()
        + Duration::from_millis(expires_at_ms.saturating_sub(now_ms()).max(1))
}

async fn read_request_line(stream: &mut UnixStream) -> Result<Option<Vec<u8>>, MeshError> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let count = stream.read(&mut byte).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading request failed: {error}"),
            )
        })?;
        if count == 0 {
            return Ok(None);
        }
        if byte[0] == b'\n' {
            return Ok(Some(buffer));
        }
        buffer.push(byte[0]);
        if buffer.len() > MAX_REQUEST {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                "helper request exceeds 64 KiB",
            ));
        }
    }
}

async fn write_reply(stream: &mut UnixStream, reply: &Reply) -> Result<(), MeshError> {
    let mut bytes = serde_json::to_vec(reply)
        .map_err(|error| MeshError::with_context(ErrorCode::InternalError, error.to_string()))?;
    bytes.push(b'\n');
    stream.write_all(&bytes).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("writing reply failed: {error}"),
        )
    })
}

/// A packet-level rejection concerns one packet, not the frame stream. The
/// helper must drop it and keep serving; a hostile or oversized packet may not
/// destroy the whole tunnel.
fn packet_level_error(error: &MeshError) -> bool {
    matches!(
        error.code,
        ErrorCode::PacketTooLong
            | ErrorCode::PacketTooShort
            | ErrorCode::UnsupportedPacket
            | ErrorCode::InvalidIpVersion
            | ErrorCode::InvalidLength
    )
}

async fn serve_tunnel(
    mut stream: UnixStream,
    host: Arc<UtunHost>,
    config: TunConfig,
    tunnel_state: Arc<Mutex<Option<TunnelBinding>>>,
) -> Result<(), MeshError> {
    let mut device = match host.open_tun(&config).await {
        Ok(device) => device,
        Err(error) => {
            let _ = write_reply(
                &mut stream,
                &Reply {
                    ok: false,
                    ifname: None,
                    active: None,
                    error: Some(error.clone()),
                    ..Reply::default()
                },
            )
            .await;
            return Err(error);
        }
    };
    // The broker installs the validated host routes itself and holds their
    // lease for the lifetime of the tunnel. The runtime still calls its own
    // apply_routes as a no-op after this reply.
    let route_lease = if config.routes.is_empty() {
        None
    } else {
        match host.apply_routes(&config.routes).await {
            Ok(lease) => Some(lease),
            Err(error) => {
                let _ = device.close().await;
                let _ = write_reply(
                    &mut stream,
                    &Reply {
                        ok: false,
                        ifname: None,
                        active: None,
                        error: Some(error.clone()),
                        ..Reply::default()
                    },
                )
                .await;
                return Err(error);
            }
        }
    };
    let ifname = host.interface_name().unwrap_or_else(|| "utun?".to_owned());
    let overlay = config.ipv4().ok_or_else(|| {
        MeshError::with_context(
            ErrorCode::MissingTunnelAddress,
            "the exit tunnel needs an IPv4 overlay address",
        )
    })?;
    // Create both direction handles before replying so a failure can still be
    // reported to the agent and cleaned up with the route lease.
    let mut utun_reader = match device.duplicate().await {
        Ok(handle) => handle,
        Err(error) => {
            if let Some(lease) = route_lease {
                let _ = lease.revert().await;
            }
            let _ = device.close().await;
            let _ = write_reply(
                &mut stream,
                &Reply {
                    ok: false,
                    ifname: None,
                    active: None,
                    error: Some(error.clone()),
                    ..Reply::default()
                },
            )
            .await;
            return Err(error);
        }
    };
    let mut utun_writer = match device.duplicate().await {
        Ok(handle) => handle,
        Err(error) => {
            if let Some(lease) = route_lease {
                let _ = lease.revert().await;
            }
            let _ = device.close().await;
            let _ = write_reply(
                &mut stream,
                &Reply {
                    ok: false,
                    ifname: None,
                    active: None,
                    error: Some(error.clone()),
                    ..Reply::default()
                },
            )
            .await;
            return Err(error);
        }
    };
    if let Err(error) = write_reply(
        &mut stream,
        &Reply {
            ok: true,
            ifname: Some(ifname.clone()),
            active: None,
            error: None,
            capabilities: None,
            exit_status: None,
            diagnostics: None,
        },
    )
    .await
    {
        if let Some(lease) = route_lease {
            let _ = lease.revert().await;
        }
        let _ = device.close().await;
        return Err(error);
    }
    // Publish ownership after the client has the open reply. An exit
    // activation for a different interface is rejected.
    *tunnel_state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(TunnelBinding {
        ifname: ifname.clone(),
        ipv4: overlay,
    });
    // Separate descriptors for the two directions. One blocked write can no
    // longer stop the opposite read; that circular wait was the silent
    // full-duplex stall reproduced with a sustained 100 MiB upload.
    let (reader, mut writer) = stream.into_split();
    let mut frames = FrameReader::new(reader, MAX_FRAME_LEN);
    let (to_utun, mut from_agent) = mpsc::channel::<Option<Vec<u8>>>(TUNNEL_QUEUE);
    let (to_agent, mut from_utun) = mpsc::channel::<Vec<u8>>(TUNNEL_QUEUE);
    let dropped = Arc::new(AtomicU64::new(0));
    let mut tasks = JoinSet::new();

    tasks.spawn(async move {
        loop {
            match frames.read_frame().await {
                Ok(Some(packet)) => {
                    if to_utun.send(Some(packet.to_vec())).await.is_err() {
                        break;
                    }
                }
                Ok(None) => {
                    let _ = to_utun.send(None).await;
                    break;
                }
                Err(error) => {
                    eprintln!("meshvia-utun-helper: socket read failed: {error}");
                    break;
                }
            }
        }
    });

    let utun_drops = dropped.clone();
    tasks.spawn(async move {
        let mut buffer = vec![0u8; MAX_FRAME_LEN];
        loop {
            match utun_reader.read_packet(&mut buffer).await {
                Ok(length) => {
                    if to_agent.send(buffer[..length].to_vec()).await.is_err() {
                        break;
                    }
                }
                Err(error) if packet_level_error(&error) => {
                    let total = utun_drops.fetch_add(1, Ordering::Relaxed) + 1;
                    if total <= 4 || total % 64 == 0 {
                        eprintln!("meshvia-utun-helper: dropped utun packet #{total}: {error}");
                    }
                }
                Err(error) => {
                    eprintln!("meshvia-utun-helper: utun read failed: {error}");
                    break;
                }
            }
        }
    });

    let write_drops = dropped.clone();
    tasks.spawn(async move {
        while let Some(frame) = from_agent.recv().await {
            let Some(packet) = frame else { break };
            match timeout(WRITE_STALL_TIMEOUT, utun_writer.write_packet(&packet)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) if packet_level_error(&error) => {
                    let total = write_drops.fetch_add(1, Ordering::Relaxed) + 1;
                    if total <= 4 || total % 64 == 0 {
                        eprintln!("meshvia-utun-helper: dropped local packet #{total}: {error}");
                    }
                }
                Ok(Err(error)) => {
                    eprintln!("meshvia-utun-helper: utun write failed: {error}");
                    break;
                }
                Err(_) => {
                    eprintln!(
                        "meshvia-utun-helper: utun write stalled for {}s; closing the tunnel",
                        WRITE_STALL_TIMEOUT.as_secs()
                    );
                    break;
                }
            }
        }
    });

    tasks.spawn(async move {
        while let Some(packet) = from_utun.recv().await {
            match timeout(WRITE_STALL_TIMEOUT, write_frame(&mut writer, &packet)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    eprintln!("meshvia-utun-helper: socket write failed: {error}");
                    break;
                }
                Err(_) => {
                    eprintln!(
                        "meshvia-utun-helper: socket write stalled for {}s; closing the tunnel",
                        WRITE_STALL_TIMEOUT.as_secs()
                    );
                    break;
                }
            }
        }
        let _ = timeout(Duration::from_secs(1), writer.shutdown()).await;
    });

    // The first ended direction retires the whole tunnel. Aborting the tasks
    // drops the duplicated utun descriptors before the original device closes
    // the interface.
    let _ = tasks.join_next().await;
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    if let Some(lease) = route_lease {
        if let Err(error) = lease.revert().await {
            eprintln!("meshvia-utun-helper: route revert failed: {error}");
        }
    }
    {
        let mut binding = tunnel_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if binding.as_ref().map(|binding| binding.ifname.as_str()) == Some(ifname.as_str()) {
            *binding = None;
        }
    }
    let _ = device.close().await;
    Ok(())
}

async fn run(args: Args) -> Result<(), MeshError> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(MeshError::with_context(
            ErrorCode::PermissionDenied,
            "meshvia-utun-helper must run as root",
        ));
    }
    if args.uid == 0 {
        return Err(MeshError::with_context(
            ErrorCode::ControlUnauthorized,
            "refusing to serve the root user; pass the desktop user's uid",
        ));
    }
    // Recover before creating the socket: a previous crash must not leave
    // forwarding, PF state or routes running while this instance starts.
    let exit_system = Arc::new(RealExitSystem::new(
        args.exit_journal.clone(),
        args.exit_log.clone(),
    ));
    let exit = Arc::new(ExitManager::new(exit_system, args.controller_public));
    exit.recover()?;
    let listener = prepare_socket(&args.socket, args.uid, args.gid)?;
    println!(
        "meshvia-utun-helper socket={} uid={} pid={}",
        args.socket.display(),
        args.uid,
        std::process::id()
    );
    let active = Arc::new(AtomicBool::new(false));
    let tunnel_state: Arc<Mutex<Option<TunnelBinding>>> = Arc::new(Mutex::new(None));
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|error| {
            MeshError::with_context(ErrorCode::NativeHostUnavailable, error.to_string())
        })?;
        match peer_uid(&stream) {
            Ok(uid) if uid == args.uid => {}
            Ok(uid) => {
                eprintln!("meshvia-utun-helper: rejected peer uid {uid}");
                let _ = write_reply(
                    &mut stream,
                    &Reply::failure(MeshError::new(ErrorCode::ControlUnauthorized)),
                )
                .await;
                continue;
            }
            Err(error) => {
                eprintln!("meshvia-utun-helper: peer authentication failed: {error}");
                continue;
            }
        }
        let request = match read_request_line(&mut stream).await {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(error) => {
                let _ = write_reply(&mut stream, &Reply::failure(error)).await;
                continue;
            }
        };
        let request: Request = match serde_json::from_slice(&request) {
            Ok(request) => request,
            Err(_) => {
                let _ = write_reply(
                    &mut stream,
                    &Reply::failure(MeshError::new(ErrorCode::InvalidFrame)),
                )
                .await;
                continue;
            }
        };
        match request {
            Request::Status => {
                let mut reply = Reply::success();
                reply.active = Some(active.load(Ordering::SeqCst));
                let _ = write_reply(&mut stream, &reply).await;
            }
            Request::Open { config } => {
                if active
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
                {
                    let mut reply = Reply::failure(MeshError::new(ErrorCode::AlreadyRunning));
                    reply.active = Some(true);
                    let _ = write_reply(&mut stream, &reply).await;
                    continue;
                }
                let host = Arc::new(UtunHost::new(
                    default_ranges(),
                    args.state.clone(),
                    (args.uid, args.gid),
                ));
                let active = active.clone();
                let tunnel_state = tunnel_state.clone();
                tokio::spawn(async move {
                    if let Err(error) = serve_tunnel(stream, host, config, tunnel_state).await {
                        eprintln!("meshvia-utun-helper: tunnel ended: {error}");
                    }
                    active.store(false, Ordering::SeqCst);
                });
            }
            Request::ExitCapabilities => {
                let mut reply = Reply::success();
                reply.capabilities = Some(exit.capabilities());
                let _ = write_reply(&mut stream, &reply).await;
            }
            Request::ExitStatus => {
                let mut reply = Reply::success();
                reply.exit_status = exit.status();
                let _ = write_reply(&mut stream, &reply).await;
            }
            Request::ExitDiagnostics => {
                let manager = exit.clone();
                match tokio::task::spawn_blocking(move || manager.diagnostics()).await {
                    Ok(diagnostics) => {
                        let mut reply = Reply::success();
                        reply.diagnostics = Some(diagnostics);
                        let _ = write_reply(&mut stream, &reply).await;
                    }
                    Err(error) => {
                        let _ = write_reply(
                            &mut stream,
                            &Reply::failure(MeshError::with_context(
                                ErrorCode::TaskJoinFailed,
                                error.to_string(),
                            )),
                        )
                        .await;
                    }
                }
            }
            Request::ExitDeactivate {
                activation_id,
                mode,
            } => {
                let manager = exit.clone();
                let result = tokio::task::spawn_blocking(move || {
                    manager.deactivate(activation_id, mode, "requested by the desktop")
                })
                .await
                .map_err(|error| {
                    MeshError::with_context(ErrorCode::TaskJoinFailed, error.to_string())
                })?;
                match result {
                    Ok(()) => {
                        let _ = write_reply(&mut stream, &Reply::success()).await;
                    }
                    Err(error) => {
                        let _ = write_reply(&mut stream, &Reply::failure(error)).await;
                    }
                }
            }
            Request::ExitRenew { .. } => {
                let _ = write_reply(
                    &mut stream,
                    &Reply::failure(MeshError::with_context(
                        ErrorCode::NotRunning,
                        "renewal requires an active activation on this control connection",
                    )),
                )
                .await;
            }
            Request::ExitActivate { request } => {
                let binding = tunnel_state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                let Some(binding) = binding else {
                    let _ = write_reply(
                        &mut stream,
                        &Reply::failure(MeshError::with_context(
                            ErrorCode::NotRunning,
                            "no UTUN tunnel is open for exit activation",
                        )),
                    )
                    .await;
                    continue;
                };
                let manager = exit.clone();
                let result =
                    tokio::task::spawn_blocking(move || manager.activate(&request, &binding))
                        .await
                        .map_err(|error| {
                            MeshError::with_context(ErrorCode::TaskJoinFailed, error.to_string())
                        })?;
                let status = match result {
                    Ok(status) => status,
                    Err(error) => {
                        let _ = write_reply(&mut stream, &Reply::failure(error)).await;
                        continue;
                    }
                };
                let mut reply = Reply::success();
                reply.exit_status = Some(status.clone());
                if let Err(error) = write_reply(&mut stream, &reply).await {
                    // The client never learned that activation succeeded;
                    // release the resources immediately instead of waiting for
                    // a socket that is already gone.
                    let manager = exit.clone();
                    let activation_id = status.activation_id;
                    let _ = tokio::task::spawn_blocking(move || {
                        manager.deactivate(
                            Some(activation_id),
                            ExitReleaseMode::Block,
                            "activation reply could not be delivered",
                        )
                    })
                    .await;
                    eprintln!("meshvia-utun-helper: exit activation reply failed: {error}");
                    continue;
                }
                // The activation is owned by this control connection. Closing
                // it (desktop crash, deactivate, malformed framing, or grant
                // expiry without a renewal) releases the system resources.
                // The same connection carries renewals so the expiry deadline
                // and the resource owner cannot diverge.
                let manager = exit.clone();
                let activation_tunnel = tunnel_state.clone();
                let activation_id = status.activation_id;
                tokio::spawn(async move {
                    let mut deadline = expiry_deadline(status.expires_at_ms);
                    loop {
                        let line = tokio::select! {
                            _ = tokio::time::sleep_until(deadline) => {
                                let manager = manager.clone();
                                let _ = tokio::task::spawn_blocking(move || {
                                    manager.deactivate(Some(activation_id), ExitReleaseMode::Block, "grant expired without renewal")
                                })
                                .await;
                                return;
                            }
                            line = read_request_line(&mut stream) => match line {
                                Ok(Some(line)) => line,
                                Ok(None) => {
                                    let manager = manager.clone();
                                    let _ = tokio::task::spawn_blocking(move || {
                                        manager.deactivate(Some(activation_id), ExitReleaseMode::Block, "control socket closed")
                                    })
                                    .await;
                                    return;
                                }
                                Err(error) => {
                                    let _ = write_reply(&mut stream, &Reply::failure(error)).await;
                                    // Framing is unrecoverable; a caller whose
                                    // requests can no longer be parsed must not
                                    // keep forwarding alive.
                                    let manager = manager.clone();
                                    let _ = tokio::task::spawn_blocking(move || {
                                        manager.deactivate(Some(activation_id), ExitReleaseMode::Block, "control stream framing failed")
                                    })
                                    .await;
                                    return;
                                }
                            },
                        };
                        let request: Request = match serde_json::from_slice(&line) {
                            Ok(request) => request,
                            Err(_) => {
                                let _ = write_reply(
                                    &mut stream,
                                    &Reply::failure(MeshError::new(ErrorCode::InvalidFrame)),
                                )
                                .await;
                                continue;
                            }
                        };
                        match request {
                            Request::ExitRenew { request } => {
                                let binding = activation_tunnel
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .clone();
                                let Some(binding) = binding else {
                                    let _ = write_reply(
                                        &mut stream,
                                        &Reply::failure(MeshError::with_context(
                                            ErrorCode::NotRunning,
                                            "the tunnel that owns this activation is gone",
                                        )),
                                    )
                                    .await;
                                    continue;
                                };
                                let manager = manager.clone();
                                let renewed = tokio::task::spawn_blocking(move || {
                                    manager.renew(&request, &binding)
                                })
                                .await;
                                match renewed {
                                    Ok(Ok(status)) => {
                                        deadline = expiry_deadline(status.expires_at_ms);
                                        let mut reply = Reply::success();
                                        reply.exit_status = Some(status);
                                        let _ = write_reply(&mut stream, &reply).await;
                                    }
                                    Ok(Err(error)) => {
                                        let _ =
                                            write_reply(&mut stream, &Reply::failure(error)).await;
                                    }
                                    Err(error) => {
                                        let _ = write_reply(
                                            &mut stream,
                                            &Reply::failure(MeshError::with_context(
                                                ErrorCode::TaskJoinFailed,
                                                error.to_string(),
                                            )),
                                        )
                                        .await;
                                    }
                                }
                            }
                            Request::ExitStatus => {
                                let mut reply = Reply::success();
                                reply.exit_status = manager.status();
                                let _ = write_reply(&mut stream, &reply).await;
                            }
                            Request::ExitDeactivate { mode, .. } => {
                                let manager = manager.clone();
                                // A request on an activation connection may
                                // only release the activation this connection
                                // owns, never a replacement.
                                let owned = activation_id;
                                let result = tokio::task::spawn_blocking(move || {
                                    manager.deactivate(
                                        Some(owned),
                                        mode,
                                        "requested by the desktop",
                                    )
                                })
                                .await;
                                let reply = match result {
                                    Ok(Ok(())) => Reply::success(),
                                    Ok(Err(error)) => Reply::failure(error),
                                    Err(error) => Reply::failure(MeshError::with_context(
                                        ErrorCode::TaskJoinFailed,
                                        error.to_string(),
                                    )),
                                };
                                let _ = write_reply(&mut stream, &reply).await;
                                return;
                            }
                            _ => {
                                let _ = write_reply(
                                    &mut stream,
                                    &Reply::failure(MeshError::with_context(
                                        ErrorCode::InvalidFrame,
                                        "only exit_renew, exit_status and exit_deactivate are valid on an activation connection",
                                    )),
                                )
                                .await;
                            }
                        }
                    }
                });
            }
        }
    }
}

/// Run a local emergency stop without accepting a socket connection or
/// depending on the desktop, Controller or Mesh session. This is the recovery
/// path for a machine left blocked by a crashed full tunnel: it reads the
/// persistent journal and restores only the resources MeshVia recorded.
fn emergency_stop_exit() -> ExitCode {
    let mut journal = PathBuf::from("/Library/Application Support/MeshVia/exit-state.json");
    let mut log = PathBuf::from("/var/log/meshvia-exit-events.log");
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--emergency-stop-exit" => {}
            "--exit-journal" => {
                let Some(value) = arguments.next() else {
                    eprintln!("--exit-journal needs a value");
                    return ExitCode::from(2);
                };
                journal = PathBuf::from(value);
            }
            "--exit-log" => {
                let Some(value) = arguments.next() else {
                    eprintln!("--exit-log needs a value");
                    return ExitCode::from(2);
                };
                log = PathBuf::from(value);
            }
            other => {
                eprintln!("unknown argument {other:?}");
                return ExitCode::from(2);
            }
        }
    }
    if unsafe { libc::geteuid() } != 0 {
        eprintln!(
            "meshvia-utun-helper --emergency-stop-exit must run as root; use sudo or the recovery script"
        );
        return ExitCode::FAILURE;
    }
    let system = Arc::new(RealExitSystem::new(journal.clone(), log));
    let manager = ExitManager::new(system, None);
    match manager.emergency_release("local emergency stop") {
        Ok(Some(released)) => {
            println!(
                "{}",
                serde_json::json!({
                    "ok": true,
                    "released": true,
                    "grant_id": released.grant_id,
                    "role": released.role,
                    "full_tunnel": released.full_tunnel,
                    "journal": journal.display().to_string(),
                })
            );
            ExitCode::SUCCESS
        }
        Ok(None) => {
            println!(
                "{}",
                serde_json::json!({
                    "ok": true,
                    "released": false,
                    "reason": "no exit journal",
                    "journal": journal.display().to_string(),
                })
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!(
                "{}",
                serde_json::json!({
                    "ok": false,
                    "released": false,
                    "journal": journal.display().to_string(),
                    "error": error,
                })
            );
            ExitCode::FAILURE
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    // The emergency path is a local, one-shot recovery command. It must not
    // require a socket, desktop app, Controller or Mesh session.
    if std::env::args().any(|argument| argument == "--emergency-stop-exit") {
        return emergency_stop_exit();
    }
    // A read-only artifact probe: no privileged work is performed for version
    // reporting, so this is safe to run before argument validation.
    if std::env::args().any(|argument| argument == "--version" || argument == "-V") {
        let identity = meshvia_types::BuildIdentity::current(env!("CARGO_PKG_VERSION"));
        println!(
            "{}",
            serde_json::to_string_pretty(&identity).unwrap_or(identity.build_id)
        );
        return ExitCode::SUCCESS;
    }
    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            if message == "help" {
                println!("{}", usage());
                return ExitCode::SUCCESS;
            }
            eprintln!("meshvia-utun-helper: {message}\n{}", usage());
            return ExitCode::from(2);
        }
    };
    match run(args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!(
                "meshvia-utun-helper: {}",
                serde_json::to_string(&error).unwrap_or_else(|_| error.to_string())
            );
            ExitCode::FAILURE
        }
    }
}
