//! Authorized session supervisor.
//!
//! One active bridge at a time (two-Mac scope). The supervisor owns retry and
//! reconnection; the bridge itself owns packet policy, keepalives and the
//! authorization monitor. Every state shown to the UI comes from a typed
//! update, never from parsed log text.

use meshvia_connect::connection::{
    bind_udp_on, establish, ConnectionConfig, ConnectionSession, Role,
};
use meshvia_connect::control::{
    ControllerCandidatePublisher, ControllerClient, ControllerPeerCandidateSource,
    ControllerRelayTicketSource, PendingOffer,
};
use meshvia_connect::identity::{DeviceId, DeviceIdentity};
use meshvia_connect::relay_ticket::RelayTicketStatus;
use meshvia_connect::wire::now_ms;
use meshvia_platform::TunAddress;
use meshvia_session::authorization::{AuthorizationMonitor, AuthorizationStatus};
use meshvia_session::bridge::{
    filter_underlay_candidates, run_bridge, BridgeEvent, BridgeSettings, BridgeUpdate,
};
use meshvia_types::{ErrorCode, MeshError, NetworkId};
use serde::Serialize;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::access::AccessPolicy;
use crate::overlay::{assign_overlay, OverlayAddress};
use crate::tun_broker::{HelperClient, HelperHost};

pub(crate) const MTU: usize = 1280;
const RETRY_MIN: Duration = Duration::from_secs(2);
const RETRY_MAX: Duration = Duration::from_secs(30);
const MONITOR_INTERVAL: Duration = Duration::from_secs(5);
/// Controller offer-status polling interval. One second keeps acceptance
/// latency low while staying well below the controller's per-device limit.
const OFFER_STATUS_POLL: Duration = Duration::from_secs(1);
/// An initiator must keep polling a signed offer until the controller would no
/// longer accept it. The responder may be in a replacement cooldown plus a
/// handshake; abandoning the offer after 12 s made every late acceptance a
/// stale-session handshake timeout (observed 2026-12-03).
const OFFER_WAIT_MIN: Duration = Duration::from_secs(12);
const OFFER_WAIT_MAX: Duration = Duration::from_secs(35);

/// How long to wait for this offer's acceptance, bounded by its signed expiry.
fn offer_wait_duration(expires_at_ms: u64, now_ms: u64) -> Duration {
    Duration::from_millis(expires_at_ms.saturating_sub(now_ms))
        .clamp(OFFER_WAIT_MIN, OFFER_WAIT_MAX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Idle,
    Connecting,
    Connected,
    Reconnecting,
    Degraded,
    Failed,
    Disconnecting,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionView {
    pub state: SessionState,
    /// True while the user (or auto-connect) wants this session; reconnecting
    /// keeps it true until the user disconnects.
    pub desired: bool,
    pub network: Option<NetworkId>,
    pub peer: Option<DeviceId>,
    pub peer_name: Option<String>,
    pub role: Option<String>,
    /// Noise session identifier of the bridge that currently owns this view.
    /// A replacement must be visible as a new id, and a stale clear must not
    /// leave a live bridge without its peer identity.
    pub session_id: Option<String>,
    pub health: Option<String>,
    pub path: Option<String>,
    pub underlay: Option<String>,
    pub endpoint: Option<String>,
    pub rtt_ms: Option<u64>,
    pub local_ipv4: Option<String>,
    pub local_ipv6: Option<String>,
    pub peer_ipv4: Option<String>,
    pub peer_ipv6: Option<String>,
    pub tun: Option<String>,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    /// Inbound packets dropped by the Remote service filter.
    pub inbound_blocked: u64,
    pub epoch: u32,
    pub generation: u64,
    /// Rekey and keepalive counters are part of the truthful session view:
    /// the previous UI only exposed `epoch`, so a stalled rekey looked like a
    /// healthy session until the bridge finally failed.
    pub rekeys_completed: u64,
    pub rekey_failures: u64,
    pub keepalive_timeouts: u64,
    pub last_rekey_error: Option<MeshError>,
    pub last_rekey_duration_ms: u64,
    pub last_rekey_completed_at_ms: u64,
    /// Path-manager facts. These come from the data plane, never from a
    /// configuration default, so the UI can distinguish direct from relayed.
    pub path_generation: u64,
    pub path_switches: u64,
    pub direct_probes: u64,
    pub direct_probe_sent: u64,
    pub direct_probe_acked: u64,
    pub direct_probe_unanswered: u64,
    pub direct_probe_send_failures: u64,
    pub direct_probe_rejected_acks: u64,
    pub last_direct_probe_targets: u64,
    pub last_direct_probe_at_ms: u64,
    pub direct_probe_ack_endpoint: Option<String>,
    pub direct_candidates: Vec<String>,
    pub path_checks_received: u64,
    pub path_checks_acked: u64,
    pub path_checks_rejected: u64,
    pub peer_reflexive_learned: u64,
    pub send_failures: u64,
    /// Data-plane counters. `packets_in`/`packets_out` are the runtime's
    /// TUN-side counters, `bridge_*` are the session-side counters, and
    /// `decrypt_failures`/`invalid_frames` cover the authenticated receive
    /// boundary. Together they place a lost test packet on one specific
    /// layer instead of inferring it from a Ping result.
    pub decrypt_failures: u64,
    /// Datagrams rejected by the bounded Noise replay window. They are not
    /// authentication failures and must not trigger recovery.
    pub replay_rejections: u64,
    /// Nonce values skipped by authenticated datagrams on the current key.
    pub nonce_gap_packets: u64,
    pub invalid_frames: u64,
    pub last_epoch_rejections: u64,
    pub keepalives_sent: u64,
    pub packet_sequence: u32,
    pub bridge_tx_packets: u64,
    pub bridge_tx_bytes: u64,
    pub bridge_rx_packets: u64,
    pub bridge_rx_bytes: u64,
    pub packets_in: u64,
    pub packets_out: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub packet_drops: u64,
    pub outbound_backpressure: u64,
    pub last_path_switch_reason: Option<meshvia_connect::connection::PathSwitchReason>,
    pub relay_ticket: Option<RelayTicketStatus>,
    pub authorization: Option<AuthorizationStatus>,
    pub last_error: Option<MeshError>,
    pub updated_at_ms: u64,
}

impl Default for SessionView {
    fn default() -> Self {
        Self {
            state: SessionState::Idle,
            desired: false,
            network: None,
            peer: None,
            peer_name: None,
            role: None,
            session_id: None,
            health: None,
            path: None,
            underlay: None,
            endpoint: None,
            rtt_ms: None,
            local_ipv4: None,
            local_ipv6: None,
            peer_ipv4: None,
            peer_ipv6: None,
            tun: None,
            tx_bytes: 0,
            rx_bytes: 0,
            inbound_blocked: 0,
            epoch: 0,
            generation: 0,
            rekeys_completed: 0,
            rekey_failures: 0,
            keepalive_timeouts: 0,
            last_rekey_error: None,
            last_rekey_duration_ms: 0,
            last_rekey_completed_at_ms: 0,
            path_generation: 0,
            path_switches: 0,
            direct_probes: 0,
            direct_probe_sent: 0,
            direct_probe_acked: 0,
            direct_probe_unanswered: 0,
            direct_probe_send_failures: 0,
            direct_probe_rejected_acks: 0,
            last_direct_probe_targets: 0,
            last_direct_probe_at_ms: 0,
            direct_probe_ack_endpoint: None,
            direct_candidates: Vec::new(),
            path_checks_received: 0,
            path_checks_acked: 0,
            path_checks_rejected: 0,
            peer_reflexive_learned: 0,
            send_failures: 0,
            decrypt_failures: 0,
            replay_rejections: 0,
            nonce_gap_packets: 0,
            invalid_frames: 0,
            last_epoch_rejections: 0,
            keepalives_sent: 0,
            packet_sequence: 0,
            bridge_tx_packets: 0,
            bridge_tx_bytes: 0,
            bridge_rx_packets: 0,
            bridge_rx_bytes: 0,
            packets_in: 0,
            packets_out: 0,
            bytes_in: 0,
            bytes_out: 0,
            packet_drops: 0,
            outbound_backpressure: 0,
            last_path_switch_reason: None,
            relay_ticket: None,
            authorization: None,
            last_error: None,
            updated_at_ms: 0,
        }
    }
}

#[derive(Clone)]
pub struct SharedStatus {
    inner: Arc<Mutex<SessionView>>,
}

impl Default for SharedStatus {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedStatus {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SessionView::default())),
        }
    }

    pub fn get(&self) -> SessionView {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn update(&self, update: impl FnOnce(&mut SessionView)) {
        let mut view = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        update(&mut view);
        view.updated_at_ms = now_ms();
    }

    pub fn begin_attempt(
        &self,
        network: NetworkId,
        peer: DeviceId,
        peer_name: &str,
        role: &str,
        retrying: bool,
    ) {
        self.update(|view| {
            view.state = if retrying {
                SessionState::Reconnecting
            } else {
                SessionState::Connecting
            };
            view.desired = true;
            view.network = Some(network);
            view.peer = Some(peer);
            view.peer_name = Some(peer_name.to_owned());
            view.role = Some(role.to_owned());
            view.last_error = None;
            // Per-attempt fields never survive a failed attempt. Leaving the
            // previous TUN name and byte counters visible while reconnecting
            // made the UI claim an interface and traffic that no longer exist.
            view.health = None;
            view.path = None;
            view.underlay = None;
            view.endpoint = None;
            view.rtt_ms = None;
            view.local_ipv4 = None;
            view.local_ipv6 = None;
            view.peer_ipv4 = None;
            view.peer_ipv6 = None;
            view.tun = None;
            view.tx_bytes = 0;
            view.rx_bytes = 0;
            view.inbound_blocked = 0;
            view.epoch = 0;
            view.rekeys_completed = 0;
            view.rekey_failures = 0;
            view.keepalive_timeouts = 0;
            view.last_rekey_error = None;
            view.last_rekey_duration_ms = 0;
            view.last_rekey_completed_at_ms = 0;
            view.path_generation = 0;
            view.path_switches = 0;
            view.direct_probes = 0;
            view.send_failures = 0;
            view.decrypt_failures = 0;
            view.replay_rejections = 0;
            view.nonce_gap_packets = 0;
            view.invalid_frames = 0;
            view.last_epoch_rejections = 0;
            view.keepalives_sent = 0;
            view.packet_sequence = 0;
            view.bridge_tx_packets = 0;
            view.bridge_tx_bytes = 0;
            view.bridge_rx_packets = 0;
            view.bridge_rx_bytes = 0;
            view.packets_in = 0;
            view.packets_out = 0;
            view.bytes_in = 0;
            view.bytes_out = 0;
            view.packet_drops = 0;
            view.outbound_backpressure = 0;
            view.last_path_switch_reason = None;
            view.relay_ticket = None;
            view.authorization = None;
        });
    }

    pub fn clear_after_disconnect(&self) {
        self.update(|view| {
            view.state = SessionState::Idle;
            view.desired = false;
            view.health = None;
            view.path = None;
            view.underlay = None;
            view.endpoint = None;
            view.rtt_ms = None;
            view.tx_bytes = 0;
            view.rx_bytes = 0;
            view.inbound_blocked = 0;
            view.tun = None;
            view.epoch = 0;
            view.rekeys_completed = 0;
            view.rekey_failures = 0;
            view.keepalive_timeouts = 0;
            view.last_rekey_error = None;
            view.last_rekey_duration_ms = 0;
            view.last_rekey_completed_at_ms = 0;
            view.path_generation = 0;
            view.path_switches = 0;
            view.direct_probes = 0;
            view.send_failures = 0;
            view.decrypt_failures = 0;
            view.replay_rejections = 0;
            view.nonce_gap_packets = 0;
            view.invalid_frames = 0;
            view.last_epoch_rejections = 0;
            view.keepalives_sent = 0;
            view.packet_sequence = 0;
            view.bridge_tx_packets = 0;
            view.bridge_tx_bytes = 0;
            view.bridge_rx_packets = 0;
            view.bridge_rx_bytes = 0;
            view.packets_in = 0;
            view.packets_out = 0;
            view.bytes_in = 0;
            view.bytes_out = 0;
            view.packet_drops = 0;
            view.outbound_backpressure = 0;
            view.last_path_switch_reason = None;
            view.relay_ticket = None;
            view.authorization = None;
            view.local_ipv4 = None;
            view.local_ipv6 = None;
            view.peer_ipv4 = None;
            view.peer_ipv6 = None;
            view.network = None;
            view.peer = None;
            view.peer_name = None;
            view.role = None;
            view.session_id = None;
        });
    }
}

#[derive(Clone)]
pub struct SessionContext {
    pub identity: Arc<DeviceIdentity>,
    pub client: Arc<ControllerClient>,
    pub helper: HelperClient,
    /// Local trust and inbound Remote policy. The responder checks it before
    /// accepting an offer; the bridge enforces it for every inbound packet.
    pub access: Arc<AccessPolicy>,
    pub stun_enabled: bool,
    pub stun_server: Option<SocketAddr>,
    /// Physical interface selected for the underlay socket. `None` keeps the
    /// system route. The socket is bound before this context reaches a session.
    pub underlay_interface: Option<String>,
    pub relay_wss_ca: Option<PathBuf>,
    pub endpoint_resolver: Arc<meshvia_connect::endpoint_resolver::EndpointResolver>,
    pub status: SharedStatus,
    /// Content-free session timeline; establishment and replacement stages are
    /// recorded here so a slow recovery can be attributed to one stage.
    pub diag: Arc<crate::service::SessionDiag>,
    /// Serializes offer→handshake negotiation across the retry supervisor, the
    /// inbound accept path and the replacement candidates. Two concurrent
    /// offers from one device used to leave a stale offer that the responder
    /// then treated as a replacement trigger for an already healthy session.
    pub negotiation: Arc<tokio::sync::Mutex<()>>,
    /// Desktop Exit forwarding scope shared with the live bridge. Updating it
    /// does not restart the session.
    pub exit_forwarding: Arc<std::sync::RwLock<meshvia_core::ForwardingScope>>,
}

pub(crate) fn terminal_error(error: &MeshError) -> bool {
    matches!(
        error.code,
        ErrorCode::DeviceRevoked
            | ErrorCode::NetworkUnauthorized
            | ErrorCode::UntrustedDevice
            | ErrorCode::InvalidConfiguration
            | ErrorCode::InvalidSignature
            | ErrorCode::PermissionDenied
            | ErrorCode::PlatformUnsupported
            | ErrorCode::SystemDnsUnsupported
            | ErrorCode::NativeHostUnavailable
            | ErrorCode::TunOpenFailed
            | ErrorCode::ControlUnauthorized
    )
}

async fn refresh_members(
    client: &ControllerClient,
    network: NetworkId,
) -> Result<meshvia_connect::control::MembersResponse, MeshError> {
    for attempt in 0..3 {
        match client.members(network).await {
            Ok(members) => return Ok(members),
            Err(error) if attempt < 2 && error.code == ErrorCode::ControllerUnavailable => {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(error) => return Err(error),
        }
    }
    Err(MeshError::new(ErrorCode::ControllerUnavailable))
}

pub(crate) struct AttemptContext {
    network: NetworkId,
    local: DeviceRecordLite,
    peer: DeviceRecordLite,
    overlay_local: OverlayAddress,
    overlay_peer: OverlayAddress,
}

struct DeviceRecordLite {
    device_id: DeviceId,
    record: meshvia_connect::identity::DeviceRecord,
    name: String,
}

async fn resolve_directory(
    ctx: &SessionContext,
    network: NetworkId,
    peer: DeviceId,
) -> Result<AttemptContext, MeshError> {
    let members = refresh_members(&ctx.client, network).await?;
    let local_id = ctx.identity.device_id();
    if !members
        .members
        .iter()
        .any(|member| member.device.device_id == local_id)
    {
        return Err(MeshError::with_context(
            ErrorCode::NetworkUnauthorized,
            "this device is not an active member of the network",
        ));
    }
    let local_record = members
        .members
        .iter()
        .find(|member| member.device.device_id == local_id)
        .ok_or_else(|| MeshError::new(ErrorCode::NetworkUnauthorized))?
        .device
        .clone();
    let peer_member = members
        .members
        .iter()
        .find(|member| member.device.device_id == peer)
        .ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::UntrustedDevice,
                "the selected device is not an active member of this network",
            )
        })?;
    peer_member.device.verify()?;
    let overlay = assign_overlay(&members.members)?;
    let overlay_local = *overlay
        .get(&local_id)
        .ok_or_else(|| MeshError::new(ErrorCode::InternalError))?;
    let overlay_peer = *overlay
        .get(&peer)
        .ok_or_else(|| MeshError::new(ErrorCode::InternalError))?;
    Ok(AttemptContext {
        network,
        local: DeviceRecordLite {
            device_id: local_id,
            record: local_record,
            name: "local".to_owned(),
        },
        peer: DeviceRecordLite {
            device_id: peer,
            record: peer_member.device.clone(),
            name: peer_member.device.display_name.clone(),
        },
        overlay_local,
        overlay_peer,
    })
}

fn bridge_settings(ctx: &SessionContext, directory: &AttemptContext) -> BridgeSettings {
    BridgeSettings {
        local_addresses: vec![
            std::net::IpAddr::V4(directory.overlay_local.ipv4),
            std::net::IpAddr::V6(directory.overlay_local.ipv6),
        ],
        local_tun_addresses: vec![
            TunAddress {
                address: std::net::IpAddr::V4(directory.overlay_local.ipv4),
                prefix_len: 24,
            },
            TunAddress {
                address: std::net::IpAddr::V6(directory.overlay_local.ipv6),
                prefix_len: 64,
            },
        ],
        peer_addresses: vec![
            std::net::IpAddr::V4(directory.overlay_peer.ipv4),
            std::net::IpAddr::V6(directory.overlay_peer.ipv6),
        ],
        mtu: MTU,
        underlay: "native_udp".to_owned(),
        inbound_filter: Some(ctx.access.peer_filter_with_addresses(
            directory.network,
            directory.peer.device_id,
            vec![
                std::net::IpAddr::V4(directory.overlay_local.ipv4),
                std::net::IpAddr::V6(directory.overlay_local.ipv6),
                std::net::IpAddr::V4(directory.overlay_peer.ipv4),
                std::net::IpAddr::V6(directory.overlay_peer.ipv6),
            ],
        )),
        forwarding: meshvia_core::ForwardingScope::default(),
        dynamic_forwarding: Some(ctx.exit_forwarding.clone()),
    }
}

/// Discover one server-reflexive candidate per reachable STUN server. Distinct
/// public mappings matter under endpoint-dependent NAT: a peer can only reach
/// the mapping that matches its own NAT filtering, so a single mapping leaves
/// hole punching to chance.
///
/// The queries are deliberately serial on the session's socket. Concurrent
/// `stun_mapping` calls share one `UdpSocket`; each call receives and discards
/// datagrams from the other servers while waiting for its own source, so in
/// practice the parallel version often harvested zero srflx candidates even
/// though every server answered. A bounded total budget keeps a silent server
/// from delaying the handshake.
pub(super) async fn stun_candidates(
    ctx: &SessionContext,
    socket: &Arc<tokio::net::UdpSocket>,
) -> Vec<meshvia_connect::candidates::Candidate> {
    if !ctx.stun_enabled {
        return Vec::new();
    }
    let mut servers: Vec<String> = Vec::new();
    if let Some(server) = ctx.stun_server {
        servers.push(server.to_string());
    }
    for server in meshvia_connect::platform::DEFAULT_STUN_SERVERS {
        let server = (*server).to_owned();
        if !servers.contains(&server) {
            servers.push(server);
        }
    }
    let mut candidates = Vec::new();
    // A single lost STUN query used to leave the candidate set with only one
    // NAT exit. On this dual-accelerator network the same server answers in
    // ~40 ms on one run and silently drops the query on the next, so the
    // first direct attempt could not reach the peer's domestic mapping even
    // though the mapping existed. Retry only the servers that failed, once,
    // inside a bounded total budget; successful mappings are kept and never
    // re-queried.
    let deadline = tokio::time::Instant::now() + Duration::from_millis(4_000);
    let mut failed = Vec::new();
    for server in &servers {
        if !stun_query(
            ctx,
            socket,
            server,
            1,
            Duration::from_millis(900),
            deadline,
            &mut candidates,
        )
        .await
        {
            failed.push(server.clone());
        }
    }
    for server in &failed {
        let _ = stun_query(
            ctx,
            socket,
            server,
            2,
            Duration::from_millis(600),
            deadline,
            &mut candidates,
        )
        .await;
    }
    candidates
}

/// Runs one serial STUN binding on the session socket and records its typed
/// outcome. Returns true only when a server-reflexive mapping was learned.
async fn stun_query(
    ctx: &SessionContext,
    socket: &Arc<tokio::net::UdpSocket>,
    server: &str,
    attempt: u32,
    max_budget: Duration,
    deadline: tokio::time::Instant,
    candidates: &mut Vec<meshvia_connect::candidates::Candidate>,
) -> bool {
    use meshvia_connect::candidates::{stun_mapping, Candidate};
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return false;
    }
    let budget = remaining.min(max_budget);
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(budget, stun_mapping(server, socket.as_ref(), budget)).await;
    let (ok, mapped, error) = match &result {
        Ok(Ok(mapped)) => (true, Some(mapped.to_string()), None),
        Ok(Err(error)) => (false, None, Some(error.code.name())),
        Err(_) => (false, None, Some("timeout")),
    };
    ctx.diag.note(
        "stun_probe",
        serde_json::json!({
            "server": server,
            "attempt": attempt,
            "ok": ok,
            "mapped": mapped,
            "error": error,
            "ms": started.elapsed().as_millis() as u64,
        }),
    );
    if let Ok(Ok(mapped)) = result {
        meshvia_connect::candidates::merge_candidates(
            candidates,
            [Candidate::server_reflexive(mapped, server)],
        );
        true
    } else {
        false
    }
}

async fn prepare_candidates(
    ctx: &SessionContext,
    settings: &BridgeSettings,
) -> Result<
    (
        Arc<tokio::net::UdpSocket>,
        Vec<meshvia_connect::candidates::Candidate>,
    ),
    MeshError,
> {
    let (socket, mut candidates) = bind_udp_on(ctx.underlay_interface.as_deref()).await?;
    for candidate in stun_candidates(ctx, &socket).await {
        meshvia_connect::candidates::merge_candidates(&mut candidates, [candidate]);
    }
    meshvia_connect::control::validate_client_candidates(&candidates)?;
    let filtered = filter_underlay_candidates(settings, candidates);
    if filtered.is_empty() {
        return Err(MeshError::with_context(
            ErrorCode::CandidateInvalid,
            "no underlay candidates remain after excluding overlay addresses",
        ));
    }
    Ok((socket, filtered))
}

fn base_config(
    ctx: &SessionContext,
    role: Role,
    directory: &AttemptContext,
    session_id: meshvia_connect::wire::SessionId,
    token: String,
    socket: Arc<tokio::net::UdpSocket>,
) -> ConnectionConfig {
    let mut config = ConnectionConfig::new(
        role,
        ctx.identity.clone(),
        directory.peer.record.clone(),
        directory.network,
        session_id,
        token,
        socket,
    );
    config.relay_ticket_source = Some(Arc::new(ControllerRelayTicketSource::new(
        ctx.client.clone(),
    )));
    config.peer_candidate_source = Some(Arc::new(ControllerPeerCandidateSource::new(
        ctx.client.clone(),
    )));
    config.local_candidate_publisher = Some(Arc::new(ControllerCandidatePublisher::new(
        ctx.client.clone(),
    )));
    config.stun_server = ctx.stun_server;
    config.underlay_interface = ctx.underlay_interface.clone();
    config.relay_wss_ca = ctx.relay_wss_ca.clone();
    config.endpoint_resolver = Some(ctx.endpoint_resolver.clone());
    // Diagnostic accelerator only: it can shorten the rekey interval so a
    // public-path rekey can be exercised in minutes instead of an hour. It is
    // gated by the existing debug flag and can never lengthen the interval.
    if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
        if let Some(seconds) = std::env::var("MESHVIA_REKEY_AFTER_SECS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
        {
            config.rekey.policy.max_age = Duration::from_secs(seconds.clamp(10, 3600));
        }
    }
    config
}

async fn run_session_bridge(
    ctx: &SessionContext,
    directory: &AttemptContext,
    session: ConnectionSession,
    monitor: AuthorizationMonitor,
    settings: BridgeSettings,
    role: &str,
    cancel: &CancellationToken,
) -> Result<(), MeshError> {
    let host = Arc::new(HelperHost::new(ctx.helper.clone()));
    let interface_host = host.clone();
    let interface: meshvia_session::bridge::InterfaceName =
        Arc::new(move || interface_host.interface_name());
    let (updates, receiver) = mpsc::unbounded_channel::<BridgeUpdate>();
    let status = ctx.status.clone();
    let apply = tokio::spawn(apply_updates(receiver, status));
    let result = run_bridge(
        session,
        monitor,
        host,
        interface,
        settings,
        directory.network,
        directory.peer.device_id,
        directory.local.device_id,
        role,
        updates,
        cancel.clone(),
    )
    .await;
    let _ = apply.await;
    result
}

/// The bridge owns the identity of the session it is running. A retiring
/// accept task may clear the visible view after a replacement commits; the
/// next bridge status must restore the identity so the replacement probe does
/// not run without a peer and wait for the old grace to expire.
fn apply_bridge_identity(
    view: &mut SessionView,
    role: String,
    session_id: String,
    peer: DeviceId,
    network: NetworkId,
) {
    view.role = Some(role);
    view.session_id = Some(session_id);
    view.peer = Some(peer);
    view.network = Some(network);
}

async fn apply_updates(mut receiver: mpsc::UnboundedReceiver<BridgeUpdate>, status: SharedStatus) {
    while let Some(update) = receiver.recv().await {
        match update {
            BridgeUpdate::Status(snapshot) => {
                status.update(|view| {
                    view.state = match snapshot.state.as_str() {
                        "connected" => {
                            if matches!(
                                snapshot.health.as_str(),
                                "degraded"
                                    | "relay_authorization_expired"
                                    | "keepalive_recovering"
                                    | "path_validating"
                            ) {
                                SessionState::Degraded
                            } else {
                                SessionState::Connected
                            }
                        }
                        "failed" => SessionState::Failed,
                        "disconnected" => SessionState::Idle,
                        _ => view.state,
                    };
                    // The bridge is the authority for the identity of the
                    // session it is running. A retiring bridge (or an old
                    // accept task) may clear the visible view after a
                    // replacement committed; without restoring these fields
                    // here, the next recovery finds no peer and cannot
                    // negotiate a replacement until the old grace expires.
                    apply_bridge_identity(
                        view,
                        snapshot.role,
                        snapshot.session_id,
                        snapshot.peer,
                        snapshot.network,
                    );
                    view.health = Some(snapshot.health);
                    view.path = Some(snapshot.path);
                    view.underlay = Some(snapshot.underlay);
                    view.endpoint = Some(snapshot.endpoint);
                    view.rtt_ms = snapshot.rtt_ms;
                    view.tx_bytes = snapshot.tx_bytes;
                    view.rx_bytes = snapshot.rx_bytes;
                    view.inbound_blocked = snapshot.inbound_blocked;
                    view.epoch = snapshot.epoch;
                    view.generation = snapshot.generation;
                    view.rekeys_completed = snapshot.rekeys_completed;
                    view.rekey_failures = snapshot.rekey_failures;
                    view.keepalive_timeouts = snapshot.keepalive_timeouts;
                    view.last_rekey_error = snapshot.last_rekey_error;
                    view.last_rekey_duration_ms = snapshot.last_rekey_duration_ms;
                    view.last_rekey_completed_at_ms = snapshot.last_rekey_completed_at_ms;
                    view.path_generation = snapshot.path_generation;
                    view.path_switches = snapshot.path_switches;
                    view.direct_probes = snapshot.direct_probes;
                    view.direct_probe_sent = snapshot.direct_probe_sent;
                    view.direct_probe_acked = snapshot.direct_probe_acked;
                    view.direct_probe_unanswered = snapshot.direct_probe_unanswered;
                    view.direct_probe_send_failures = snapshot.direct_probe_send_failures;
                    view.direct_probe_rejected_acks = snapshot.direct_probe_rejected_acks;
                    view.last_direct_probe_targets = snapshot.last_direct_probe_targets;
                    view.last_direct_probe_at_ms = snapshot.last_direct_probe_at_ms;
                    view.direct_probe_ack_endpoint = snapshot.direct_probe_ack_endpoint;
                    view.direct_candidates = snapshot.direct_candidates;
                    view.path_checks_received = snapshot.path_checks_received;
                    view.path_checks_acked = snapshot.path_checks_acked;
                    view.path_checks_rejected = snapshot.path_checks_rejected;
                    view.peer_reflexive_learned = snapshot.peer_reflexive_learned;
                    view.send_failures = snapshot.send_failures;
                    view.decrypt_failures = snapshot.decrypt_failures;
                    view.replay_rejections = snapshot.replay_rejections;
                    view.nonce_gap_packets = snapshot.nonce_gap_packets;
                    view.invalid_frames = snapshot.invalid_frames;
                    view.last_epoch_rejections = snapshot.last_epoch_rejections;
                    view.keepalives_sent = snapshot.keepalives_sent;
                    view.packet_sequence = snapshot.packet_sequence;
                    view.bridge_tx_packets = snapshot.bridge_tx_packets;
                    view.bridge_tx_bytes = snapshot.bridge_tx_bytes;
                    view.bridge_rx_packets = snapshot.bridge_rx_packets;
                    view.bridge_rx_bytes = snapshot.bridge_rx_bytes;
                    view.packets_in = snapshot.packets_in;
                    view.packets_out = snapshot.packets_out;
                    view.bytes_in = snapshot.bytes_in;
                    view.bytes_out = snapshot.bytes_out;
                    view.packet_drops = snapshot.packet_drops;
                    view.outbound_backpressure = snapshot.outbound_backpressure;
                    view.last_path_switch_reason = snapshot.last_path_switch_reason;
                    view.tun = snapshot.tun;
                    view.relay_ticket = snapshot.relay_ticket;
                    view.authorization = snapshot.authorization;
                    view.last_error = snapshot.error;
                    view.local_ipv4 = snapshot
                        .local_addresses
                        .iter()
                        .find(|address| address.is_ipv4())
                        .map(ToString::to_string);
                    view.local_ipv6 = snapshot
                        .local_addresses
                        .iter()
                        .find(|address| address.is_ipv6())
                        .map(ToString::to_string);
                    view.peer_ipv4 = snapshot
                        .peer_addresses
                        .iter()
                        .find(|address| address.is_ipv4())
                        .map(ToString::to_string);
                    view.peer_ipv6 = snapshot
                        .peer_addresses
                        .iter()
                        .find(|address| address.is_ipv6())
                        .map(ToString::to_string);
                });
            }
            BridgeUpdate::Event(BridgeEvent::BridgeStarted { tun, .. }) => {
                status.update(|view| view.tun = tun);
            }
            BridgeUpdate::Event(BridgeEvent::BridgeStopped { .. }) => {}
            BridgeUpdate::Event(_) => {}
        }
    }
}

/// Record one establishment stage. The duration and outcome make a slow
/// recovery attributable to a specific step instead of a single timeout.
fn note_stage(
    ctx: &SessionContext,
    role: &str,
    stage: &str,
    started: std::time::Instant,
    error: Option<&MeshError>,
) {
    ctx.diag.note(
        "establish_stage",
        serde_json::json!({
            "role": role,
            "stage": stage,
            "ms": started.elapsed().as_millis() as u64,
            "ok": error.is_none(),
            "error": error.map(|error| error.code.name()),
        }),
    );
}

/// Send a fresh offer, wait for acceptance and complete the Noise handshake
/// without starting the bridge. Used both by the retry supervisor (status
/// updates on) and by a replacement candidate (status updates off).
pub(crate) async fn establish_initiator(
    ctx: &SessionContext,
    network: NetworkId,
    peer: DeviceId,
    cancel: &CancellationToken,
    update_status: bool,
) -> Result<Option<EstablishedSession>, MeshError> {
    let _negotiation = ctx.negotiation.lock().await;
    if cancel.is_cancelled() {
        return Ok(None);
    }
    ctx.diag.note(
        "establish_start",
        serde_json::json!({"role": "initiator", "network": network.to_hex(), "peer": peer.to_hex()}),
    );
    let started_at = std::time::Instant::now();
    let stage_started = std::time::Instant::now();
    let directory = match resolve_directory(ctx, network, peer).await {
        Ok(directory) => {
            note_stage(ctx, "initiator", "directory", stage_started, None);
            directory
        }
        Err(error) => {
            note_stage(ctx, "initiator", "directory", stage_started, Some(&error));
            return Err(error);
        }
    };
    if !ctx
        .access
        .is_trusted(network, peer, &directory.peer.record.identity_public)
    {
        return Err(MeshError::with_context(
            ErrorCode::UntrustedDevice,
            "trust this device once before connecting",
        ));
    }
    if update_status {
        ctx.status.update(|view| {
            view.local_ipv4 = Some(directory.overlay_local.ipv4.to_string());
            view.local_ipv6 = Some(directory.overlay_local.ipv6.to_string());
            view.peer_ipv4 = Some(directory.overlay_peer.ipv4.to_string());
            view.peer_ipv6 = Some(directory.overlay_peer.ipv6.to_string());
            view.peer_name = Some(directory.peer.name.clone());
            view.network = Some(network);
            view.peer = Some(peer);
        });
    }
    let settings = bridge_settings(ctx, &directory);
    let stage_started = std::time::Instant::now();
    let (socket, candidates) = match prepare_candidates(ctx, &settings).await {
        Ok(prepared) => {
            note_stage(ctx, "initiator", "candidates", stage_started, None);
            prepared
        }
        Err(error) => {
            note_stage(ctx, "initiator", "candidates", stage_started, Some(&error));
            return Err(error);
        }
    };
    let stage_started = std::time::Instant::now();
    let offer = match ctx
        .client
        .offer_connection(network, peer, candidates.clone())
        .await
    {
        Ok(offer) => {
            note_stage(ctx, "initiator", "offer", stage_started, None);
            offer
        }
        Err(error) => {
            note_stage(ctx, "initiator", "offer", stage_started, Some(&error));
            return Err(error);
        }
    };
    let stage_started = std::time::Instant::now();
    let deadline = tokio::time::Instant::now() + offer_wait_duration(offer.expires_at_ms, now_ms());
    let status = loop {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        if tokio::time::Instant::now() >= deadline {
            let error = MeshError::with_context(
                ErrorCode::ConnectionTimeout,
                "the peer did not accept the connection offer",
            );
            note_stage(ctx, "initiator", "offer_wait", stage_started, Some(&error));
            return Err(error);
        }
        let status = match ctx.client.offer_status(network, offer.session_id).await {
            Ok(status) => status,
            Err(error) => {
                note_stage(ctx, "initiator", "offer_wait", stage_started, Some(&error));
                return Err(error);
            }
        };
        if status.accepted {
            break status;
        }
        tokio::select! {
            // The controller allows 120 requests per device per 60 s. Polling
            // every 300 ms used ~200 requests/min by itself and made the
            // controller reject the very client that was trying to connect
            // (4111), so offer acceptance could never be observed.
            _ = tokio::time::sleep(OFFER_STATUS_POLL) => {}
            _ = cancel.cancelled() => return Ok(None),
        }
    };
    note_stage(ctx, "initiator", "offer_wait", stage_started, None);
    let mut peer_candidates = filter_underlay_candidates(&settings, status.peer_candidates);
    meshvia_connect::control::validate_client_candidates(&peer_candidates)?;
    let stage_started = std::time::Instant::now();
    let relay_ticket = match ctx.client.relay_ticket(network, offer.session_id).await {
        Ok(ticket) => {
            note_stage(ctx, "initiator", "relay_ticket", stage_started, None);
            Some(ticket.ticket)
        }
        Err(error) if error.code == ErrorCode::RelayUnavailable => {
            note_stage(
                ctx,
                "initiator",
                "relay_ticket",
                stage_started,
                Some(&error),
            );
            None
        }
        Err(error) => {
            note_stage(
                ctx,
                "initiator",
                "relay_ticket",
                stage_started,
                Some(&error),
            );
            None
        }
    };
    let mut config = base_config(
        ctx,
        Role::Initiator,
        &directory,
        offer.session_id,
        offer.token.clone(),
        socket,
    );
    let settings_filter = settings.clone();
    config.peer_candidate_filter = Some(Arc::new(move |candidates| {
        filter_underlay_candidates(&settings_filter, candidates)
    }));
    config.peer_candidates = std::mem::take(&mut peer_candidates);
    config.relay_ticket = relay_ticket;
    config.local_candidates = candidates;
    let local_candidate_count = config.local_candidates.len();
    let stage_started = std::time::Instant::now();
    let session = match tokio::select! {
        session = establish(config) => session,
        _ = cancel.cancelled() => return Ok(None),
    } {
        Ok(session) => {
            note_stage(ctx, "initiator", "handshake", stage_started, None);
            session
        }
        Err(error) => {
            note_stage(ctx, "initiator", "handshake", stage_started, Some(&error));
            return Err(error);
        }
    };
    let stage_started = std::time::Instant::now();
    let members = match refresh_members(&ctx.client, network).await {
        Ok(members) => {
            note_stage(ctx, "initiator", "members", stage_started, None);
            members
        }
        Err(error) => {
            note_stage(ctx, "initiator", "members", stage_started, Some(&error));
            return Err(error);
        }
    };
    let stage_started = std::time::Instant::now();
    let monitor = match AuthorizationMonitor::start(
        ctx.client.clone(),
        network,
        directory.local.device_id,
        members,
        MONITOR_INTERVAL,
    ) {
        Ok(monitor) => {
            note_stage(ctx, "initiator", "monitor", stage_started, None);
            monitor
        }
        Err(error) => {
            note_stage(ctx, "initiator", "monitor", stage_started, Some(&error));
            return Err(error);
        }
    };
    ctx.diag.note(
        "establish_done",
        serde_json::json!({
            "role": "initiator",
            "peer": peer.to_hex(),
            "total_ms": started_at.elapsed().as_millis() as u64,
            "candidates": local_candidate_count,
        }),
    );
    Ok(Some(EstablishedSession {
        directory,
        session,
        monitor,
        settings,
        role: "initiator",
    }))
}

async fn attempt_initiator(
    ctx: &SessionContext,
    network: NetworkId,
    peer: DeviceId,
    cancel: &CancellationToken,
) -> Result<(), MeshError> {
    let Some(established) = establish_initiator(ctx, network, peer, cancel, true).await? else {
        return Ok(());
    };
    established.run(ctx, cancel).await
}

/// A fully negotiated session that has not touched the TUN yet. The caller
/// decides when to retire the previous bridge and start this one, so a new
/// session can be validated while a recovering session still protects the old
/// connection.
pub(crate) struct EstablishedSession {
    directory: AttemptContext,
    session: ConnectionSession,
    monitor: AuthorizationMonitor,
    settings: BridgeSettings,
    role: &'static str,
}

impl EstablishedSession {
    pub(crate) fn role(&self) -> &'static str {
        self.role
    }

    pub(crate) fn peer(&self) -> DeviceId {
        self.directory.peer.device_id
    }

    pub(crate) fn peer_name(&self) -> &str {
        &self.directory.peer.name
    }

    pub(crate) fn network(&self) -> NetworkId {
        self.directory.network
    }

    pub(crate) async fn run(
        self,
        ctx: &SessionContext,
        cancel: &CancellationToken,
    ) -> Result<(), MeshError> {
        run_session_bridge(
            ctx,
            &self.directory,
            self.session,
            self.monitor,
            self.settings,
            self.role,
            cancel,
        )
        .await
    }
}

/// Signal the controller, exchange candidates and complete the Noise handshake
/// without starting the bridge. `update_status` is false for a replacement
/// candidate: the active session still owns the visible state until commit.
pub(crate) async fn establish_responder(
    ctx: &SessionContext,
    directory: AttemptContext,
    offer: &PendingOffer,
    cancel: &CancellationToken,
    update_status: bool,
) -> Result<Option<EstablishedSession>, MeshError> {
    let _negotiation = ctx.negotiation.lock().await;
    if cancel.is_cancelled() {
        return Ok(None);
    }
    let network = directory.network;
    let started_at = std::time::Instant::now();
    ctx.diag.note(
        "establish_start",
        serde_json::json!({
            "role": "responder",
            "network": network.to_hex(),
            "peer": offer.initiator.to_hex(),
            "offer_ms_remaining": offer.expires_at_ms.saturating_sub(now_ms()),
            "offer_candidates": offer.candidates.len(),
        }),
    );
    if update_status {
        ctx.status.update(|view| {
            view.local_ipv4 = Some(directory.overlay_local.ipv4.to_string());
            view.local_ipv6 = Some(directory.overlay_local.ipv6.to_string());
            view.peer_ipv4 = Some(directory.overlay_peer.ipv4.to_string());
            view.peer_ipv6 = Some(directory.overlay_peer.ipv6.to_string());
            view.peer_name = Some(offer.initiator_name.clone());
            view.network = Some(network);
            view.peer = Some(offer.initiator);
        });
    }
    let settings = bridge_settings(ctx, &directory);
    let stage_started = std::time::Instant::now();
    let (socket, candidates) = match prepare_candidates(ctx, &settings).await {
        Ok(prepared) => {
            note_stage(ctx, "responder", "candidates", stage_started, None);
            prepared
        }
        Err(error) => {
            note_stage(ctx, "responder", "candidates", stage_started, Some(&error));
            return Err(error);
        }
    };
    let stage_started = std::time::Instant::now();
    let accepted = match ctx
        .client
        .accept_offer(network, offer.session_id, candidates.clone())
        .await
    {
        Ok(accepted) => {
            note_stage(ctx, "responder", "accept", stage_started, None);
            accepted
        }
        Err(error) => {
            note_stage(ctx, "responder", "accept", stage_started, Some(&error));
            return Err(error);
        }
    };
    if !accepted.accepted {
        let error = MeshError::with_context(
            ErrorCode::ControllerRejected,
            "the controller did not accept the connection offer",
        );
        note_stage(ctx, "responder", "accept", stage_started, Some(&error));
        return Err(error);
    }
    let stage_started = std::time::Instant::now();
    let relay_ticket = match ctx.client.relay_ticket(network, offer.session_id).await {
        Ok(ticket) => {
            note_stage(ctx, "responder", "relay_ticket", stage_started, None);
            Some(ticket.ticket)
        }
        Err(error) if error.code == ErrorCode::RelayUnavailable => {
            note_stage(
                ctx,
                "responder",
                "relay_ticket",
                stage_started,
                Some(&error),
            );
            None
        }
        Err(error) => {
            note_stage(
                ctx,
                "responder",
                "relay_ticket",
                stage_started,
                Some(&error),
            );
            None
        }
    };
    let mut config = base_config(
        ctx,
        Role::Responder,
        &directory,
        offer.session_id,
        offer.token.clone(),
        socket,
    );
    let settings_filter = settings.clone();
    config.peer_candidate_filter = Some(Arc::new(move |candidates| {
        filter_underlay_candidates(&settings_filter, candidates)
    }));
    config.peer_candidates = filter_underlay_candidates(&settings, offer.candidates.clone());
    config.relay_ticket = relay_ticket;
    config.local_candidates = candidates;
    let local_candidate_count = config.local_candidates.len();
    let stage_started = std::time::Instant::now();
    let session = match tokio::select! {
        session = establish(config) => session,
        _ = cancel.cancelled() => return Ok(None),
    } {
        Ok(session) => {
            note_stage(ctx, "responder", "handshake", stage_started, None);
            session
        }
        Err(error) => {
            note_stage(ctx, "responder", "handshake", stage_started, Some(&error));
            return Err(error);
        }
    };
    let stage_started = std::time::Instant::now();
    let members = match refresh_members(&ctx.client, network).await {
        Ok(members) => {
            note_stage(ctx, "responder", "members", stage_started, None);
            members
        }
        Err(error) => {
            note_stage(ctx, "responder", "members", stage_started, Some(&error));
            return Err(error);
        }
    };
    let stage_started = std::time::Instant::now();
    let monitor = match AuthorizationMonitor::start(
        ctx.client.clone(),
        network,
        directory.local.device_id,
        members,
        MONITOR_INTERVAL,
    ) {
        Ok(monitor) => {
            note_stage(ctx, "responder", "monitor", stage_started, None);
            monitor
        }
        Err(error) => {
            note_stage(ctx, "responder", "monitor", stage_started, Some(&error));
            return Err(error);
        }
    };
    ctx.diag.note(
        "establish_done",
        serde_json::json!({
            "role": "responder",
            "peer": offer.initiator.to_hex(),
            "total_ms": started_at.elapsed().as_millis() as u64,
            "candidates": local_candidate_count,
        }),
    );
    Ok(Some(EstablishedSession {
        directory,
        session,
        monitor,
        settings,
        role: "responder",
    }))
}

async fn attempt_responder(
    ctx: &SessionContext,
    directory: AttemptContext,
    offer: &PendingOffer,
    cancel: &CancellationToken,
) -> Result<(), MeshError> {
    let Some(established) = establish_responder(ctx, directory, offer, cancel, true).await? else {
        return Ok(());
    };
    established.run(ctx, cancel).await
}

/// Spawn the initiator supervisor. The task retries until the user cancels or
/// a terminal authorization/configuration error is observed.
pub fn spawn_initiator(
    ctx: SessionContext,
    network: NetworkId,
    peer: DeviceId,
    peer_name: String,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut backoff = RETRY_MIN;
        let mut first = true;
        loop {
            if cancel.is_cancelled() {
                break;
            }
            ctx.status
                .begin_attempt(network, peer, &peer_name, "initiator", !first);
            let result = attempt_initiator(&ctx, network, peer, &cancel).await;
            if cancel.is_cancelled() {
                break;
            }
            match result {
                Ok(()) => {}
                Err(error) => {
                    if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
                        eprintln!(
                            "desktop-session: initiator attempt failed peer={} error={:?}",
                            peer.to_hex(),
                            error
                        );
                    }
                    ctx.status.update(|view| {
                        view.state = SessionState::Reconnecting;
                        view.last_error = Some(error.clone());
                    });
                    if terminal_error(&error) {
                        ctx.status.update(|view| {
                            view.state = SessionState::Failed;
                            view.desired = false;
                        });
                        return;
                    }
                }
            }
            first = false;
            tokio::select! {
                _ = tokio::time::sleep(backoff) => {}
                _ = cancel.cancelled() => break,
            }
            backoff = (backoff * 2).min(RETRY_MAX);
        }
        ctx.status.update(|view| {
            if view.state != SessionState::Failed {
                view.state = SessionState::Idle;
            }
            view.desired = false;
        });
    })
}

/// Result of one inbound-offer poll.
///
/// `Failed` is deliberately not terminal: the controller keeps an offer
/// advertised for longer than an initiator is willing to wait, so a responder
/// can accept an offer the initiator has already abandoned. The service keeps
/// this offer's expiry and skips it while continuing to poll for the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundOutcome {
    NoOffer,
    Accepted,
    Failed { expires_at_ms: u64 },
}

/// How much of an offer's advertised lifetime must remain before accepting it.
/// An offer that is about to expire belongs to an initiator that is about to
/// stop polling it.
const OFFER_ACCEPT_MARGIN_MS: u64 = 2_000;

/// Pick the newest offer that the initiator is still polling.
///
/// The controller keeps an offer for its full signed TTL, which is longer than
/// an initiator waits for an answer. HashMap iteration order is unrelated to
/// age, so the old `find` could accept an abandoned offer and then time out in
/// `establish`. Newest-first plus a remaining-lifetime margin is the fix.
pub(crate) fn select_offer(
    offers: &[meshvia_connect::control::PendingOffer],
    now: u64,
    min_offer_expiry_ms: u64,
) -> Option<meshvia_connect::control::PendingOffer> {
    offers
        .iter()
        .filter(|offer| {
            offer.expires_at_ms > now.saturating_add(OFFER_ACCEPT_MARGIN_MS)
                && offer.expires_at_ms > min_offer_expiry_ms
        })
        .max_by_key(|offer| offer.expires_at_ms)
        .cloned()
}

/// Accept at most one inbound offer. The service loops this while the app is
/// running and no user session is active.
/// Select and validate the newest fresh inbound offer. Trust is checked here
/// (not only in the controller directory) and again by the bridge. Returns
/// `None` when no offer is fresh or the peer is not trusted.
pub(crate) async fn select_inbound_offer(
    ctx: &SessionContext,
    network: NetworkId,
    min_offer_expiry_ms: u64,
) -> Result<Option<(PendingOffer, AttemptContext)>, MeshError> {
    let offers = ctx.client.pending_offers(network).await?;
    let now = now_ms();
    // Offers are kept by the controller for OFFER_TTL_MS, but an initiator
    // waits only a fraction of that. Accept the newest offer that still has a
    // usable lifetime; an arbitrarily chosen stale offer produces a
    // guaranteed handshake timeout.
    let Some(offer) = select_offer(&offers.offers, now, min_offer_expiry_ms) else {
        return Ok(None);
    };
    // Membership in the controller directory is not trust. A peer that has not
    // been explicitly trusted on this Mac must not even complete an offer
    // handshake. The offer is left to expire rather than accepted and then
    // failed, so the initiator cannot use acceptance as a trust signal.
    let directory = match resolve_directory(ctx, network, offer.initiator).await {
        Ok(directory) => directory,
        Err(error)
            if matches!(
                error.code,
                ErrorCode::UntrustedDevice | ErrorCode::NetworkUnauthorized
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if !ctx.access.is_trusted(
        network,
        offer.initiator,
        &directory.peer.record.identity_public,
    ) {
        return Ok(None);
    }
    Ok(Some((offer, directory)))
}

pub async fn accept_inbound(
    ctx: &SessionContext,
    network: NetworkId,
    cancel: &CancellationToken,
    min_offer_expiry_ms: u64,
) -> Result<InboundOutcome, MeshError> {
    let current = ctx.status.get();
    if current.desired
        || matches!(
            current.state,
            SessionState::Connecting
                | SessionState::Connected
                | SessionState::Degraded
                | SessionState::Reconnecting
                | SessionState::Disconnecting
        )
    {
        return Ok(InboundOutcome::NoOffer);
    }
    let Some((offer, directory)) = select_inbound_offer(ctx, network, min_offer_expiry_ms).await?
    else {
        return Ok(InboundOutcome::NoOffer);
    };
    ctx.status.update(|view| {
        view.state = SessionState::Connecting;
        view.desired = false;
        view.network = Some(network);
        view.peer = Some(offer.initiator);
        view.peer_name = Some(offer.initiator_name.clone());
        view.role = Some("responder".to_owned());
        view.last_error = None;
    });
    if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
        eprintln!(
            "desktop-session: accepting responder offer session={} expires_in_ms={} peer_candidates={}",
            offer.session_id.to_hex(),
            offer.expires_at_ms.saturating_sub(now_ms()),
            offer.candidates.len()
        );
    }
    let result = attempt_responder(ctx, directory, &offer, cancel).await;
    if cancel.is_cancelled() {
        ctx.status.clear_after_disconnect();
        return Ok(InboundOutcome::Accepted);
    }
    match result {
        Ok(()) => {
            ctx.status.clear_after_disconnect();
            Ok(InboundOutcome::Accepted)
        }
        Err(error) => {
            if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
                eprintln!(
                    "desktop-session: responder offer failed session={} error={:?}",
                    offer.session_id.to_hex(),
                    error
                );
            }
            ctx.status.update(|view| {
                view.state = SessionState::Failed;
                view.last_error = Some(error.clone());
            });
            if terminal_error(&error) {
                return Err(error);
            }
            Ok(InboundOutcome::Failed {
                expires_at_ms: offer.expires_at_ms,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_bridge_restores_identity_after_a_disconnect_clear() {
        let status = SharedStatus::new();
        let network = NetworkId::from_bytes([3; 16]);
        let peer = DeviceId::parse(&"22".repeat(32)).unwrap();
        status.begin_attempt(network, peer, "Mac B", "responder", false);
        status.clear_after_disconnect();
        assert!(status.get().peer.is_none());
        status.update(|view| {
            apply_bridge_identity(
                view,
                "responder".to_owned(),
                "session-a".to_owned(),
                peer,
                network,
            );
        });
        let view = status.get();
        assert_eq!(view.peer, Some(peer));
        assert_eq!(view.network, Some(network));
        assert_eq!(view.role.as_deref(), Some("responder"));
        assert_eq!(view.session_id.as_deref(), Some("session-a"));
    }

    #[test]
    fn status_transitions_are_typed_and_clear_peer_data() {
        let status = SharedStatus::new();
        let network = NetworkId::from_bytes([3; 16]);
        let peer = DeviceId::parse(&"11".repeat(32)).unwrap();
        status.begin_attempt(network, peer, "Mac B", "initiator", false);
        let view = status.get();
        assert_eq!(view.state, SessionState::Connecting);
        assert!(view.desired);
        status.update(|view| {
            view.state = SessionState::Connected;
            view.local_ipv4 = Some("10.213.77.2".to_owned());
        });
        status.clear_after_disconnect();
        let view = status.get();
        assert_eq!(view.state, SessionState::Idle);
        assert!(!view.desired);
        assert!(view.peer.is_none());
        assert!(view.local_ipv4.is_none());
    }

    #[test]
    fn terminal_errors_stop_retrying() {
        assert!(terminal_error(&MeshError::new(ErrorCode::DeviceRevoked)));
        assert!(terminal_error(&MeshError::new(
            ErrorCode::NativeHostUnavailable
        )));
        assert!(!terminal_error(&MeshError::new(
            ErrorCode::ControllerUnavailable
        )));
        assert!(!terminal_error(&MeshError::new(
            ErrorCode::ConnectionTimeout
        )));
        assert!(!terminal_error(&MeshError::new(ErrorCode::PlatformClosed)));
    }

    #[test]
    fn offer_wait_covers_a_late_acceptance_and_is_bounded() {
        let now = 1_000_000;
        assert_eq!(offer_wait_duration(now + 60_000, now), OFFER_WAIT_MAX);
        assert_eq!(
            offer_wait_duration(now + 20_000, now),
            Duration::from_secs(20)
        );
        assert_eq!(offer_wait_duration(now + 1_000, now), OFFER_WAIT_MIN);
        assert_eq!(
            offer_wait_duration(now.saturating_sub(5_000), now),
            OFFER_WAIT_MIN
        );
    }

    fn pending_offer(expires_at_ms: u64) -> meshvia_connect::control::PendingOffer {
        meshvia_connect::control::PendingOffer {
            session_id: meshvia_connect::wire::SessionId::random(),
            token: "test".to_owned(),
            initiator: meshvia_connect::identity::DeviceIdentity::generate().device_id(),
            initiator_name: "peer".to_owned(),
            candidates: Vec::new(),
            expires_at_ms,
        }
    }

    #[test]
    fn newest_offer_wins_regardless_of_response_order() {
        let old = pending_offer(10_000);
        let newest = pending_offer(30_000);
        let middle = pending_offer(20_000);
        let selected = select_offer(&[old, newest.clone(), middle], 1_000, 0)
            .expect("a fresh offer must be selected");
        assert_eq!(selected.session_id, newest.session_id);
    }

    #[test]
    fn offers_too_close_to_expiry_are_not_accepted() {
        let now = 1_000;
        let nearly_expired = pending_offer(now + OFFER_ACCEPT_MARGIN_MS);
        assert!(select_offer(&[nearly_expired], now, 0).is_none());
    }

    #[test]
    fn failed_offer_and_older_ones_are_skipped() {
        let failed = pending_offer(20_000);
        let older = pending_offer(19_000);
        let next = pending_offer(21_000);
        let selected = select_offer(&[failed.clone(), older, next.clone()], 1_000, 20_000)
            .expect("the next fresh offer must be selected");
        assert_eq!(selected.session_id, next.session_id);
        assert!(select_offer(&[failed], 1_000, 20_000).is_none());
    }
}
