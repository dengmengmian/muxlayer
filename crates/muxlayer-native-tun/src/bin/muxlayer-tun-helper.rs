//! `muxlayer-tun-helper`: minimal-privilege macOS native TUN helper.
//!
//! Runs as root under launchd / SMAppService. It only:
//! - creates a fresh Darwin utun unit (`sc_unit = 0`) via `open_utun`;
//! - configures the dedicated MuxLayer tunnel addresses/MTU;
//! - installs split-default routes and explicit bypass host routes inside a
//!   write-ahead journal, plus a session-scoped temporary DNS resolver;
//! - relays raw IP packets over an authenticated Unix socket to the
//!   unprivileged MuxLayer process, which owns the smoltcp data plane and the
//!   Unified Gateway;
//! - reverts its own routes and closes the utun on client disconnect, signal
//!   or next-start journal recovery.
//!
//! The socket is 0600 and owned by the configured desktop user. Every request
//! must come from that UID and from a process satisfying the configured code
//! signature requirement; root and other UIDs are rejected. The helper never
//! runs shell commands with user input, never accepts arbitrary paths or
//! arbitrary interface addresses, and never touches a route it does not own.

#[cfg(target_os = "macos")]
mod imp {
    use std::fs::File;
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::sync::Arc;

    use meshvia_types::MeshError;
    use muxlayer_native_tun::config::NATIVE_TUN_VERSION;
    use muxlayer_native_tun::journal::default_journal_path;
    use muxlayer_native_tun::mac::{
        mac_session_manager, peer_is_authorized, validate_peer_requirement, verify_peer_signature,
    };
    use muxlayer_native_tun::protocol::{
        read_control_line, read_packet_frame, validate_ip_packet, write_control_line,
        write_packet_frame, HelperReply, HelperRequest, OpenInfo,
    };
    use muxlayer_native_tun::session::{OpenedSession, PacketIo, SessionManager};
    use tokio::net::UnixStream;
    use tokio_util::sync::CancellationToken;

    struct Args {
        socket: PathBuf,
        uid: u32,
        gid: u32,
        journal: PathBuf,
        requirement: String,
        recover: bool,
    }

    fn usage() -> &'static str {
        "usage: muxlayer-tun-helper --socket PATH --uid UID --gid GID \\\n\
         \x20      --client-requirement 'identifier \"com.mengmian.agentgate\" and ...' \\\n\
         \x20      [--journal PATH] [--version]\n\
         \x20      muxlayer-tun-helper --recover [--journal PATH]"
    }

    fn parse_args() -> Result<Args, String> {
        let mut socket = None;
        let mut uid = None;
        let mut gid = None;
        let mut journal = None;
        let mut requirement = None;
        let mut recover = false;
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
                            .parse::<u32>()
                            .map_err(|_| "--uid must be a number")?,
                    )
                }
                "--gid" => {
                    gid = Some(
                        arguments
                            .next()
                            .ok_or("--gid needs a value")?
                            .parse::<u32>()
                            .map_err(|_| "--gid must be a number")?,
                    )
                }
                "--journal" => {
                    journal = Some(PathBuf::from(
                        arguments.next().ok_or("--journal needs a value")?,
                    ))
                }
                "--client-requirement" => {
                    requirement = Some(
                        arguments
                            .next()
                            .ok_or("--client-requirement needs a value")?,
                    )
                }
                "--recover" => recover = true,
                "--version" => {
                    println!("muxlayer-tun-helper {NATIVE_TUN_VERSION}");
                    std::process::exit(0);
                }
                "--help" | "-h" => return Err("help".to_owned()),
                other => return Err(format!("unknown argument {other:?}")),
            }
        }
        let journal = journal.unwrap_or_else(default_journal_path);
        if !journal.is_absolute() {
            return Err("--journal must be an absolute path".to_owned());
        }
        if recover {
            return Ok(Args {
                socket: PathBuf::new(),
                uid: 0,
                gid: 0,
                journal,
                requirement: String::new(),
                recover: true,
            });
        }
        let uid = uid.ok_or("--uid is required")?;
        if uid == 0 {
            return Err("refusing to serve the root user; pass the desktop user's uid".to_owned());
        }
        let gid = gid.ok_or("--gid is required")?;
        let socket = socket.ok_or("--socket is required")?;
        if !socket.is_absolute() {
            return Err("--socket must be an absolute path".to_owned());
        }
        let requirement = requirement.ok_or(
            "--client-requirement is required; the helper must not run without a code-signature boundary",
        )?;
        validate_peer_requirement(&requirement)?;
        Ok(Args {
            socket,
            uid,
            gid,
            journal,
            requirement,
            recover: false,
        })
    }

    fn prepare_socket(
        socket: &Path,
        uid: u32,
        gid: u32,
    ) -> Result<tokio::net::UnixListener, MeshError> {
        if let Some(parent) = socket.parent() {
            if !parent.exists() {
                std::fs::create_dir_all(parent).map_err(|error| {
                    MeshError::with_context(
                        meshvia_types::ErrorCode::ControlUnauthorized,
                        format!("creating {} failed: {error}", parent.display()),
                    )
                })?;
            }
            if std::fs::symlink_metadata(parent)
                .map(|metadata| metadata.file_type().is_symlink())
                .unwrap_or(false)
            {
                return Err(control_error(format!(
                    "{} is a symlink; refusing to use it",
                    parent.display()
                )));
            }
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755)).map_err(
                |error| control_error(format!("chmod {} failed: {error}", parent.display())),
            )?;
        }
        if socket.exists() {
            match std::os::unix::net::UnixStream::connect(socket) {
                Ok(_) => {
                    return Err(control_error(format!(
                        "another helper is listening at {}",
                        socket.display()
                    )))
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
                    return Err(control_error(format!(
                        "cannot prove {} is stale: {error}",
                        socket.display()
                    )))
                }
            }
        }
        let listener = std::os::unix::net::UnixListener::bind(socket).map_err(|error| {
            control_error(format!("binding {} failed: {error}", socket.display()))
        })?;
        std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600)).map_err(
            |error| control_error(format!("chmod {} failed: {error}", socket.display())),
        )?;
        chown(socket, uid, gid)?;
        listener
            .set_nonblocking(true)
            .map_err(|error| control_error(format!("nonblocking socket failed: {error}")))?;
        tokio::net::UnixListener::from_std(listener)
            .map_err(|error| control_error(format!("registering listener failed: {error}")))
    }

    fn control_error(message: impl Into<String>) -> MeshError {
        MeshError::with_context(
            meshvia_types::ErrorCode::ControlUnauthorized,
            message.into(),
        )
    }

    fn chown(path: &Path, uid: u32, gid: u32) -> Result<(), MeshError> {
        use std::os::unix::ffi::OsStrExt;
        let mut bytes = path.as_os_str().as_bytes().to_vec();
        bytes.push(0);
        let result = unsafe { libc::chown(bytes.as_ptr() as *const libc::c_char, uid, gid) };
        if result != 0 {
            return Err(control_error(format!(
                "chown {} failed: {}",
                path.display(),
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }

    fn acquire_lock(journal: &Path) -> Result<File, MeshError> {
        if let Some(parent) = journal.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                control_error(format!("creating {} failed: {error}", parent.display()))
            })?;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
        let lock_path = journal.with_extension("lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|error| {
                control_error(format!("opening {} failed: {error}", lock_path.display()))
            })?;
        let _ = std::fs::set_permissions(&lock_path, std::fs::Permissions::from_mode(0o600));
        let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if result != 0 {
            return Err(MeshError::with_context(
                meshvia_types::ErrorCode::AlreadyRunning,
                "another muxlayer-tun-helper owns the journal lock",
            ));
        }
        Ok(file)
    }

    fn process_started(pid: u32) -> String {
        std::process::Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "lstart="])
            .output()
            .ok()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "unknown".to_owned())
    }

    async fn authorize(stream: &UnixStream, uid: u32, requirement: &str) -> Result<(), String> {
        let credential = stream
            .peer_cred()
            .map_err(|error| format!("peer credential lookup failed: {error}"))?;
        peer_is_authorized(
            credential.uid(),
            uid,
            credential.pid(),
            requirement,
            verify_peer_signature,
        )
    }

    async fn reject(stream: &mut UnixStream, code: &str, message: &str) {
        let _ = write_control_line(stream, &HelperReply::error(code, message)).await;
    }

    async fn relay(
        stream: UnixStream,
        opened: OpenedSession,
        manager: Arc<SessionManager>,
        txn_id: String,
    ) {
        let (mut read_half, mut write_half) = stream.into_split();
        let OpenedSession {
            reader,
            writer,
            counters,
            info: _,
        } = opened;
        let cancel = CancellationToken::new();
        let mut reader_task = reader.clone();
        let mut writer_task = writer.clone();
        let cancel_out = cancel.clone();
        let counters_out = counters.clone();
        let out_handle = tokio::spawn(async move {
            loop {
                let packet = tokio::select! {
                    _ = cancel_out.cancelled() => break,
                    result = reader_task.read_packet() => result,
                };
                match packet {
                    Ok(Some(packet)) => {
                        if write_packet_frame(&mut write_half, &packet).await.is_err() {
                            break;
                        }
                        counters_out.record_out(packet.len());
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            cancel_out.cancel();
            let _ = tokio::io::AsyncWriteExt::shutdown(&mut write_half).await;
        });
        let cancel_in = cancel.clone();
        let counters_in = counters.clone();
        let in_handle = tokio::spawn(async move {
            loop {
                let packet = tokio::select! {
                    _ = cancel_in.cancelled() => break,
                    result = read_packet_frame(&mut read_half) => result,
                };
                match packet {
                    Ok(Some(packet)) => {
                        if validate_ip_packet(&packet).is_err() {
                            break;
                        }
                        let result = tokio::select! {
                            _ = cancel_in.cancelled() => break,
                            result = writer_task.write_packet(&packet) => result,
                        };
                        if result.is_err() {
                            break;
                        }
                        counters_in.record_in(packet.len());
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            cancel_in.cancel();
        });
        let _ = tokio::join!(out_handle, in_handle);
        // Release the relay clones, then restore routes/DNS and close the utun
        // under the manager's single-session state.
        drop(reader);
        drop(writer);
        let result = tokio::task::spawn_blocking(move || manager.cleanup(&txn_id)).await;
        match result {
            Ok(Ok(report)) => {
                if !report.clean() {
                    eprintln!(
                        "muxlayer-tun-helper: cleanup conflicts: {}",
                        report.conflicts.join("; ")
                    );
                }
            }
            Ok(Err(error)) => eprintln!("muxlayer-tun-helper: cleanup failed: {error}"),
            Err(error) => eprintln!("muxlayer-tun-helper: cleanup task failed: {error}"),
        }
    }

    async fn handle_connection(
        mut stream: UnixStream,
        manager: Arc<SessionManager>,
        uid: u32,
        requirement: Arc<String>,
    ) {
        if let Err(error) = authorize(&stream, uid, &requirement).await {
            eprintln!("muxlayer-tun-helper: rejected peer: {error}");
            reject(&mut stream, "control_unauthorized", &error).await;
            return;
        }
        let line = match read_control_line(&mut stream).await {
            Ok(Some(line)) => line,
            Ok(None) => return,
            Err(error) => {
                reject(&mut stream, "bad_request", &error.to_string()).await;
                return;
            }
        };
        let request: HelperRequest = match serde_json::from_slice(&line) {
            Ok(request) => request,
            Err(error) => {
                reject(
                    &mut stream,
                    "bad_request",
                    &format!("invalid request: {error}"),
                )
                .await;
                return;
            }
        };
        match request {
            HelperRequest::Status => {
                let status = manager.status();
                let _ = write_control_line(&mut stream, &HelperReply::ok_status(status)).await;
            }
            HelperRequest::Open { config } => {
                let open_manager = manager.clone();
                let result = tokio::task::spawn_blocking(move || open_manager.open(&config)).await;
                let opened = match result {
                    Ok(Ok(opened)) => opened,
                    Ok(Err(error)) => {
                        let _ =
                            write_control_line(&mut stream, &HelperReply::from_mesh_error(&error))
                                .await;
                        return;
                    }
                    Err(error) => {
                        let _ = write_control_line(
                            &mut stream,
                            &HelperReply::error(
                                "internal_error",
                                format!("open task failed: {error}"),
                            ),
                        )
                        .await;
                        return;
                    }
                };
                let info: OpenInfo = opened.info.clone();
                if let Err(error) =
                    write_control_line(&mut stream, &HelperReply::ok_session(info.clone())).await
                {
                    eprintln!("muxlayer-tun-helper: failed to reply to open: {error}");
                    let manager = manager.clone();
                    let txn_id = info.txn_id.clone();
                    let _ = tokio::task::spawn_blocking(move || manager.cleanup(&txn_id)).await;
                    return;
                }
                relay(stream, opened, manager, info.txn_id).await;
            }
        }
    }

    pub fn main() -> ExitCode {
        let _ = std::io::stderr().write_all(b"");
        let args = match parse_args() {
            Ok(args) => args,
            Err(error) => {
                eprintln!("muxlayer-tun-helper: {error}");
                if error != "help" {
                    eprintln!("{}", usage());
                }
                return ExitCode::from(2);
            }
        };
        if unsafe { libc::geteuid() } != 0 {
            eprintln!("muxlayer-tun-helper: must run as root");
            return ExitCode::from(2);
        }
        if args.recover {
            let _lock = match acquire_lock(&args.journal) {
                Ok(lock) => lock,
                Err(error) => {
                    eprintln!(
                        "muxlayer-tun-helper: another helper may still own the active session; stop it and retry: {error}"
                    );
                    return ExitCode::from(1);
                }
            };
            let system = muxlayer_native_tun::mac::MacNativeSystem;
            return match muxlayer_native_tun::journal::recover_journal(&args.journal, &system) {
                Ok(report) => {
                    println!(
                        "recover: clean={} removed={} absent={} conflicts={}",
                        report.clean(),
                        report.removed.len(),
                        report.already_absent.len(),
                        report.conflicts.len()
                    );
                    for conflict in &report.conflicts {
                        eprintln!("conflict: {conflict}");
                    }
                    if report.clean() {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(error) => {
                    eprintln!("recover failed: {error}");
                    ExitCode::from(1)
                }
            };
        }
        let _lock = match acquire_lock(&args.journal) {
            Ok(lock) => lock,
            Err(error) => {
                eprintln!("muxlayer-tun-helper: {error}");
                return ExitCode::from(1);
            }
        };
        let listener = match prepare_socket(&args.socket, args.uid, args.gid) {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("muxlayer-tun-helper: {error}");
                return ExitCode::from(1);
            }
        };
        let socket_for_cleanup = args.socket.clone();
        let runtime = match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("muxlayer-tun-helper: runtime failed: {error}");
                return ExitCode::from(1);
            }
        };
        runtime.block_on(async move {
            let pid = std::process::id();
            let manager = Arc::new(mac_session_manager(
                args.journal.clone(),
                pid,
                process_started(pid),
            ));
            match tokio::task::spawn_blocking({
                let manager = manager.clone();
                move || manager.recover_pending()
            })
            .await
            {
                Ok(Ok(report)) => {
                    if !report.clean() {
                        eprintln!(
                            "muxlayer-tun-helper: startup recovery conflicts: {}",
                            report.conflicts.join("; ")
                        );
                    }
                }
                Ok(Err(error)) => {
                    eprintln!("muxlayer-tun-helper: startup recovery failed: {error}")
                }
                Err(error) => {
                    eprintln!("muxlayer-tun-helper: startup recovery task failed: {error}")
                }
            }
            eprintln!(
                "muxlayer-tun-helper: socket={} uid={} pid={} version={NATIVE_TUN_VERSION}",
                args.socket.display(),
                args.uid,
                pid
            );
            let requirement = Arc::new(args.requirement);
            let mut sigterm =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("SIGTERM handler");
            let mut sigint =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                    .expect("SIGINT handler");
            loop {
                tokio::select! {
                    _ = sigterm.recv() => {
                        eprintln!("muxlayer-tun-helper: SIGTERM, restoring owned network state");
                        let manager = manager.clone();
                        let _ = tokio::task::spawn_blocking(move || manager.cleanup_any()).await;
                        break;
                    }
                    _ = sigint.recv() => {
                        eprintln!("muxlayer-tun-helper: SIGINT, restoring owned network state");
                        let manager = manager.clone();
                        let _ = tokio::task::spawn_blocking(move || manager.cleanup_any()).await;
                        break;
                    }
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _)) => {
                                let manager = manager.clone();
                                let requirement = requirement.clone();
                                let uid = args.uid;
                                tokio::spawn(async move {
                                    handle_connection(stream, manager, uid, requirement).await;
                                });
                            }
                            Err(error) => {
                                eprintln!("muxlayer-tun-helper: accept failed: {error}");
                                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            }
                        }
                    }
                }
            }
        });
        let _ = std::fs::remove_file(&socket_for_cleanup);
        ExitCode::SUCCESS
    }
}

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    imp::main()
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("muxlayer-tun-helper: native utun is only available on macOS");
    std::process::ExitCode::from(2)
}
