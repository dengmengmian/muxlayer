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
    use muxlayer_native_tun::config::{generate_session_token, NATIVE_TUN_VERSION};
    use muxlayer_native_tun::journal::default_journal_path;
    use muxlayer_native_tun::mac::{
        authorize_peer_identity, client_requirement, confirm_peer_identity, mac_session_manager,
        read_process_identity, verify_peer_signature, verify_running_helper_identity,
        ProcessIdentity, HELPER_INSTALL_PATH,
    };
    use muxlayer_native_tun::protocol::{
        parse_helper_request, read_control_line, read_packet_frame, validate_ip_packet,
        write_control_line, write_packet_frame, HelperReply, HelperRequest, OpenInfo,
    };
    use muxlayer_native_tun::session::{OpenedSession, PacketIo, SessionManager};
    use muxlayer_native_tun::watchdog;
    use tokio::net::UnixStream;
    use tokio_util::sync::CancellationToken;

    const MAX_HELPER_CONNECTIONS: usize = 32;
    const CONTROL_HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

    struct Args {
        socket: PathBuf,
        uid: u32,
        gid: u32,
        journal: PathBuf,
        recover: bool,
        emergency: bool,
        txn_id: Option<String>,
        watchdog: bool,
        interval_secs: u64,
        deadline_epoch: Option<u64>,
    }

    // A transient journal error must be visible without cancelling escalation.
    fn journal_error_status(
        monitor: &muxlayer_native_tun::health::HealthMonitor,
        now_ms: u64,
        detail: String,
    ) -> muxlayer_native_tun::health::WatchdogHealthStatus {
        let mut status = monitor.status(now_ms);
        status.state = "recovery_failed".to_owned();
        status.detail = detail;
        status
    }

    #[test]
    fn transient_lock_probe_failure_cannot_cancel_escalation() {
        use muxlayer_native_tun::health::{HealthMonitor, HealthMonitorAction};
        let mut monitor = HealthMonitor::new(3, 6_000);
        monitor.reset_if_new_txn("txn-lock");
        monitor.note_external_signal(42, "deadline", 1_000);
        let status = journal_error_status(&monitor, 4_000, "journal lock probe failed".to_owned());
        assert_eq!(status.state, "recovery_failed");
        assert!(matches!(
            monitor.poll_active(42, 7_000),
            HealthMonitorAction::EscalateKill { .. }
        ));
    }

    fn usage() -> &'static str {
        "usage: muxlayer-tun-helper --socket PATH --uid UID --gid GID \\\n\
         \x20      [--journal PATH] [--version]\n\
         \x20      muxlayer-tun-helper --emergency-recover\n\
         \x20      muxlayer-tun-helper --recover [--journal PATH] [--txn-id ID]\n\
         \x20      muxlayer-tun-helper --watchdog [--journal PATH] [--interval SECONDS]"
    }

    fn parse_args() -> Result<Args, String> {
        let mut socket = None;
        let mut uid = None;
        let mut gid = None;
        let mut journal = None;
        let emergency = std::env::args().skip(1).eq(["--emergency-recover"]);
        let mut recover = false;
        let mut txn_id = None;
        let mut watchdog_mode = false;
        let mut interval_secs = 5u64;
        let mut deadline_epoch: Option<u64> = None;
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
                "--recover" => recover = true,
                "--emergency-recover" if emergency => recover = true,
                "--txn-id" => {
                    let value = arguments.next().ok_or("--txn-id needs a value")?;
                    muxlayer_native_tun::config::validate_txn_id(&value)
                        .map_err(|error| error.to_string())?;
                    if txn_id.replace(value).is_some() {
                        return Err("--txn-id specified twice".to_owned());
                    }
                }
                "--watchdog" => watchdog_mode = true,
                "--deadline-epoch" => {
                    let value = arguments.next().ok_or("--deadline-epoch needs a value")?;
                    let epoch = value
                        .parse::<u64>()
                        .map_err(|_| "--deadline-epoch must be an epoch second")?;
                    if epoch < 1_700_000_000 {
                        return Err("--deadline-epoch is implausibly small".to_owned());
                    }
                    deadline_epoch = Some(epoch);
                }
                "--interval" => {
                    interval_secs = arguments
                        .next()
                        .ok_or("--interval needs a value")?
                        .parse::<u64>()
                        .map_err(|_| "--interval must be a number")?;
                    if !(1..=300).contains(&interval_secs) {
                        return Err("--interval must be in 1..=300 seconds".to_owned());
                    }
                }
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
        if txn_id.is_some() && (!recover || watchdog_mode) {
            return Err("--txn-id is only valid with --recover".to_owned());
        }
        if recover || watchdog_mode {
            return Ok(Args {
                socket: PathBuf::new(),
                uid: 0,
                gid: 0,
                journal,
                recover,
                emergency,
                txn_id,
                watchdog: watchdog_mode && !recover,
                interval_secs,
                deadline_epoch,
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
        if deadline_epoch.is_some() {
            return Err("--deadline-epoch is only valid with --watchdog".to_owned());
        }
        Ok(Args {
            socket,
            uid,
            gid,
            journal,
            recover: false,
            emergency: false,
            txn_id: None,
            watchdog: false,
            interval_secs,
            deadline_epoch: None,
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

    // The regular helper holds the lock for its whole lifetime. An explicit
    // emergency request may stop only the signed launchd job owning this txn.
    fn signal_installed_owner(
        path: &Path,
        initial: &muxlayer_native_tun::journal::TunJournal,
        signal: i32,
    ) -> Result<(), String> {
        let pid = i32::try_from(initial.owner_pid).map_err(|_| "invalid owner pid")?;
        if pid <= 1 {
            return Err("invalid owner pid".into());
        }
        let identity = read_process_identity(pid)?;
        if identity.uid != 0 {
            return Err("journal owner is not root".into());
        }
        verify_peer_signature(pid, &muxlayer_native_tun::mac::helper_requirement())?;
        let job = std::process::Command::new("/bin/launchctl")
            .args(["print", "system/com.mengmian.agentgate.tun-helper"])
            .env_clear()
            .output()
            .map_err(|error| error.to_string())?;
        let output = String::from_utf8_lossy(&job.stdout);
        if !job.status.success()
            || !output
                .lines()
                .any(|line| line.trim() == format!("pid = {pid}"))
            || !output
                .lines()
                .any(|line| line.trim() == format!("program = {HELPER_INSTALL_PATH}"))
        {
            return Err("journal owner is not the installed helper job".into());
        }
        let Some(current) =
            muxlayer_native_tun::journal::read_journal(path).map_err(|error| error.to_string())?
        else {
            return Ok(());
        };
        if current.txn_id != initial.txn_id
            || current.owner_pid != initial.owner_pid
            || current.owner_started != initial.owner_started
        {
            return Err("transaction changed during emergency recovery".into());
        }
        confirm_peer_identity(&identity, read_process_identity)?;
        watchdog::signal_owner(current.owner_pid, &current.owner_started, signal)
    }

    fn emergency_recover(path: &Path) -> Result<(), String> {
        use std::time::{Duration, Instant};
        let read =
            || muxlayer_native_tun::journal::read_journal(path).map_err(|error| error.to_string());
        let _admission =
            watchdog::acquire_admission_lock(path).map_err(|error| error.to_string())?;
        let Some(initial) = read()? else {
            return Ok(());
        };
        let start = Instant::now();
        let mut requested = false;
        let mut escalated = false;
        loop {
            let Some(current) = read()? else {
                return Ok(());
            };
            if current.txn_id != initial.txn_id {
                return Err("another transaction replaced the requested session".into());
            }
            if let Some(_lock) =
                watchdog::try_acquire_journal_lock(path).map_err(|error| error.to_string())?
            {
                let pid = std::process::id();
                let manager = mac_session_manager(path.to_owned(), pid, process_started(pid));
                let report = manager
                    .cleanup(&initial.txn_id)
                    .map_err(|error| error.to_string())?;
                return if report.clean() && read()?.is_none() {
                    Ok(())
                } else {
                    Err("owned state could not be fully restored; check the journal".into())
                };
            }
            if start.elapsed() >= Duration::from_secs(12) {
                return Err("emergency recovery timed out; check the pending journal".into());
            }
            if !requested {
                signal_installed_owner(path, &initial, libc::SIGTERM)?;
                requested = true;
            } else if !escalated && start.elapsed() >= Duration::from_secs(6) {
                signal_installed_owner(path, &initial, libc::SIGKILL)?;
                escalated = true;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    fn process_started(pid: u32) -> String {
        std::process::Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "lstart="])
            .env_clear()
            .output()
            .ok()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "unknown".to_owned())
    }

    async fn authorize(stream: &UnixStream, uid: u32) -> Result<ProcessIdentity, String> {
        let credential = stream
            .peer_cred()
            .map_err(|error| format!("peer credential lookup failed: {error}"))?;
        let requirement = client_requirement();
        authorize_peer_identity(
            credential.uid(),
            uid,
            credential.pid(),
            &requirement,
            read_process_identity,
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
                        if let Err(error) = write_packet_frame(&mut write_half, &packet).await {
                            eprintln!(
                                "muxlayer-tun-helper: relay write to client failed: {error:?}"
                            );
                            break;
                        }
                        counters_out.record_out(packet.len());
                    }
                    Ok(None) => {
                        eprintln!("muxlayer-tun-helper: utun read reached clean EOF");
                        break;
                    }
                    Err(error) => {
                        eprintln!("muxlayer-tun-helper: utun read failed: {error:?}");
                        break;
                    }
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
                        if let Err(error) = validate_ip_packet(&packet) {
                            eprintln!("muxlayer-tun-helper: invalid client packet: {error:?}");
                            break;
                        }
                        let result = tokio::select! {
                            _ = cancel_in.cancelled() => break,
                            result = writer_task.write_packet(&packet) => result,
                        };
                        if let Err(error) = result {
                            eprintln!("muxlayer-tun-helper: relay write to utun failed: {error:?}");
                            break;
                        }
                        counters_in.record_in(packet.len());
                    }
                    Ok(None) => {
                        eprintln!("muxlayer-tun-helper: client packet stream reached clean EOF");
                        break;
                    }
                    Err(error) => {
                        eprintln!("muxlayer-tun-helper: client packet read failed: {error:?}");
                        break;
                    }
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

    async fn handle_connection(mut stream: UnixStream, manager: Arc<SessionManager>, uid: u32) {
        let peer = match authorize(&stream, uid).await {
            Ok(peer) => peer,
            Err(error) => {
                eprintln!("muxlayer-tun-helper: rejected peer: {error}");
                reject(&mut stream, "control_unauthorized", &error).await;
                return;
            }
        };
        let token = match generate_session_token() {
            Ok(token) => token,
            Err(error) => {
                eprintln!("muxlayer-tun-helper: secure token generation failed: {error}");
                reject(
                    &mut stream,
                    "internal_error",
                    "secure token generation failed",
                )
                .await;
                return;
            }
        };
        let mut status_issued = false;
        let request = loop {
            let line = match tokio::time::timeout(
                CONTROL_HANDSHAKE_TIMEOUT,
                read_control_line(&mut stream),
            )
            .await
            {
                Ok(Ok(Some(line))) => line,
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    reject(&mut stream, "bad_request", &error.to_string()).await;
                    return;
                }
                Err(_) => {
                    reject(
                        &mut stream,
                        "idle_timeout",
                        "helper control handshake timed out",
                    )
                    .await;
                    return;
                }
            };
            let request: HelperRequest = match parse_helper_request(&line) {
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
                    if status_issued {
                        reject(
                            &mut stream,
                            "replay_rejected",
                            "only one status request is allowed per connection",
                        )
                        .await;
                        return;
                    }
                    let status = match manager.status() {
                        Ok(status) => status,
                        Err(error) => {
                            let _ = write_control_line(
                                &mut stream,
                                &HelperReply::from_mesh_error(&error),
                            )
                            .await;
                            return;
                        }
                    };
                    status_issued = true;
                    if write_control_line(
                        &mut stream,
                        &HelperReply::ok_status(status, token.clone()),
                    )
                    .await
                    .is_err()
                    {
                        return;
                    }
                }
                HelperRequest::Open {
                    config,
                    token: supplied,
                } => {
                    if !status_issued {
                        reject(
                            &mut stream,
                            "token_required",
                            "open requires a status-issued connection token",
                        )
                        .await;
                        return;
                    }
                    if supplied != token {
                        reject(
                            &mut stream,
                            "invalid_token",
                            "connection token does not match the issued token",
                        )
                        .await;
                        return;
                    }
                    if let Err(error) = confirm_peer_identity(&peer, read_process_identity) {
                        eprintln!(
                            "muxlayer-tun-helper: peer identity changed before open: {error}"
                        );
                        reject(&mut stream, "control_unauthorized", &error).await;
                        return;
                    }
                    break (config, token);
                }
            }
        };
        let (config, _consumed_token) = request;
        let open_manager = manager.clone();
        let result =
            tokio::task::spawn_blocking(move || open_manager.open_with_recovery_guard(&config))
                .await;
        let opened = match result {
            Ok(Ok(opened)) => opened,
            Ok(Err(error)) => {
                let _ =
                    write_control_line(&mut stream, &HelperReply::from_mesh_error(&error)).await;
                return;
            }
            Err(error) => {
                let _ = write_control_line(
                    &mut stream,
                    &HelperReply::error("internal_error", format!("open task failed: {error}")),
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
        if let Err(error) = verify_running_helper_identity(HELPER_INSTALL_PATH) {
            eprintln!("muxlayer-tun-helper: refusing unsigned/untrusted helper instance: {error}");
            return ExitCode::from(1);
        }
        if args.watchdog {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    eprintln!("muxlayer-tun-helper: watchdog runtime failed: {error}");
                    return ExitCode::from(1);
                }
            };
            return runtime.block_on(async move {
                let mut sigterm =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                        .expect("SIGTERM handler");
                let mut sigint =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
                        .expect("SIGINT handler");
                let path = args.journal.clone();
                let deadline_epoch = args.deadline_epoch;
                let mut health_monitor = muxlayer_native_tun::health::HealthMonitor::new(
                    muxlayer_native_tun::health::DEFAULT_HEALTH_FAILURE_THRESHOLD,
                    muxlayer_native_tun::health::HEALTH_ROLLBACK_ESCALATION_GRACE_MS,
                );
                let health_probe = Arc::new(muxlayer_native_tun::health::SystemHealthProbe::default());
                loop {
                    if let Err(error) = watchdog::write_watchdog_heartbeat(&path, deadline_epoch)
                    {
                        eprintln!("muxlayer-tun-helper: watchdog heartbeat failed: {error}");
                    }
                    let path_for_deadline = path.clone();
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|duration| duration.as_millis() as u64)
                        .unwrap_or(0);
                    let now_secs = now_ms / 1000;
                    let deadline_result = tokio::task::spawn_blocking(move || {
                        watchdog::enforce_deadline(
                            &path_for_deadline,
                            deadline_epoch,
                            &muxlayer_native_tun::mac::MacNativeSystem,
                            now_secs,
                        )
                    })
                    .await;
                    let mut deadline_signaled = false;
                    match deadline_result {
                        Ok(Ok(true)) => deadline_signaled = true,
                        Ok(Ok(false)) => {}
                        Ok(Err(error)) => {
                            eprintln!(
                                "muxlayer-tun-helper: watchdog deadline enforcement refused: {error}"
                            );
                        }
                        Err(error) => {
                            eprintln!("muxlayer-tun-helper: watchdog deadline task failed: {error}");
                        }
                    }
                    let journal = muxlayer_native_tun::journal::read_journal(&path);
                    if let Err(error) = journal {
                        // An unreadable journal is not proof of cleanup. Preserve
                        // any pending escalation in case the next read succeeds.
                        let status = journal_error_status(&health_monitor, now_ms,
                            format!("journal read failed during health check: {error}"));
                        eprintln!("muxlayer-tun-watchdog: {}", status.detail);
                        if let Err(error) = muxlayer_native_tun::health::write_health_status(&path, &status) {
                            eprintln!("muxlayer-tun-watchdog: health state write failed: {error}");
                        }
                    } else if let Ok(Some(journal)) = journal {
                        health_monitor.reset_if_new_txn(&journal.txn_id);
                        let mut lock_error = None;
                        match watchdog::try_acquire_journal_lock(&path) {
                            Ok(Some(lock)) => {
                                // Helper is not holding its lifetime lock: the
                                // existing conditional journal recovery owns
                                // this case. Update health state from its real
                                // result so recovery is verified, not assumed.
                                drop(lock);
                                let path_for_task = path.clone();
                                let outcome = tokio::task::spawn_blocking(move || {
                                    watchdog::run_once(
                                        &path_for_task,
                                        &muxlayer_native_tun::mac::MacNativeSystem,
                                    )
                                })
                                .await;
                                match outcome {
                                    Ok(Ok(watchdog::WatchdogOutcome::Recovered(report))) => {
                                        eprintln!(
                                            "muxlayer-tun-helper: watchdog recovery pass removed={} absent={} conflicts={}",
                                            report.removed.len(),
                                            report.already_absent.len(),
                                            report.conflicts.len()
                                        );
                                        health_monitor.on_recovery_result(
                                            report.clean(),
                                            report.removed.len(),
                                            report.already_absent.len(),
                                            report.conflicts.len(),
                                        );
                                    }
                                    Ok(Ok(watchdog::WatchdogOutcome::NoJournal)) => {
                                        if health_monitor.on_journal_absent() {
                                            eprintln!(
                                                "muxlayer-tun-watchdog: automatic recovery observed journal cleared: {}",
                                                health_monitor.status(now_ms).detail
                                            );
                                        }
                                    }
                                    Ok(Ok(watchdog::WatchdogOutcome::HelperActive)) => {}
                                    Ok(Err(error)) => {
                                        eprintln!(
                                            "muxlayer-tun-helper: watchdog recovery refused: {error}"
                                        );
                                        health_monitor.on_signal_failed(format!("watchdog recovery refused: {error}"));
                                    }
                                    Err(error) => {
                                        eprintln!(
                                            "muxlayer-tun-helper: watchdog task failed: {error}"
                                        );
                                        health_monitor.on_signal_failed(format!("watchdog task failed: {error}"));
                                    }
                                }
                            }
                            Ok(None) => {
                                if deadline_signaled {
                                    health_monitor.note_external_signal(
                                        journal.owner_pid,
                                        "authorization deadline reached during active takeover",
                                        now_ms,
                                    );
                                }
                                let action = health_monitor.poll_probe(
                                    health_probe.clone(), &journal, now_ms,
                                );
                                match action {
                                    muxlayer_native_tun::health::HealthMonitorAction::None => {}
                                    muxlayer_native_tun::health::HealthMonitorAction::SignalGraceful {
                                        owner_pid,
                                        reason,
                                    } => {
                                        match watchdog::signal_owner(
                                            owner_pid,
                                            &journal.owner_started,
                                            libc::SIGTERM,
                                        ) {
                                            Ok(()) => eprintln!(
                                                "muxlayer-tun-watchdog: automatic rollback signalled helper pid {owner_pid}: {reason}"
                                            ),
                                            Err(error) => {
                                                eprintln!(
                                                    "muxlayer-tun-watchdog: automatic rollback refused: {error}"
                                                );
                                                health_monitor.on_signal_failed(error);
                                            }
                                        }
                                    }
                                    muxlayer_native_tun::health::HealthMonitorAction::EscalateKill {
                                        owner_pid,
                                        reason,
                                    } => {
                                        match watchdog::signal_owner(
                                            owner_pid,
                                            &journal.owner_started,
                                            libc::SIGKILL,
                                        ) {
                                            Ok(()) => eprintln!(
                                                "muxlayer-tun-watchdog: hard-kill escalation signalled helper pid {owner_pid}: {reason}"
                                            ),
                                            Err(error) => {
                                                eprintln!(
                                                    "muxlayer-tun-watchdog: hard-kill escalation refused: {error}"
                                                );
                                                health_monitor.on_signal_failed(error);
                                            }
                                        }
                                    }
                                }
                            }
                            Err(error) => {
                                eprintln!(
                                    "muxlayer-tun-watchdog: journal lock probe failed: {error}"
                                );
                                lock_error = Some(format!("journal lock probe failed: {error}"));
                            }
                        }
                        let status = match lock_error {
                            Some(detail) => journal_error_status(&health_monitor, now_ms, detail),
                            None => health_monitor.status(now_ms),
                        };
                        if let Err(error) =
                            muxlayer_native_tun::health::write_health_status(&path, &status)
                        {
                            eprintln!("muxlayer-tun-watchdog: health state write failed: {error}");
                        }
                    } else {
                        if health_monitor.on_journal_absent() {
                            eprintln!(
                                "muxlayer-tun-watchdog: automatic recovery observed journal cleared: {}",
                                health_monitor.status(now_ms).detail
                            );
                        }
                        let status = health_monitor.status(now_ms);
                        match health_monitor.phase() {
                            muxlayer_native_tun::health::MonitorPhase::Recovered
                            | muxlayer_native_tun::health::MonitorPhase::Failed
                            | muxlayer_native_tun::health::MonitorPhase::Conflict => {
                                if let Err(error) =
                                    muxlayer_native_tun::health::write_health_status(&path, &status)
                                {
                                    eprintln!(
                                        "muxlayer-tun-watchdog: health state write failed: {error}"
                                    );
                                }
                            }
                            _ => muxlayer_native_tun::health::clear_health_status(&path),
                        }
                    }
                    tokio::select! {
                        _ = sigterm.recv() => break,
                        _ = sigint.recv() => break,
                        _ = tokio::time::sleep(std::time::Duration::from_secs(args.interval_secs)) => {}
                    }
                }
                ExitCode::SUCCESS
            });
        }
        if args.emergency {
            return match emergency_recover(&args.journal) {
                Ok(()) => {
                    println!("No pending native TUN journal. Connectivity not checked.");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("emergency native recovery failed: {error}");
                    ExitCode::FAILURE
                }
            };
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
            // The shell's inspection predates this exclusive lock. A different
            // session could have replaced the journal in the meantime.
            let manager = mac_session_manager(
                args.journal,
                std::process::id(),
                process_started(std::process::id()),
            );
            let result = match args.txn_id {
                Some(id) => manager.cleanup(&id),
                None => manager.recover_pending(),
            };
            return match result {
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
        // The UnixListener is converted into a Tokio listener inside
        // prepare_socket, which requires an active reactor. Build the runtime
        // first and enter it while preparing the socket; doing this after
        // prepare_socket made the LaunchDaemon panic and crash-loop.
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
        let listener = {
            let _enter = runtime.enter();
            match prepare_socket(&args.socket, args.uid, args.gid) {
                Ok(listener) => listener,
                Err(error) => {
                    eprintln!("muxlayer-tun-helper: {error}");
                    return ExitCode::from(1);
                }
            }
        };
        let socket_for_cleanup = args.socket.clone();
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
            let connections = Arc::new(tokio::sync::Semaphore::new(MAX_HELPER_CONNECTIONS));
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
                                let permit = match connections.clone().try_acquire_owned() {
                                    Ok(permit) => permit,
                                    Err(_) => {
                                        drop(stream);
                                        continue;
                                    }
                                };
                                let manager = manager.clone();
                                let uid = args.uid;
                                tokio::spawn(async move {
                                    handle_connection(stream, manager, uid).await;
                                    drop(permit);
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
