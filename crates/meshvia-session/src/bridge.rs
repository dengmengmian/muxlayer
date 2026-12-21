//! Real IP packet bridge over an established P1 session.
//!
//! The bridge is a thin adapter: `MeshRuntime` owns the TUN device, routes,
//! cancellation and packet counters; `SessionTransport` owns the encrypted
//! `ConnectionSession` and never touches the TUN. All address ownership checks
//! happen in `meshvia_core::PacketPolicy` before a packet crosses the trust
//! boundary in either direction.
//!
//! This module is shared by the CLI harness and the desktop runtime. It reports
//! typed status and lifecycle events through a channel; it never writes files,
//! prints JSON, or decides whether the process should exit.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use meshvia_connect::candidates::Candidate;
use meshvia_connect::connection::{ConnectionSession, PathKind};
use meshvia_connect::identity::DeviceId as SessionDeviceId;
use meshvia_connect::wire::{now_ms, InnerKind, InnerMessage, MAX_IP_PACKET_PAYLOAD};
use meshvia_core::{InstanceConfig, MeshRuntime, PacketPolicy, PacketTransport};
use meshvia_platform::{NetworkHost, Route, TunAddress};
use meshvia_types::{
    DeviceId as CoreDeviceId, ErrorCode, InstanceId, MeshError, NetworkId, PlatformKind,
    RuntimeState,
};
use serde::Serialize;
use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;

use crate::authorization::{AuthorizationMonitor, AuthorizationStatus};

const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(1);
const KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(3);
/// Consecutive unanswered keepalives before the session enters a bounded
/// recovery grace. Path switching gets a chance first (a generation change
/// resets the count). Five timeouts is ~15 seconds; a transient relay/NAT
/// outage of tens of seconds must not tear down every TCP session that shares
/// the TUN.
const MAX_KEEPALIVE_TIMEOUTS: u32 = 5;
/// How long the bridge keeps the session, TUN, and its TCP connections alive
/// while the peer is silent. The UI reports `keepalive_recovering`, never
/// "connected"; after the grace the session fails closed.
const KEEPALIVE_RECOVERY_GRACE: Duration = Duration::from_secs(60);

fn keepalive_exhausted(consecutive_timeouts: u32) -> bool {
    consecutive_timeouts >= MAX_KEEPALIVE_TIMEOUTS
}

fn keepalive_grace_expired(recovering_since: Instant, now: Instant, grace: Duration) -> bool {
    now.duration_since(recovering_since) >= grace
}
const RECV_POLL: Duration = Duration::from_millis(200);

/// A local firewall or route change can make one UDP send fail while the
/// session itself is still valid. Treat these as path failures so the existing
/// keepalive/path-switch policy can select another authenticated path; do not
/// tear down the bridge on the first refused datagram.
fn transient_send_error(error: &MeshError) -> bool {
    matches!(
        error.code,
        ErrorCode::PlatformIo | ErrorCode::RelayUnavailable | ErrorCode::ConnectionTimeout
    )
}

/// Ingress policy for packets received from the authenticated peer. The
/// desktop enforces Remote service authorization here, at the data path, so a
/// peer cannot bypass the GUI by connecting to the target's overlay address.
pub trait InboundPacketFilter: Send + Sync {
    fn allow(&self, packet: &meshvia_core::packet::ParsedPacket) -> bool;

    /// Observe a packet this host is sending to the authenticated peer.
    ///
    /// Remote service authorization is about *new inbound connections*, not
    /// about every packet in the reverse direction. A stateless destination
    /// port check would drop the SYN-ACK and data of an SSH connection that
    /// this host initiated, because those packets carry an ephemeral
    /// destination port. Stateful filters record the outbound flow here and
    /// allow its return traffic in `allow`. The default is a no-op so the P1
    /// CLI keeps its existing stateless behaviour.
    fn note_outbound(&self, _packet: &meshvia_core::packet::ParsedPacket) {}
}

#[derive(Clone)]
pub struct BridgeSettings {
    pub local_addresses: Vec<IpAddr>,
    pub local_tun_addresses: Vec<TunAddress>,
    pub peer_addresses: Vec<IpAddr>,
    pub mtu: usize,
    pub underlay: String,
    /// `None` leaves the P1 CLI bridge unchanged. The desktop always installs
    /// one so unauthorized inbound service traffic is dropped by default.
    pub inbound_filter: Option<Arc<dyn InboundPacketFilter>>,
    /// Exit-node/subnet scope. Defaults to peer-only.
    pub forwarding: meshvia_core::ForwardingScope,
    /// Desktop-owned live scope. When present, the Exit session widens or
    /// narrows forwarding without restarting the authenticated bridge.
    pub dynamic_forwarding: Option<Arc<std::sync::RwLock<meshvia_core::ForwardingScope>>>,
}

impl std::fmt::Debug for BridgeSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BridgeSettings")
            .field("local_addresses", &self.local_addresses)
            .field("local_tun_addresses", &self.local_tun_addresses)
            .field("peer_addresses", &self.peer_addresses)
            .field("mtu", &self.mtu)
            .field("underlay", &self.underlay)
            .field("inbound_filter", &self.inbound_filter.is_some())
            .field("forwarding_scope", &!self.forwarding.is_peer_only())
            .field("dynamic_forwarding", &self.dynamic_forwarding.is_some())
            .finish()
    }
}

/// Underlay candidates must never include an address that the local kernel
/// routes into the bridge TUN, nor an address class that cannot carry a
/// cross-host underlay path (loopback, link-local, unspecified, multicast).
/// Sending a UDP handshake to the peer's overlay address would re-enter the
/// local TUN and loop; loopback and link-local candidates belong to one host
/// or one L2 segment and only waste the direct-probe window.
pub fn filter_underlay_candidates(
    settings: &BridgeSettings,
    candidates: Vec<Candidate>,
) -> Vec<Candidate> {
    candidates
        .into_iter()
        .filter(|candidate| {
            let address = candidate.address.ip();
            if !underlay_address_is_usable(address) {
                return false;
            }
            !settings.local_addresses.contains(&address)
                && !settings.peer_addresses.contains(&address)
                && !settings
                    .local_tun_addresses
                    .iter()
                    .any(|tun| prefix_contains(address, tun))
        })
        .collect()
}

fn underlay_address_is_usable(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            !address.is_loopback()
                && !address.is_unspecified()
                && !address.is_multicast()
                && !address.is_link_local()
        }
        IpAddr::V6(address) => {
            !address.is_loopback()
                && !address.is_unspecified()
                && !address.is_multicast()
                && address.segments()[0] & 0xffc0 != 0xfe80
        }
    }
}

fn prefix_contains(address: IpAddr, tun: &TunAddress) -> bool {
    match (address, tun.address) {
        (IpAddr::V4(address), IpAddr::V4(network)) => {
            if tun.prefix_len == 0 {
                true
            } else if tun.prefix_len > 32 {
                false
            } else {
                let mask = u32::MAX << (32 - u32::from(tun.prefix_len));
                u32::from(address) & mask == u32::from(network) & mask
            }
        }
        (IpAddr::V6(address), IpAddr::V6(network)) => {
            if tun.prefix_len == 0 {
                true
            } else if tun.prefix_len > 128 {
                false
            } else {
                let mask = u128::MAX << (128 - u32::from(tun.prefix_len));
                u128::from(address) & mask == u128::from(network) & mask
            }
        }
        _ => false,
    }
}

/// macOS point-to-point utun interfaces derive their peer from the *local*
/// address (`ifconfig utunN inet 10.x.y.z 10.x.y.z+1`), which is not the
/// signed overlay peer. Without an explicit host route, packets for the
/// peer's overlay address leave through the default route and never enter the
/// tunnel. Linux `ip addr add local peer` already installs this route, so the
/// workaround is macOS-only.
fn peer_host_routes(addresses: &[IpAddr]) -> Vec<Route> {
    addresses
        .iter()
        .map(|address| Route {
            destination: *address,
            prefix_len: if address.is_ipv4() { 32 } else { 128 },
        })
        .collect()
}

/// Host contract for the bridge. The caller owns the platform host; the
/// session only needs the standard `NetworkHost` operations plus the name of
/// the interface it created for status reporting.
pub type InterfaceName = Arc<dyn Fn() -> Option<String> + Send + Sync>;

#[derive(Debug, Clone, Default)]
struct BridgeSnapshot {
    session_id: String,
    path: String,
    epoch: u32,
    rtt_ms: Option<u64>,
    tx_packets: u64,
    tx_bytes: u64,
    rx_packets: u64,
    rx_bytes: u64,
    session_tx_bytes: u64,
    session_rx_bytes: u64,
    path_switches: u64,
    path_generation: u64,
    last_path_switch_reason: Option<meshvia_connect::connection::PathSwitchReason>,
    underlay: String,
    endpoint: String,
    wss_reconnects: u64,
    wss_error: Option<MeshError>,
    rekeys_completed: u64,
    rekey_pending: bool,
    rekey_failures: u64,
    last_rekey_error: Option<MeshError>,
    last_rekey_duration_ms: u64,
    last_rekey_completed_at_ms: u64,
    last_send_error: Option<MeshError>,
    last_epoch_rejections: u64,
    decrypt_failures: u64,
    replay_rejections: u64,
    nonce_gap_packets: u64,
    invalid_frames: u64,
    keepalives_sent: u64,
    keepalive_timeouts: u64,
    send_failures: u64,
    direct_probes: u64,
    direct_probe_sent: u64,
    direct_probe_acked: u64,
    direct_probe_unanswered: u64,
    direct_probe_send_failures: u64,
    direct_probe_rejected_acks: u64,
    last_direct_probe_targets: u64,
    last_direct_probe_at_ms: u64,
    direct_probe_ack_endpoint: Option<String>,
    direct_candidates: Vec<String>,
    path_checks_received: u64,
    path_checks_acked: u64,
    path_checks_rejected: u64,
    peer_reflexive_learned: u64,
    inbound_blocked: u64,
    relay_ticket: Option<meshvia_connect::relay_ticket::RelayTicketStatus>,
    health: String,
    packet_sequence: u32,
    transport: String,
    updated_at_ms: u64,
}

struct SessionTransport {
    session: Option<ConnectionSession>,
    core_peer: CoreDeviceId,
    network: NetworkId,
    mtu: usize,
    snapshot: Arc<Mutex<BridgeSnapshot>>,
    inbound_filter: Option<Arc<dyn InboundPacketFilter>>,
    pending_ping: Option<(u32, Instant, u64)>,
    last_ping_sent: Instant,
    /// Consecutive keepalives *we* sent without a matching Pong. Inbound IP
    /// traffic proves the peer is alive, not that our return path works: a
    /// one-way underlay failure still delivers the peer's frames to us while
    /// every frame we send is dropped. Resetting this on any inbound message
    /// hid that failure from both the health state and the path policy.
    consecutive_keepalive_timeouts: u32,
    /// Set when the timeout count first crosses `MAX_KEEPALIVE_TIMEOUTS`.
    /// The session stays alive through a bounded recovery window so a
    /// transient underlay outage does not destroy every SSH/TCP connection.
    keepalive_recovering_since: Option<Instant>,
    last_path_generation: u64,
    /// Last path generation that completed a bidirectional keepalive
    /// exchange. A generation change only means the path changed; until a
    /// Ping sent on the new generation is answered by a matching Pong, the
    /// path is "selected/validating", not healthy. This is what closes the
    /// window where a new but unreachable path was briefly reported healthy.
    validated_generation: u64,
    /// Outbound-pending interrupt for the core transport loop. The loop never
    /// cancels `recv_packet`; this notification is how a queued send makes a
    /// waiting receive return early.
    wake: Arc<Notify>,
    closed: bool,
}

impl SessionTransport {
    fn new(
        session: ConnectionSession,
        peer: SessionDeviceId,
        network: NetworkId,
        snapshot: Arc<Mutex<BridgeSnapshot>>,
        inbound_filter: Option<Arc<dyn InboundPacketFilter>>,
    ) -> Self {
        let core_peer = CoreDeviceId::from_bytes(*peer.as_bytes());
        let path_generation = session.status().path_generation;
        let mut transport = Self {
            session: Some(session),
            core_peer,
            network,
            mtu: MAX_IP_PACKET_PAYLOAD,
            snapshot,
            inbound_filter,
            pending_ping: None,
            last_ping_sent: Instant::now(),
            consecutive_keepalive_timeouts: 0,
            keepalive_recovering_since: None,
            last_path_generation: path_generation,
            validated_generation: path_generation,
            wake: Arc::new(Notify::new()),
            closed: false,
        };
        transport.refresh();
        transport
    }

    fn refresh(&mut self) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let status = session.status();
        if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
            for event in session.take_rekey_events() {
                eprintln!("bridge: rekey event {event:?}");
            }
        } else {
            let _ = session.take_rekey_events();
        }
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let wss_error = status.wss_error.is_some();
        snapshot.session_id = status.session_id.to_hex();
        snapshot.path = match status.path {
            PathKind::Direct => "direct",
            PathKind::Relayed => "relayed",
        }
        .to_owned();
        snapshot.epoch = status.epoch;
        snapshot.rtt_ms = status.rtt_ms;
        snapshot.session_tx_bytes = status.tx_bytes;
        snapshot.session_rx_bytes = status.rx_bytes;
        snapshot.path_switches = status.path_switches;
        snapshot.path_generation = status.path_generation;
        snapshot.last_path_switch_reason = status.last_path_switch_reason;
        snapshot.underlay = match status.underlay {
            meshvia_connect::connection::UnderlayKind::NativeUdp => "native_udp",
            meshvia_connect::connection::UnderlayKind::Wss => "wss",
        }
        .to_owned();
        snapshot.endpoint = status.endpoint;
        snapshot.wss_reconnects = status.wss_reconnects;
        snapshot.wss_error = status.wss_error;
        snapshot.rekeys_completed = status.rekeys_completed;
        snapshot.rekey_pending = status.rekey_pending;
        snapshot.rekey_failures = status.rekey_failures;
        snapshot.last_rekey_error = status.last_rekey_error;
        snapshot.last_rekey_duration_ms = status.last_rekey_duration_ms;
        snapshot.last_rekey_completed_at_ms = status.last_rekey_completed_at_ms;
        snapshot.last_send_error = status.last_send_error;
        snapshot.send_failures = status.send_failures;
        snapshot.direct_probes = status.direct_probes;
        snapshot.direct_probe_sent = status.direct_probe_sent;
        snapshot.direct_probe_acked = status.direct_probe_acked;
        snapshot.direct_probe_unanswered = status.direct_probe_unanswered;
        snapshot.direct_probe_send_failures = status.direct_probe_send_failures;
        snapshot.direct_probe_rejected_acks = status.direct_probe_rejected_acks;
        snapshot.last_direct_probe_targets = status.last_direct_probe_targets;
        snapshot.last_direct_probe_at_ms = status.last_direct_probe_at_ms;
        snapshot.direct_probe_ack_endpoint = status.direct_probe_ack_endpoint.clone();
        snapshot.direct_candidates = status.direct_candidates.clone();
        snapshot.path_checks_received = status.path_checks_received;
        snapshot.path_checks_acked = status.path_checks_acked;
        snapshot.path_checks_rejected = status.path_checks_rejected;
        snapshot.peer_reflexive_learned = status.peer_reflexive_learned;
        snapshot.last_epoch_rejections = status.last_epoch_rejections;
        snapshot.decrypt_failures = status.decrypt_failures;
        snapshot.replay_rejections = status.replay_rejections;
        snapshot.nonce_gap_packets = status.nonce_gap_packets;
        snapshot.invalid_frames = status.invalid_frames;
        snapshot.health = derive_health(
            status.relay_ticket.as_ref(),
            status.path,
            status.path_switch_pending,
            wss_error,
            self.keepalive_recovering_since.is_some(),
            self.validated_generation != status.path_generation,
            self.consecutive_keepalive_timeouts > 0,
        )
        .to_owned();
        snapshot.relay_ticket = status.relay_ticket;
        snapshot.updated_at_ms = now_ms();
    }

    /// Records a path generation change without granting health. A new path is
    /// selected, not validated: the old failure evidence and the recovering
    /// window stay in place until a Ping sent on this generation is answered
    /// by a matching Pong. An outstanding Ping from the old path is dropped so
    /// its timeout is never attributed to the new path.
    fn note_path_generation(&mut self, generation: u64, now: Instant) {
        if generation == self.last_path_generation {
            return;
        }
        self.last_path_generation = generation;
        self.pending_ping = None;
        self.last_ping_sent = now;
        // Deliberately do not reset `consecutive_keepalive_timeouts` or
        // `keepalive_recovering_since`, and do not advance
        // `validated_generation` here. Only `on_pong` can do that.
    }

    /// Applies a Pong only when it answers the outstanding Ping and that Ping
    /// was sent on the current path generation. Returns the measured RTT.
    fn on_pong(&mut self, sequence: u32) -> Option<u64> {
        let (nonce, sent, generation) = self.pending_ping?;
        if nonce != sequence {
            return None;
        }
        self.pending_ping = None;
        if generation != self.last_path_generation {
            // A late answer from a path that has already been replaced must
            // not validate the new path.
            return None;
        }
        self.validated_generation = generation;
        self.consecutive_keepalive_timeouts = 0;
        self.keepalive_recovering_since = None;
        Some(sent.elapsed().as_millis() as u64)
    }

    async fn maintain_keepalive(&mut self) -> Result<(), MeshError> {
        let Some(generation) = self
            .session
            .as_ref()
            .map(|session| session.status().path_generation)
        else {
            return Ok(());
        };
        let now = Instant::now();
        self.note_path_generation(generation, now);
        let Some(session) = self.session.as_mut() else {
            return Ok(());
        };
        if let Some((_nonce, sent, _generation)) = self.pending_ping {
            if now.duration_since(sent) >= KEEPALIVE_TIMEOUT {
                self.pending_ping = None;
                self.consecutive_keepalive_timeouts =
                    self.consecutive_keepalive_timeouts.saturating_add(1);
                {
                    let mut snapshot = self
                        .snapshot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    snapshot.keepalive_timeouts = snapshot.keepalive_timeouts.saturating_add(1);
                    snapshot.updated_at_ms = now_ms();
                }
                if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
                    let status = session.status();
                    eprintln!(
                        "bridge: keepalive timeout elapsed_ms={} epoch={} path={:?} underlay={:?} generation={} rekey_pending={} consecutive={}",
                        now.duration_since(sent).as_millis(),
                        status.epoch,
                        status.path,
                        status.underlay,
                        status.path_generation,
                        status.rekey_pending,
                        self.consecutive_keepalive_timeouts
                    );
                }
                if keepalive_exhausted(self.consecutive_keepalive_timeouts) {
                    let since = *self.keepalive_recovering_since.get_or_insert(now);
                    if keepalive_grace_expired(since, now, KEEPALIVE_RECOVERY_GRACE) {
                        return Err(MeshError::with_context(
                            ErrorCode::ConnectionTimeout,
                            "peer stopped answering keepalives for 60s; failing the stale session",
                        ));
                    }
                    // Keep the session/TUN alive and keep probing. A path
                    // switch or a matching Pong resets the counter.
                    session.report_keepalive_timeout().await?;
                    self.refresh();
                    return Ok(());
                }
                session.report_keepalive_timeout().await?;
            }
            return Ok(());
        }
        // Send a keepalive on a fixed cadence even while application traffic
        // is flowing. The previous "skip if anything arrived recently" rule
        // meant a one-way path never produced a Ping, so its return path was
        // never checked at all.
        if now.duration_since(self.last_ping_sent) < KEEPALIVE_INTERVAL {
            return Ok(());
        }
        let nonce = now_ms() as u32;
        if let Err(error) = session.send_inner(InnerMessage::ping(nonce)).await {
            if transient_send_error(&error) {
                self.pending_ping = None;
                session.report_keepalive_timeout().await?;
                self.refresh();
                return Ok(());
            }
            return Err(MeshError::with_context(
                error.code,
                format!("bridge keepalive failed: {}", error.code.name()),
            ));
        }
        self.pending_ping = Some((nonce, now, self.last_path_generation));
        self.last_ping_sent = now;
        {
            let mut snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            snapshot.keepalives_sent = snapshot.keepalives_sent.saturating_add(1);
            snapshot.updated_at_ms = now_ms();
        }
        self.refresh();
        Ok(())
    }
}

#[async_trait]
impl PacketTransport for SessionTransport {
    fn peer_device(&self) -> CoreDeviceId {
        self.core_peer
    }

    fn network_id(&self) -> NetworkId {
        self.network
    }

    fn mtu(&self) -> usize {
        self.mtu
    }

    fn recv_wake(&self) -> Option<Arc<Notify>> {
        Some(self.wake.clone())
    }

    async fn send_packet(&mut self, packet: &[u8]) -> Result<(), MeshError> {
        if packet.len() > self.mtu {
            return Err(MeshError::with_context(
                ErrorCode::PacketTooLong,
                format!("packet {} exceeds transport MTU {}", packet.len(), self.mtu),
            ));
        }
        let Some(session) = self.session.as_mut() else {
            return Err(MeshError::new(ErrorCode::PlatformClosed));
        };
        let sequence = {
            let mut snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            snapshot.packet_sequence = snapshot.packet_sequence.wrapping_add(1);
            snapshot.packet_sequence
        };
        if let Err(error) = session.send_ip_packet(sequence, packet.to_vec()).await {
            if transient_send_error(&error) {
                session.report_keepalive_timeout().await?;
                self.refresh();
                return Ok(());
            }
            return Err(error);
        }
        if let Some(filter) = &self.inbound_filter {
            if let Ok(parsed) = meshvia_core::packet::parse_packet(packet) {
                filter.note_outbound(&parsed);
            }
        }
        {
            let mut snapshot = self
                .snapshot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            snapshot.tx_packets = snapshot.tx_packets.saturating_add(1);
            snapshot.tx_bytes = snapshot.tx_bytes.saturating_add(packet.len() as u64);
            snapshot.updated_at_ms = now_ms();
        }
        self.refresh();
        Ok(())
    }

    async fn recv_packet(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, MeshError> {
        let deadline = Instant::now() + RECV_POLL;
        loop {
            self.maintain_keepalive().await?;
            let now = Instant::now();
            if now >= deadline {
                self.refresh();
                return Ok(None);
            }
            let remaining = deadline.saturating_duration_since(now);
            let message = match self.session.as_mut() {
                Some(session) => match session.recv_inner_with_wake(remaining, &self.wake).await {
                    Ok(message) => message,
                    Err(error) if error.code == ErrorCode::ConnectionTimeout => {
                        self.refresh();
                        return Ok(None);
                    }
                    Err(error) => return Err(error),
                },
                None => return Err(MeshError::new(ErrorCode::PlatformClosed)),
            };
            match message.kind {
                InnerKind::IpPacket => {
                    if let Some(filter) = &self.inbound_filter {
                        if let Ok(parsed) = meshvia_core::packet::parse_packet(&message.payload) {
                            if !filter.allow(&parsed) {
                                let mut snapshot = self
                                    .snapshot
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                snapshot.inbound_blocked =
                                    snapshot.inbound_blocked.saturating_add(1);
                                snapshot.updated_at_ms = now_ms();
                                continue;
                            }
                        }
                    }
                    if message.payload.len() > buffer.len() {
                        return Err(MeshError::with_context(
                            ErrorCode::PacketTooLong,
                            "received IP packet exceeds the supplied buffer",
                        ));
                    }
                    buffer[..message.payload.len()].copy_from_slice(&message.payload);
                    {
                        let mut snapshot = self
                            .snapshot
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        snapshot.rx_packets = snapshot.rx_packets.saturating_add(1);
                        snapshot.rx_bytes = snapshot
                            .rx_bytes
                            .saturating_add(message.payload.len() as u64);
                        snapshot.updated_at_ms = now_ms();
                    }
                    self.refresh();
                    return Ok(Some(message.payload.len()));
                }
                InnerKind::Ping => {
                    if let Some(session) = self.session.as_mut() {
                        session
                            .send_inner(InnerMessage::pong(message.sequence))
                            .await?;
                    }
                }
                InnerKind::Pong => {
                    if let Some(rtt) = self.on_pong(message.sequence) {
                        {
                            let mut snapshot = self
                                .snapshot
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            snapshot.rtt_ms = Some(rtt);
                            snapshot.updated_at_ms = now_ms();
                        }
                        self.refresh();
                    }
                }
                InnerKind::Ack => {}
                InnerKind::Close => return Err(MeshError::new(ErrorCode::PlatformClosed)),
                other => {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidFrame,
                        format!("unexpected inner message {other:?} on an IP bridge session"),
                    ));
                }
            }
        }
    }

    async fn close(&mut self) -> Result<(), MeshError> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        if let Some(session) = self.session.take() {
            session.close().await?;
        }
        Ok(())
    }
}

/// One immutable observation of a bridge. The desktop UI and the CLI harness
/// both consume this typed value; neither parses log text to decide health.
#[derive(Debug, Clone, Serialize)]
pub struct BridgeStatus {
    pub state: String,
    pub health: String,
    pub role: String,
    pub path: String,
    pub transport: String,
    pub underlay: String,
    pub endpoint: String,
    pub path_generation: u64,
    pub last_path_switch_reason: Option<meshvia_connect::connection::PathSwitchReason>,
    pub wss_reconnects: u64,
    pub wss_error: Option<MeshError>,
    pub identity: SessionDeviceId,
    pub fingerprint: String,
    pub peer: SessionDeviceId,
    pub network: NetworkId,
    pub session_id: String,
    pub tun: Option<String>,
    pub mtu: usize,
    pub local_addresses: Vec<IpAddr>,
    pub peer_addresses: Vec<IpAddr>,
    pub epoch: u32,
    pub rtt_ms: Option<u64>,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub path_switches: u64,
    pub rekeys_completed: u64,
    pub rekey_pending: bool,
    pub rekey_failures: u64,
    pub last_rekey_error: Option<MeshError>,
    pub last_rekey_duration_ms: u64,
    pub last_rekey_completed_at_ms: u64,
    pub last_send_error: Option<MeshError>,
    pub last_epoch_rejections: u64,
    pub decrypt_failures: u64,
    pub replay_rejections: u64,
    pub nonce_gap_packets: u64,
    pub invalid_frames: u64,
    pub keepalives_sent: u64,
    pub keepalive_timeouts: u64,
    pub send_failures: u64,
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
    pub inbound_blocked: u64,
    pub relay_ticket: Option<meshvia_connect::relay_ticket::RelayTicketStatus>,
    pub bridge_tx_packets: u64,
    pub bridge_tx_bytes: u64,
    pub bridge_rx_packets: u64,
    pub bridge_rx_bytes: u64,
    /// Last IP-packet sequence this bridge handed to the session. Together
    /// with the peer's receive counters it makes a lost test packet visible
    /// without logging payloads.
    pub packet_sequence: u32,
    pub runtime_state: RuntimeState,
    pub generation: u64,
    pub packets_in: u64,
    pub packets_out: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub packet_drops: u64,
    pub outbound_backpressure: u64,
    pub authorization: Option<AuthorizationStatus>,
    pub error: Option<MeshError>,
    pub updated_at_ms: u64,
}

/// Lifecycle events that are not the periodic status snapshot.
// A status-carrying event is large but short-lived; boxing it would add an
// allocation on every lifecycle event without reducing retained memory.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum BridgeEvent {
    BridgeStarted {
        role: String,
        generation: u64,
        tun: Option<String>,
        network: NetworkId,
        peer: SessionDeviceId,
        local_device: SessionDeviceId,
        local_addresses: Vec<IpAddr>,
        peer_addresses: Vec<IpAddr>,
        mtu: usize,
        underlay: String,
        authorization: AuthorizationStatus,
    },
    PacketObserved {
        evidence: serde_json::Value,
    },
    PacketDropped {
        error: MeshError,
        total_drops: u64,
    },
    RuntimeError {
        error: MeshError,
    },
    BridgeStopped {
        reason: String,
        tun: Option<String>,
        stop_error: Option<MeshError>,
    },
}

impl BridgeEvent {
    /// Stable JSON shape for the CLI harness. The desktop consumes the typed
    /// enum directly.
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::BridgeStarted {
                role,
                generation,
                tun,
                network,
                peer,
                local_device,
                local_addresses,
                peer_addresses,
                mtu,
                underlay,
                authorization,
            } => serde_json::json!({
                "ok": true,
                "event": "bridge_started",
                "role": role,
                "generation": generation,
                "tun": tun,
                "network": network,
                "peer": peer,
                "local_device": local_device,
                "local_addresses": local_addresses,
                "peer_addresses": peer_addresses,
                "mtu": mtu,
                "underlay": underlay,
                "authorization": authorization,
            }),
            Self::PacketObserved { evidence } => serde_json::json!({
                "ok": true,
                "event": "packet_observed",
                "evidence": evidence,
            }),
            Self::PacketDropped { error, total_drops } => serde_json::json!({
                "ok": true,
                "event": "packet_dropped",
                "error": error,
                "total_drops": total_drops,
            }),
            Self::RuntimeError { error } => serde_json::json!({
                "ok": false,
                "event": "runtime_error",
                "error": error,
            }),
            Self::BridgeStopped {
                reason,
                tun,
                stop_error,
            } => serde_json::json!({
                "ok": stop_error.is_none(),
                "event": "bridge_stopped",
                "reason": reason,
                "tun": tun,
                "stop_error": stop_error,
            }),
        }
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BridgeUpdate {
    Status(BridgeStatus),
    Event(BridgeEvent),
}

#[allow(clippy::too_many_arguments)]
pub async fn run_bridge(
    session: ConnectionSession,
    monitor: AuthorizationMonitor,
    host: Arc<dyn NetworkHost>,
    interface_name: InterfaceName,
    settings: BridgeSettings,
    network: NetworkId,
    peer: SessionDeviceId,
    local_device: SessionDeviceId,
    role: &str,
    updates: mpsc::UnboundedSender<BridgeUpdate>,
    shutdown: CancellationToken,
) -> Result<(), MeshError> {
    let policy = PacketPolicy::new(
        network,
        CoreDeviceId::from_bytes(*peer.as_bytes()),
        settings.local_addresses.clone(),
        settings.peer_addresses.clone(),
        settings.mtu,
    )?
    .with_forwarding_scope(settings.forwarding.clone())?;
    let policy = match &settings.dynamic_forwarding {
        Some(scope) => policy.with_dynamic_forwarding(scope.clone())?,
        None => policy,
    };
    let mut config = InstanceConfig::new(
        InstanceId::new("session-bridge").map_err(|error| {
            MeshError::with_context(ErrorCode::InvalidInstanceId, error.to_string())
        })?,
        network,
        Some(CoreDeviceId::from_bytes(*local_device.as_bytes())),
        "MeshVia Session IP Bridge",
    );
    config.addresses = settings.local_tun_addresses.clone();
    config.mtu = u16::try_from(settings.mtu).map_err(|_| {
        MeshError::with_context(ErrorCode::InvalidMtu, "bridge MTU does not fit a u16")
    })?;
    // macOS needs explicit host routes to the signed peer addresses; other
    // hosts either create the point-to-point peer route themselves (Linux) or
    // manage routes in their own service host.
    config.routes = if host.platform() == PlatformKind::MacOs {
        peer_host_routes(&settings.peer_addresses)
    } else {
        Vec::new()
    };
    config.split_tunnel = true;

    let snapshot = Arc::new(Mutex::new(BridgeSnapshot {
        transport: settings.underlay.clone(),
        updated_at_ms: now_ms(),
        ..BridgeSnapshot::default()
    }));
    let transport = Box::new(SessionTransport::new(
        session,
        peer,
        network,
        snapshot.clone(),
        settings.inbound_filter.clone(),
    ));
    let runtime = Arc::new(MeshRuntime::new(config)?);
    let mut events = runtime.subscribe();
    let event_updates = updates.clone();
    let event_task = tokio::spawn(async move {
        let mut observed = 0u8;
        let mut dropped = 0u8;
        while let Ok(event) = events.recv().await {
            match &event.kind {
                meshvia_types::RuntimeEventKind::PacketObserved { evidence } if observed < 8 => {
                    observed += 1;
                    let _ = event_updates.send(BridgeUpdate::Event(BridgeEvent::PacketObserved {
                        evidence: serde_json::to_value(evidence).unwrap_or_default(),
                    }));
                }
                meshvia_types::RuntimeEventKind::PacketDropped { error, total_drops }
                    if dropped < 8 =>
                {
                    dropped += 1;
                    let _ = event_updates.send(BridgeUpdate::Event(BridgeEvent::PacketDropped {
                        error: error.clone(),
                        total_drops: *total_drops,
                    }));
                }
                meshvia_types::RuntimeEventKind::ErrorRaised { error } => {
                    let _ = event_updates.send(BridgeUpdate::Event(BridgeEvent::RuntimeError {
                        error: error.clone(),
                    }));
                }
                _ => {}
            }
        }
    });

    let generation = runtime
        .start_with_transport(host.clone(), transport, policy)
        .await?;
    let ifname = interface_name();
    let initial_auth = monitor.check(Some(peer))?;
    let _ = updates.send(BridgeUpdate::Event(BridgeEvent::BridgeStarted {
        role: role.to_owned(),
        generation,
        tun: ifname.clone(),
        network,
        peer,
        local_device,
        local_addresses: settings.local_addresses.clone(),
        peer_addresses: settings.peer_addresses.clone(),
        mtu: settings.mtu,
        underlay: settings.underlay.clone(),
        authorization: initial_auth.clone(),
    }));
    send_status(
        &updates,
        "connected",
        role,
        local_device,
        peer,
        network,
        &settings,
        ifname.as_deref(),
        &runtime,
        &snapshot,
        Some(&initial_auth),
        None,
    );

    let mut ticker = tokio::time::interval(Duration::from_millis(500));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut shutdown_reason = "shutdown_requested";
    let result = loop {
        tokio::select! {
            _ = shutdown.cancelled() => {
                shutdown_reason = "shutdown_requested";
                break Ok(());
            }
            _ = ticker.tick() => {
                match monitor.check(Some(peer)) {
                    Ok(status) => {
                        if runtime.state() != RuntimeState::Running {
                            let mut error = runtime
                                .snapshot()
                                .last_error
                                .unwrap_or_else(|| MeshError::new(ErrorCode::NotRunning));
                            // A peer that fails closed on an expired lease sends
                            // Close before our own lease expires (clock skew or
                            // scheduling can make the difference a few hundred
                            // milliseconds). If our controller is already
                            // unreachable, wait for our own authorization
                            // verdict instead of reporting the transport close
                            // (3013) as the terminal reason.
                            if error.code == ErrorCode::PlatformClosed
                                && status
                                    .last_error
                                    .as_ref()
                                    .map(|failure| failure.code == ErrorCode::ControllerUnavailable)
                                    .unwrap_or(false)
                            {
                                let deadline = Instant::now()
                                    + Duration::from_millis(status.lease_remaining_ms + 1_500);
                                loop {
                                    match monitor.check(Some(peer)) {
                                        Err(authorization) => {
                                            error = authorization;
                                            break;
                                        }
                                        Ok(_) if Instant::now() >= deadline => break,
                                        Ok(_) => {
                                            tokio::time::sleep(Duration::from_millis(100)).await
                                        }
                                    }
                                }
                            }
                            send_status(
                                &updates, "failed", role, local_device, peer, network,
                                &settings, ifname.as_deref(), &runtime, &snapshot,
                                Some(&status), Some(&error),
                            );
                            break Err(error);
                        }
                        send_status(
                            &updates, "connected", role, local_device, peer, network,
                            &settings, ifname.as_deref(), &runtime, &snapshot,
                            Some(&status), None,
                        );
                    }
                    Err(error) => {
                        let _ = runtime.stop().await;
                        send_status(
                            &updates, "failed", role, local_device, peer, network,
                            &settings, ifname.as_deref(), &runtime, &snapshot,
                            None, Some(&error),
                        );
                        break Err(error);
                    }
                }
            }
        }
    };

    let stop_result = runtime.stop().await;
    monitor.stop();
    let final_auth = monitor.check(Some(peer)).ok();
    let state = if result.is_err() || stop_result.is_err() {
        "failed"
    } else {
        "disconnected"
    };
    let error = result
        .as_ref()
        .err()
        .cloned()
        .or_else(|| stop_result.as_ref().err().cloned());
    send_status(
        &updates,
        state,
        role,
        local_device,
        peer,
        network,
        &settings,
        ifname.as_deref(),
        &runtime,
        &snapshot,
        final_auth.as_ref(),
        error.as_ref(),
    );
    event_task.abort();
    let _ = updates.send(BridgeUpdate::Event(BridgeEvent::BridgeStopped {
        reason: shutdown_reason.to_owned(),
        tun: ifname,
        stop_error: stop_result.as_ref().err().cloned(),
    }));
    result?;
    stop_result?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn derive_health(
    relay: Option<&meshvia_connect::relay_ticket::RelayTicketStatus>,
    path: PathKind,
    path_switch_pending: bool,
    wss_error: bool,
    keepalive_recovering: bool,
    path_validating: bool,
    keepalive_unanswered: bool,
) -> &'static str {
    use meshvia_connect::relay_ticket::RelayTicketState;
    if keepalive_recovering {
        return "keepalive_recovering";
    }
    if let Some(relay) = relay {
        if matches!(
            relay.state,
            RelayTicketState::Expired | RelayTicketState::Failed
        ) {
            return if path == PathKind::Relayed {
                "relay_authorization_expired"
            } else {
                "degraded"
            };
        }
        if matches!(
            relay.state,
            RelayTicketState::Renewing
                | RelayTicketState::RenewalDue
                | RelayTicketState::NewTicketAccepted
                | RelayTicketState::RelayRegistrationUpdated
        ) {
            return "relay_authorization_renewing";
        }
    }
    if path_switch_pending || wss_error {
        return "reconnecting";
    }
    if path_validating || keepalive_unanswered {
        // The path is selected (and, after a switch, authenticated by the
        // handshake) but no keepalive on this generation has completed the
        // round trip, or the latest keepalive is unanswered. It is not
        // "connected healthy" yet. This also closes the window where a failed
        // path-switch attempt stopped being "reconnecting" before the
        // consecutive-timeout threshold was reached.
        return "path_validating";
    }
    "connected_healthy"
}

#[allow(clippy::too_many_arguments)]
fn send_status(
    updates: &mpsc::UnboundedSender<BridgeUpdate>,
    state: &str,
    role: &str,
    local_device: SessionDeviceId,
    peer: SessionDeviceId,
    network: NetworkId,
    settings: &BridgeSettings,
    ifname: Option<&str>,
    runtime: &MeshRuntime,
    snapshot: &Arc<Mutex<BridgeSnapshot>>,
    authorization: Option<&AuthorizationStatus>,
    error: Option<&MeshError>,
) {
    let bridge = snapshot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let runtime_snapshot = runtime.snapshot();
    let metrics = runtime_snapshot.metrics;
    // A relay session whose authorization expired cannot carry data. The
    // operator-facing state must not claim a healthy connection in that case;
    // direct data can still be healthy while the relay fallback is gone.
    let state = if state == "connected"
        && matches!(
            bridge.health.as_str(),
            "relay_authorization_expired" | "degraded"
        ) {
        "degraded"
    } else {
        state
    };
    let _ = updates.send(BridgeUpdate::Status(BridgeStatus {
        state: state.to_owned(),
        health: bridge.health,
        role: role.to_owned(),
        path: bridge.path,
        transport: bridge.transport,
        underlay: bridge.underlay,
        endpoint: bridge.endpoint,
        path_generation: bridge.path_generation,
        last_path_switch_reason: bridge.last_path_switch_reason,
        wss_reconnects: bridge.wss_reconnects,
        wss_error: bridge.wss_error,
        identity: local_device,
        fingerprint: local_device.fingerprint(),
        peer,
        network,
        session_id: bridge.session_id,
        tun: ifname.map(str::to_owned),
        mtu: settings.mtu,
        local_addresses: settings.local_addresses.clone(),
        peer_addresses: settings.peer_addresses.clone(),
        epoch: bridge.epoch,
        rtt_ms: bridge.rtt_ms,
        tx_bytes: bridge.session_tx_bytes,
        rx_bytes: bridge.session_rx_bytes,
        path_switches: bridge.path_switches,
        rekeys_completed: bridge.rekeys_completed,
        rekey_pending: bridge.rekey_pending,
        rekey_failures: bridge.rekey_failures,
        last_rekey_error: bridge.last_rekey_error,
        last_rekey_duration_ms: bridge.last_rekey_duration_ms,
        last_rekey_completed_at_ms: bridge.last_rekey_completed_at_ms,
        last_send_error: bridge.last_send_error,
        last_epoch_rejections: bridge.last_epoch_rejections,
        decrypt_failures: bridge.decrypt_failures,
        replay_rejections: bridge.replay_rejections,
        nonce_gap_packets: bridge.nonce_gap_packets,
        invalid_frames: bridge.invalid_frames,
        keepalives_sent: bridge.keepalives_sent,
        keepalive_timeouts: bridge.keepalive_timeouts,
        send_failures: bridge.send_failures,
        direct_probes: bridge.direct_probes,
        direct_probe_sent: bridge.direct_probe_sent,
        direct_probe_acked: bridge.direct_probe_acked,
        direct_probe_unanswered: bridge.direct_probe_unanswered,
        direct_probe_send_failures: bridge.direct_probe_send_failures,
        direct_probe_rejected_acks: bridge.direct_probe_rejected_acks,
        last_direct_probe_targets: bridge.last_direct_probe_targets,
        last_direct_probe_at_ms: bridge.last_direct_probe_at_ms,
        direct_probe_ack_endpoint: bridge.direct_probe_ack_endpoint,
        direct_candidates: bridge.direct_candidates,
        path_checks_received: bridge.path_checks_received,
        path_checks_acked: bridge.path_checks_acked,
        path_checks_rejected: bridge.path_checks_rejected,
        peer_reflexive_learned: bridge.peer_reflexive_learned,
        inbound_blocked: bridge.inbound_blocked,
        relay_ticket: bridge.relay_ticket,
        bridge_tx_packets: bridge.tx_packets,
        bridge_tx_bytes: bridge.tx_bytes,
        bridge_rx_packets: bridge.rx_packets,
        bridge_rx_bytes: bridge.rx_bytes,
        packet_sequence: bridge.packet_sequence,
        runtime_state: runtime_snapshot.state,
        generation: runtime_snapshot.generation,
        packets_in: metrics.packets_in,
        packets_out: metrics.packets_out,
        bytes_in: metrics.bytes_in,
        bytes_out: metrics.bytes_out,
        packet_drops: metrics.packet_drops,
        outbound_backpressure: metrics.outbound_backpressure,
        authorization: authorization.cloned(),
        error: error.cloned(),
        updated_at_ms: now_ms(),
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_connect::candidates::Candidate;
    use meshvia_connect::connection::{
        bind_udp, establish, ConnectionConfig, ConnectionSession, Role,
    };
    use meshvia_connect::identity::DeviceIdentity;
    use meshvia_connect::wire::{random_token_hex, SessionId};

    async fn session_pair() -> (
        ConnectionSession,
        ConnectionSession,
        SessionDeviceId,
        NetworkId,
    ) {
        let identity_a = Arc::new(DeviceIdentity::generate());
        let identity_b = Arc::new(DeviceIdentity::generate());
        let record_a = identity_a.record("Node A");
        let record_b = identity_b.record("Node B");
        let peer_b = identity_b.device_id();
        let network = NetworkId::from_bytes([88; 16]);
        let session_id = SessionId::random();
        let token = random_token_hex();

        let (socket_a, candidates_a) = bind_udp().await.unwrap();
        let (socket_b, candidates_b) = bind_udp().await.unwrap();

        let mut initiator = ConnectionConfig::new(
            Role::Initiator,
            identity_a,
            record_b,
            network,
            session_id,
            token.clone(),
            socket_a,
        );
        initiator.peer_candidates = candidates_b;
        initiator.direct_timeout = Duration::from_secs(4);

        let mut responder = ConnectionConfig::new(
            Role::Responder,
            identity_b,
            record_a,
            network,
            session_id,
            token,
            socket_b,
        );
        responder.peer_candidates = candidates_a;
        responder.overall_timeout = Duration::from_secs(8);

        let responder_task = tokio::spawn(async move { establish(responder).await });
        let a = establish(initiator).await.expect("initiator establish");
        let b = responder_task.await.unwrap().expect("responder establish");
        (a, b, peer_b, network)
    }

    /// One-way health: inbound IP traffic must not erase the fact that our
    /// own keepalive return path is unanswered. The bridge uses this counter
    /// for both `keepalive_recovering` health and the fail-closed grace.
    #[tokio::test]
    async fn inbound_ip_traffic_does_not_clear_unanswered_keepalives() {
        let (a, mut b, peer_b, network) = session_pair().await;
        let snapshot = Arc::new(Mutex::new(BridgeSnapshot::default()));
        let mut transport = SessionTransport::new(a, peer_b, network, snapshot.clone(), None);
        transport.consecutive_keepalive_timeouts = MAX_KEEPALIVE_TIMEOUTS;
        transport.keepalive_recovering_since = Some(Instant::now());

        b.send_ip_packet(1, vec![0x45; 64]).await.unwrap();
        let mut buffer = [0u8; 2048];
        let received = transport.recv_packet(&mut buffer).await.unwrap();
        assert_eq!(received, Some(64));
        assert_eq!(
            transport.consecutive_keepalive_timeouts, MAX_KEEPALIVE_TIMEOUTS,
            "inbound data is not proof that our return path works"
        );
        assert!(transport.keepalive_recovering_since.is_some());
    }

    /// Keepalives must be sent on a fixed cadence even while the peer's data
    /// is arriving, otherwise a one-way path is never probed from this side.
    #[tokio::test]
    async fn keepalives_are_sent_while_inbound_traffic_flows() {
        let (a, mut b, peer_b, network) = session_pair().await;
        let snapshot = Arc::new(Mutex::new(BridgeSnapshot::default()));
        let mut transport = SessionTransport::new(a, peer_b, network, snapshot.clone(), None);

        b.send_ip_packet(1, vec![0x45; 64]).await.unwrap();
        let mut buffer = [0u8; 2048];
        assert_eq!(transport.recv_packet(&mut buffer).await.unwrap(), Some(64));

        let before = snapshot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keepalives_sent;
        transport.last_ping_sent = Instant::now() - Duration::from_secs(2);
        transport.maintain_keepalive().await.unwrap();
        let after = snapshot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keepalives_sent;
        assert!(
            after > before,
            "the bridge must probe its return path while receiving data"
        );
    }

    /// Only a Pong that answers the Ping currently outstanding may clear the
    /// failure run. A late or duplicated Pong from an older probe must not
    /// make a one-way path look healthy.
    #[tokio::test]
    async fn only_a_matching_pong_clears_unanswered_keepalives() {
        let (a, mut b, peer_b, network) = session_pair().await;
        let snapshot = Arc::new(Mutex::new(BridgeSnapshot::default()));
        let mut transport = SessionTransport::new(a, peer_b, network, snapshot, None);
        transport.consecutive_keepalive_timeouts = MAX_KEEPALIVE_TIMEOUTS;
        transport.keepalive_recovering_since = Some(Instant::now());
        let generation = transport.last_path_generation;
        transport.pending_ping = Some((0x1234, Instant::now(), generation));
        transport.last_ping_sent = Instant::now();
        let mut buffer = [0u8; 2048];

        b.send_inner(InnerMessage::pong(0x9999)).await.unwrap();
        assert_eq!(transport.recv_packet(&mut buffer).await.unwrap(), None);
        assert_eq!(
            transport.consecutive_keepalive_timeouts, MAX_KEEPALIVE_TIMEOUTS,
            "a Pong for another probe must not clear the failure run"
        );

        b.send_inner(InnerMessage::pong(0x1234)).await.unwrap();
        assert_eq!(transport.recv_packet(&mut buffer).await.unwrap(), None);
        assert_eq!(transport.consecutive_keepalive_timeouts, 0);
        assert!(transport.pending_ping.is_none());
        assert_eq!(transport.validated_generation, generation);

        // A duplicate of the already-answered Pong must not clear a new run.
        transport.consecutive_keepalive_timeouts = MAX_KEEPALIVE_TIMEOUTS;
        b.send_inner(InnerMessage::pong(0x1234)).await.unwrap();
        assert_eq!(transport.recv_packet(&mut buffer).await.unwrap(), None);
        assert_eq!(
            transport.consecutive_keepalive_timeouts, MAX_KEEPALIVE_TIMEOUTS,
            "a duplicate Pong must not answer a probe that was never sent"
        );
    }

    /// A path generation change means "a different path was selected", not
    /// "the path works". It must not clear the recovering state, reset the
    /// unanswered-keepalive run, or advance the validated generation. Only a
    /// Pong that answers a Ping sent on the new generation may do that.
    #[tokio::test]
    async fn a_path_generation_change_does_not_grant_health() {
        let (a, _b, peer_b, network) = session_pair().await;
        let snapshot = Arc::new(Mutex::new(BridgeSnapshot::default()));
        let mut transport = SessionTransport::new(a, peer_b, network, snapshot, None);
        transport.consecutive_keepalive_timeouts = MAX_KEEPALIVE_TIMEOUTS;
        transport.keepalive_recovering_since = Some(Instant::now());
        let validated = transport.validated_generation;
        assert_eq!(validated, transport.last_path_generation);

        transport.note_path_generation(validated + 1, Instant::now());
        assert_eq!(
            transport.consecutive_keepalive_timeouts, MAX_KEEPALIVE_TIMEOUTS,
            "a new generation must not erase the failure run"
        );
        assert!(
            transport.keepalive_recovering_since.is_some(),
            "a new generation must not end the recovering window"
        );
        assert_eq!(
            transport.validated_generation, validated,
            "selection is not validation"
        );
        assert_eq!(
            derive_health(None, PathKind::Direct, false, false, true, true, false),
            "keepalive_recovering"
        );
        assert_eq!(
            derive_health(None, PathKind::Direct, false, false, false, true, false),
            "path_validating"
        );
        assert_eq!(
            derive_health(None, PathKind::Direct, false, false, false, false, true),
            "path_validating",
            "an unanswered keepalive must never be reported as healthy"
        );

        // A late Pong from the old generation is rejected.
        transport.pending_ping = Some((7, Instant::now(), validated));
        assert_eq!(transport.on_pong(7), None);
        assert!(transport.pending_ping.is_none());
        assert_eq!(transport.validated_generation, validated);

        // A Pong for a Ping sent on the new generation validates only then.
        transport.pending_ping = Some((8, Instant::now(), validated + 1));
        assert!(transport.on_pong(8).is_some());
        assert_eq!(transport.validated_generation, validated + 1);
        assert_eq!(transport.consecutive_keepalive_timeouts, 0);
        assert!(transport.keepalive_recovering_since.is_none());
        assert_eq!(
            derive_health(None, PathKind::Direct, false, false, false, false, false),
            "connected_healthy"
        );
    }

    fn settings() -> BridgeSettings {
        BridgeSettings {
            local_addresses: vec![
                "10.213.77.1".parse().unwrap(),
                "fd7d:213:77::1".parse().unwrap(),
            ],
            local_tun_addresses: vec![
                TunAddress {
                    address: "10.213.77.1".parse().unwrap(),
                    prefix_len: 24,
                },
                TunAddress {
                    address: "fd7d:213:77::1".parse().unwrap(),
                    prefix_len: 64,
                },
            ],
            peer_addresses: vec![
                "10.213.77.2".parse().unwrap(),
                "fd7d:213:77::2".parse().unwrap(),
            ],
            mtu: 1280,
            underlay: "native_udp".to_owned(),
            inbound_filter: None,
            forwarding: meshvia_core::ForwardingScope::default(),
            dynamic_forwarding: None,
        }
    }

    fn candidate(address: &str) -> Candidate {
        Candidate::host(address.parse().unwrap(), "test", 10)
    }

    #[test]
    fn keepalive_watchdog_enters_recovery_after_the_configured_run() {
        assert!(!keepalive_exhausted(0));
        assert!(!keepalive_exhausted(MAX_KEEPALIVE_TIMEOUTS - 1));
        assert!(keepalive_exhausted(MAX_KEEPALIVE_TIMEOUTS));
        assert!(keepalive_exhausted(MAX_KEEPALIVE_TIMEOUTS + 1));
    }

    #[test]
    fn keepalive_recovery_grace_is_bounded() {
        let now = Instant::now();
        assert!(!keepalive_grace_expired(
            now,
            now + Duration::from_secs(59),
            KEEPALIVE_RECOVERY_GRACE
        ));
        assert!(keepalive_grace_expired(
            now,
            now + Duration::from_secs(60),
            KEEPALIVE_RECOVERY_GRACE
        ));
        assert!(keepalive_grace_expired(
            now,
            now + Duration::from_secs(61),
            KEEPALIVE_RECOVERY_GRACE
        ));
    }

    #[test]
    fn macos_peer_routes_are_host_routes_for_each_signed_address() {
        let routes = peer_host_routes(&[
            "10.213.77.251".parse().unwrap(),
            "fd7d:213:77::2".parse().unwrap(),
        ]);
        assert_eq!(routes.len(), 2);
        assert_eq!(routes[0].destination.to_string(), "10.213.77.251");
        assert_eq!(routes[0].prefix_len, 32);
        assert_eq!(routes[1].destination.to_string(), "fd7d:213:77::2");
        assert_eq!(routes[1].prefix_len, 128);
    }

    #[test]
    fn overlay_addresses_are_removed_from_underlay_candidates() {
        let filtered = filter_underlay_candidates(
            &settings(),
            vec![
                candidate("192.168.213.1:5000"),
                candidate("10.213.77.1:5000"),
                candidate("10.213.77.2:5000"),
                candidate("10.213.77.200:5000"),
                candidate("[fd7d:213:77::2]:5000"),
                candidate("198.51.100.7:5000"),
            ],
        );
        let addresses: Vec<String> = filtered
            .iter()
            .map(|candidate| candidate.address.to_string())
            .collect();
        assert_eq!(addresses, vec!["192.168.213.1:5000", "198.51.100.7:5000"]);
    }

    #[test]
    fn loopback_link_local_and_multicast_candidates_are_never_probed() {
        let filtered = filter_underlay_candidates(
            &settings(),
            vec![
                candidate("127.0.0.1:5000"),
                candidate("169.254.183.114:5000"),
                candidate("224.0.0.1:5000"),
                candidate("[::1]:5000"),
                candidate("[fe80::1]:5000"),
                candidate("192.168.213.1:5000"),
            ],
        );
        let addresses: Vec<String> = filtered
            .iter()
            .map(|candidate| candidate.address.to_string())
            .collect();
        assert_eq!(addresses, vec!["192.168.213.1:5000"]);
    }

    #[test]
    fn exact_peer_address_is_filtered_even_with_a_foreign_prefix() {
        let mut settings = settings();
        settings.peer_addresses = vec!["203.0.113.9".parse().unwrap()];
        let filtered = filter_underlay_candidates(
            &settings,
            vec![
                candidate("203.0.113.9:4000"),
                candidate("192.168.213.2:4000"),
            ],
        );
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].address.to_string(), "192.168.213.2:4000");
    }
}
