//! CLI adapter for the shared P1 session bridge.
//!
//! Flag parsing, the platform development host, status-file output and
//! `--hold`/Ctrl-C are harness concerns. The bridge itself lives in
//! `meshvia-session` and is shared with the desktop runtime.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use meshvia_connect::connection::ConnectionSession;
use meshvia_connect::identity::DeviceId;
use meshvia_platform::{NetworkHost, TunAddress};
use meshvia_session::authorization::AuthorizationMonitor;
use meshvia_session::bridge::{run_bridge, BridgeSettings, BridgeUpdate};
use meshvia_types::{ErrorCode, MeshError, NetworkId};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{print_json, status_path, write_status, Flags};

pub(crate) fn parse_settings(flags: &Flags) -> Result<BridgeSettings, MeshError> {
    let local_raw = flags.required("local-ip")?;
    let peer_raw = flags.required("peer-ip")?;
    let mut local_addresses = Vec::new();
    let mut local_tun_addresses = Vec::new();
    for value in local_raw.split(',') {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let (address, prefix_len) = match value.split_once('/') {
            Some((address, prefix)) => {
                let prefix: u8 = prefix.parse().map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        format!("--local-ip prefix {prefix:?} is not a number"),
                    )
                })?;
                (address, prefix)
            }
            None => (value, if value.contains(':') { 64 } else { 24 }),
        };
        let address: IpAddr = address.parse().map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("--local-ip {value:?} is not an IP address"),
            )
        })?;
        let max = if address.is_ipv4() { 32 } else { 128 };
        if prefix_len == 0 || prefix_len > max {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("--local-ip {value:?} has an invalid prefix /{prefix_len}"),
            ));
        }
        if local_addresses.contains(&address) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("--local-ip {address} is repeated"),
            ));
        }
        local_addresses.push(address);
        local_tun_addresses.push(TunAddress {
            address,
            prefix_len,
        });
    }
    let mut peer_addresses = Vec::new();
    for value in peer_raw.split(',') {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if value.contains('/') {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "--peer-ip is a bare address; prefixes belong to --local-ip",
            ));
        }
        let address: IpAddr = value.parse().map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("--peer-ip {value:?} is not an IP address"),
            )
        })?;
        if peer_addresses.contains(&address) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("--peer-ip {address} is repeated"),
            ));
        }
        peer_addresses.push(address);
    }
    let mtu: usize = flags
        .value("mtu")
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidConfiguration, "--mtu must be a number")
        })?
        .unwrap_or(1280);
    if mtu > meshvia_connect::wire::MAX_IP_PACKET_PAYLOAD {
        return Err(MeshError::with_context(
            ErrorCode::InvalidMtu,
            format!(
                "--mtu cannot exceed {}",
                meshvia_connect::wire::MAX_IP_PACKET_PAYLOAD
            ),
        ));
    }
    let underlay = flags.value("underlay").unwrap_or("native_udp").to_owned();
    if !matches!(underlay.as_str(), "native_udp" | "wss" | "test_tcp_bridge") {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "--underlay must be native_udp, wss or test_tcp_bridge",
        ));
    }
    Ok(BridgeSettings {
        local_addresses,
        local_tun_addresses,
        peer_addresses,
        mtu,
        underlay,
        inbound_filter: None,
        forwarding: meshvia_core::ForwardingScope::default(),
        dynamic_forwarding: None,
    })
}

struct OpenedHost {
    host: Arc<dyn NetworkHost>,
    interface_name: Arc<dyn Fn() -> Option<String> + Send + Sync>,
}

#[cfg(target_os = "macos")]
fn open_host(flags: &Flags) -> Result<OpenedHost, MeshError> {
    let identity = meshvia_macos_utun::invoking_identity()?;
    let state_path = flags
        .state_dir()
        .join(format!("bridge-{}.utun-state.json", flags.profile()));
    let host = Arc::new(meshvia_macos_utun::UtunHost::new(
        meshvia_macos_utun::default_ranges(),
        state_path,
        (identity.uid, identity.gid),
    ));
    let name_host = host.clone();
    Ok(OpenedHost {
        host,
        interface_name: Arc::new(move || name_host.interface_name()),
    })
}

#[cfg(target_os = "linux")]
fn open_host(_flags: &Flags) -> Result<OpenedHost, MeshError> {
    let system = Arc::new(meshvia_linux_tun::LinuxSystemConfig::new(Arc::new(
        meshvia_linux_tun::StdCommandRunner,
    )));
    let host = Arc::new(meshvia_linux_tun::LinuxTunHost::new(
        meshvia_linux_tun::default_ranges(),
        system,
        Arc::new(meshvia_linux_tun::LinuxTunOpener),
    ));
    let name_host = host.clone();
    Ok(OpenedHost {
        host,
        interface_name: Arc::new(move || name_host.interface_name()),
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn open_host(_flags: &Flags) -> Result<OpenedHost, MeshError> {
    Err(MeshError::with_context(
        ErrorCode::PlatformUnsupported,
        "the P1 IP bridge has no TUN host for this platform",
    ))
}

/// Run the shared bridge with CLI output. The caller already has an
/// authorized session; this function owns `--hold`/Ctrl-C and the status file.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run(
    flags: &Flags,
    session: ConnectionSession,
    monitor: AuthorizationMonitor,
    network: NetworkId,
    peer: DeviceId,
    local_device: DeviceId,
    role: &str,
) -> Result<(), MeshError> {
    let settings = parse_settings(flags)?;
    let opened = open_host(flags)?;
    let (updates, mut receiver) = mpsc::unbounded_channel::<BridgeUpdate>();
    let status_flags = flags.clone();
    let writer = tokio::spawn(async move {
        while let Some(update) = receiver.recv().await {
            match update {
                BridgeUpdate::Status(status) => {
                    let mut value = serde_json::to_value(&status).unwrap_or_default();
                    if let Some(object) = value.as_object_mut() {
                        object.insert("backend".to_owned(), "p1-udp".into());
                        object.insert(
                            "status_path".to_owned(),
                            status_path(&status_flags).display().to_string().into(),
                        );
                    }
                    if let Err(error) = write_status(&status_flags, value) {
                        eprintln!("bridge: writing status failed: {error}");
                    }
                }
                BridgeUpdate::Event(event) => print_json(event.to_json()),
            }
        }
    });

    let shutdown = CancellationToken::new();
    let cancel = shutdown.clone();
    let hold = flags
        .value("hold")
        .map(|value| value.parse::<u64>())
        .transpose()
        .map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidConfiguration, "--hold must be seconds")
        })?
        .map(Duration::from_secs);
    let canceller = tokio::spawn(async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                match hold {
                    Some(duration) => tokio::time::sleep(duration).await,
                    None => std::future::pending().await,
                }
            } => {}
        }
        cancel.cancel();
    });

    let result = run_bridge(
        session,
        monitor,
        opened.host,
        opened.interface_name,
        settings,
        network,
        peer,
        local_device,
        role,
        updates,
        shutdown,
    )
    .await;
    canceller.abort();
    let _ = writer.await;
    result
}
