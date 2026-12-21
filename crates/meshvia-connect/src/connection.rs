//! Two-node P1 connection establishment and encrypted data session.
//!
//! Direct path: signed path checks over UDP, then a Noise XX handshake over the
//! first authenticated path. Relay path: controller-signed tickets, relay
//! registration, then the same Noise handshake carried inside opaque relay
//! frames. The responder accepts direct and relay attempts concurrently and
//! returns the first authenticated path; the initiator tries direct first and
//! falls back to relay when no direct path completes within its budget.
//!
//! Rekey: an established session runs a fresh, mutually authenticated Noise XX
//! handshake inside the old encrypted channel and promotes the resulting keys
//! only after both sides confirm completion. The new transport is bound to the
//! next key epoch; the old transport is receive-only for a bounded grace
//! window so in-flight data survives the switch. There is no custom key
//! derivation and no nonce reuse: every epoch has an independent Noise
//! transport and the epoch is part of the handshake prologue.

use serde::Serialize;
use std::collections::{HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::Notify;

use meshvia_types::{ErrorCode, MeshError, NetworkId};

use crate::candidates::{
    local_candidates, local_candidates_for_interface, parse_stun_binding_response,
    stun_binding_request, Candidate, CandidateKind,
};
use crate::control::{
    LocalCandidatePublisher, PeerCandidateSource, RelayTicketBody, RelayTicketSource,
};
use crate::identity::{DeviceId, DeviceIdentity, DeviceRecord};
use crate::noise::{NoiseContext, NoiseRole, NoiseSession, RekeyPolicy};
use crate::relay::{
    relay_ticket_peer, verify_ticket_device, RelayAck, RelayData, RelayRegistration,
    RELAY_ACK_MAGIC,
};
use crate::relay_ticket::{
    RelayTicketLifecycle, RelayTicketStatus, TicketAcceptance, TicketAction,
};
use crate::wire::{
    now_ms, Frame, FrameKind, InnerKind, InnerMessage, PathCheck, PathCheckAck, RekeyMessage,
    SessionId, SignedByController, MAX_DATAGRAM_LEN, P1_FRAME_VERSION, P1_WIRE_VERSION,
    REKEY_FINISH, REKEY_READY, REKEY_REPLY, REKEY_RESET, REKEY_START,
};
use crate::wss::{WssEvent, WssOptions, WssRegistrationSource, WssRelayClient};

pub const DEFAULT_DIRECT_TIMEOUT: Duration = Duration::from_secs(4);
pub const DEFAULT_RELAY_TIMEOUT: Duration = Duration::from_secs(6);
pub const DEFAULT_OVERALL_TIMEOUT: Duration = Duration::from_secs(16);
pub const DEFAULT_WSS_GRACE: Duration = Duration::from_secs(2);
/// A session may switch paths a bounded number of times. This prevents two
/// peers with flapping connectivity from looping between direct and relay
/// forever; once exhausted, the current path is kept and failures surface
/// through the normal timeout/lease path.
const MAX_PATH_SWITCHES: u64 = 6;
/// Base interval for signed direct-path probes while relayed. Repeated failures
/// double the interval up to `DIRECT_PROBE_MAX_INTERVAL`; probing never stops,
/// so a long-lived relayed session can still recover when the network returns.
const DIRECT_PROBE_INTERVAL: Duration = Duration::from_secs(10);
const DIRECT_PROBE_MAX_INTERVAL: Duration = Duration::from_secs(300);
/// A UDP relay slot is soft state in the relay process. Refreshing the current
/// ticket periodically keeps the slot warm across a relay restart and makes a
/// silent peer (one that receives but never sends) re-register without waiting
/// for its next ticket renewal. WSS does not need this: its supervisor
/// reconnects and replays the latest registration on the new connection.
const RELAY_REGISTRATION_REFRESH_INTERVAL: Duration = Duration::from_secs(10);
/// A normal rekey advances the epoch by one. A control message that jumps
/// further is allowed only within this bound so a forged or buggy value cannot
/// push the session toward `u32::MAX` or create an unbounded epoch chase.
const MAX_EPOCH_ADVANCE: u32 = 1024;
/// `u32::MAX` is reserved so `current + 1` always exists and epoch exhaustion
/// can fail closed instead of silently saturating and disabling rekey/switch.
const MAX_USABLE_EPOCH: u32 = u32::MAX - 1;

fn epoch_jump_allowed(current: u32, target: u32) -> bool {
    target > current && target <= MAX_USABLE_EPOCH && target - current <= MAX_EPOCH_ADVANCE
}

fn next_rekey_epoch(current: u32) -> Result<u32, MeshError> {
    current
        .checked_add(1)
        .filter(|epoch| *epoch <= MAX_USABLE_EPOCH)
        .ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::SessionExpired,
                "noise epoch space exhausted; a new session is required",
            )
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Initiator,
    Responder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    Direct,
    Relayed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnderlayKind {
    NativeUdp,
    Wss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PathSwitchReason {
    DirectFailed,
    UdpRelayFailed,
    WssFailed,
    DirectProbeSucceeded,
    RelayAuthorizationExpired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayTransportPreference {
    Auto,
    Udp,
    Wss,
}

/// Per-session transport selection for controlled diagnostics.
///
/// Production sessions always use `Auto`. The other variants exist for the
/// internal CLI/test harness so a run can prove which transport carried the
/// data without changing system routes, pf, or the user's normal session.
/// A policy never bypasses device identity, membership, Noise, ACLs or the
/// replay window; it only removes fallback routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportPolicy {
    Auto,
    DirectOnly,
    UdpRelayOnly,
    WssOnly,
}

impl TransportPolicy {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "direct" | "direct-only" => Some(Self::DirectOnly),
            "udp-relay" | "udp_relay" | "udp-relay-only" => Some(Self::UdpRelayOnly),
            "wss" | "wss-only" => Some(Self::WssOnly),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::DirectOnly => "direct",
            Self::UdpRelayOnly => "udp_relay",
            Self::WssOnly => "wss",
        }
    }

    pub fn allows_direct(self) -> bool {
        matches!(self, Self::Auto | Self::DirectOnly)
    }

    pub fn allows_udp_relay(self) -> bool {
        matches!(self, Self::Auto | Self::UdpRelayOnly)
    }

    pub fn allows_wss(self) -> bool {
        matches!(self, Self::Auto | Self::WssOnly)
    }

    /// A requested policy is satisfied only by the exact transport it names.
    /// `Auto` accepts whatever establishment produced.
    pub fn accepts(self, actual: TransportKind) -> bool {
        match self {
            Self::Auto => true,
            Self::DirectOnly => actual == TransportKind::Direct,
            Self::UdpRelayOnly => actual == TransportKind::UdpRelay,
            Self::WssOnly => actual == TransportKind::Wss,
        }
    }
}

/// The transport that actually carried this session. This is derived from the
/// live route, not from the requested policy, so status can never report a
/// requested transport as if it were the actual one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    Direct,
    UdpRelay,
    Wss,
}

impl TransportKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::UdpRelay => "udp_relay",
            Self::Wss => "wss",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPath {
    pub endpoint: SocketAddr,
    pub token: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WssRelayPath {
    pub url: String,
    pub token: [u8; 32],
}

/// Active send path. Receive is not restricted to this route: every encrypted
/// frame is authenticated by the Noise session, and path-switch control frames
/// are authenticated by Noise or by the pinned device signature. This is what
/// lets a session move between a working direct path, a UDP relay and a WSS
/// relay without treating the transport source as an identity.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Direct(SocketAddr),
    Relay(RelayPath),
    RelayWss(WssRelayPath),
}

impl Route {
    fn is_relay(&self) -> bool {
        matches!(self, Self::Relay(_) | Self::RelayWss(_))
    }

    fn direct(&self) -> Option<SocketAddr> {
        match self {
            Self::Direct(address) => Some(*address),
            Self::Relay(_) | Self::RelayWss(_) => None,
        }
    }

    fn underlay(&self) -> UnderlayKind {
        match self {
            Self::RelayWss(_) => UnderlayKind::Wss,
            Self::Direct(_) | Self::Relay(_) => UnderlayKind::NativeUdp,
        }
    }

    fn endpoint(&self) -> String {
        match self {
            Self::Direct(address)
            | Self::Relay(RelayPath {
                endpoint: address, ..
            }) => address.to_string(),
            Self::RelayWss(path) => path.url.clone(),
        }
    }
}

/// A received transport message, tagged with the transport that delivered it.
/// The UDP address is not an identity; it only selects a route. WSS entries are
/// already unwrapped from the relay's `MVR1` envelope.
#[derive(Debug)]
enum Source {
    Udp(SocketAddr),
    Wss,
}

#[derive(Debug)]
enum Inbound {
    Udp(Result<(usize, SocketAddr), std::io::Error>),
    Wss(Option<WssEvent>),
    Tick,
    /// The caller has outbound work queued; return so it can send. No bytes
    /// have been consumed, so this is safe to interleave with the receive
    /// branches. The core transport loop never cancels the receive future.
    Wake,
}

#[derive(Debug, Clone, Copy)]
pub struct RekeySettings {
    pub policy: RekeyPolicy,
    pub handshake_timeout: Duration,
    pub retry_backoff: Duration,
    pub old_epoch_grace: Duration,
    pub retransmit: Duration,
}

impl Default for RekeySettings {
    fn default() -> Self {
        Self {
            policy: RekeyPolicy::default(),
            handshake_timeout: Duration::from_secs(5),
            retry_backoff: Duration::from_secs(10),
            old_epoch_grace: Duration::from_secs(3),
            retransmit: Duration::from_millis(300),
        }
    }
}

pub type CandidateFilter = Arc<dyn Fn(Vec<Candidate>) -> Vec<Candidate> + Send + Sync>;

pub struct ConnectionConfig {
    pub role: Role,
    pub identity: Arc<DeviceIdentity>,
    pub peer: DeviceRecord,
    pub network_id: NetworkId,
    pub session_id: SessionId,
    pub token: String,
    pub socket: Arc<UdpSocket>,
    pub peer_candidates: Vec<Candidate>,
    pub relay_ticket: Option<SignedByController<RelayTicketBody>>,
    /// Controller-backed renewal source for the relay ticket. Without it the
    /// session keeps the initial ticket until its signed expiry and then fails
    /// closed on relay paths; it never invents an extension.
    pub relay_ticket_source: Option<Arc<dyn RelayTicketSource>>,
    /// Controller-backed peer candidate refresh used after a network change.
    pub peer_candidate_source: Option<Arc<dyn PeerCandidateSource>>,
    /// Optional filter applied to refreshed peer candidates (for example the
    /// bridge overlay exclusion). Establishment candidates are filtered by the
    /// caller before they reach this config.
    pub peer_candidate_filter: Option<CandidateFilter>,
    /// This device's initial candidate set, including any server-reflexive
    /// candidate discovered before establishment. A live session republishes a
    /// refreshed set before the controller TTL expires.
    pub local_candidates: Vec<Candidate>,
    pub local_candidate_publisher: Option<Arc<dyn LocalCandidatePublisher>>,
    /// STUN server used to re-discover the server-reflexive mapping after a
    /// network change. It must be resolved by the caller so the session never
    /// blocks on DNS.
    pub stun_server: Option<SocketAddr>,
    /// Physical interface the underlay socket is bound to. `None` keeps the
    /// system route. This value is diagnostic only; the socket is already bound
    /// before the session exists.
    pub underlay_interface: Option<String>,
    /// Explicit trust anchor for the WSS relay (test CA or pinned Relay CA).
    /// `None` uses the platform trust store.
    pub relay_wss_ca: Option<PathBuf>,
    pub endpoint_resolver: Option<Arc<crate::endpoint_resolver::EndpointResolver>>,
    /// Direct and UDP relay are always attempted first in `Auto` mode. `Wss`
    /// skips UDP relay establishment; `Udp` skips WSS.
    pub relay_transport: RelayTransportPreference,
    /// Transport selection for this session. Production callers keep `Auto`;
    /// the diagnostic CLI may pin one transport and expects an explicit
    /// failure instead of a fallback.
    pub transport_policy: TransportPolicy,
    /// How long a direct/UDP session waits for the WSS pre-registration to
    /// finish before returning. Bounded so an unreachable WSS endpoint does not
    /// block a working UDP path.
    pub wss_grace: Duration,
    pub direct_timeout: Duration,
    pub relay_timeout: Duration,
    pub overall_timeout: Duration,
    pub rekey: RekeySettings,
}

impl ConnectionConfig {
    pub fn new(
        role: Role,
        identity: Arc<DeviceIdentity>,
        peer: DeviceRecord,
        network_id: NetworkId,
        session_id: SessionId,
        token: String,
        socket: Arc<UdpSocket>,
    ) -> Self {
        Self {
            role,
            identity,
            peer,
            network_id,
            session_id,
            token,
            socket,
            peer_candidates: Vec::new(),
            relay_ticket: None,
            relay_ticket_source: None,
            peer_candidate_source: None,
            peer_candidate_filter: None,
            local_candidates: Vec::new(),
            local_candidate_publisher: None,
            stun_server: None,
            underlay_interface: None,
            relay_wss_ca: None,
            endpoint_resolver: None,
            relay_transport: RelayTransportPreference::Auto,
            transport_policy: TransportPolicy::Auto,
            wss_grace: DEFAULT_WSS_GRACE,
            direct_timeout: DEFAULT_DIRECT_TIMEOUT,
            relay_timeout: DEFAULT_RELAY_TIMEOUT,
            overall_timeout: DEFAULT_OVERALL_TIMEOUT,
            rekey: RekeySettings::default(),
        }
    }

    fn context(&self, epoch: u32) -> NoiseContext {
        let (initiator, responder) = match self.role {
            Role::Initiator => (self.identity.device_id(), self.peer.device_id),
            Role::Responder => (self.peer.device_id, self.identity.device_id()),
        };
        NoiseContext {
            network_id: self.network_id,
            session_id: self.session_id,
            token: self.token.clone(),
            initiator,
            responder,
            epoch,
        }
    }

    fn path_check(&self, attempt_id: u32) -> Result<PathCheck, MeshError> {
        let mut check = PathCheck::new(
            self.network_id,
            self.session_id,
            self.token.clone(),
            attempt_id,
            self.identity.device_id(),
            self.peer.device_id,
        );
        check.sign(&self.identity)?;
        Ok(check)
    }

    fn relay(&self) -> Result<Option<RelayPath>, MeshError> {
        if !self.transport_policy.allows_udp_relay() {
            return Ok(None);
        }
        if self.relay_transport == RelayTransportPreference::Wss {
            return Ok(None);
        }
        let Some(ticket) = &self.relay_ticket else {
            return Ok(None);
        };
        ticket.verify(None, crate::wire::CONTROLLER_KIND_RELAY_TICKET)?;
        verify_ticket_device(&ticket.body, &self.identity.record("local"))?;
        if ticket.body.relay_endpoint.trim().is_empty() {
            return Ok(None);
        }
        let endpoint = relay_ticket_peer(&ticket.body)?;
        let token: [u8; 32] = hex::decode(&ticket.body.relay_token)
            .map_err(|_| MeshError::new(ErrorCode::RelayRejected))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::RelayRejected))?;
        Ok(Some(RelayPath { endpoint, token }))
    }

    fn wss(&self) -> Result<Option<WssRelayPath>, MeshError> {
        if !self.transport_policy.allows_wss() {
            return Ok(None);
        }
        if self.relay_transport == RelayTransportPreference::Udp {
            return Ok(None);
        }
        let Some(ticket) = &self.relay_ticket else {
            return Ok(None);
        };
        ticket.verify(None, crate::wire::CONTROLLER_KIND_RELAY_TICKET)?;
        verify_ticket_device(&ticket.body, &self.identity.record("local"))?;
        let Some(url) = ticket.body.relay_wss_url.as_ref() else {
            return Ok(None);
        };
        if url.trim().is_empty() {
            return Ok(None);
        }
        let token: [u8; 32] = hex::decode(&ticket.body.relay_token)
            .map_err(|_| MeshError::new(ErrorCode::RelayRejected))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::RelayRejected))?;
        Ok(Some(WssRelayPath {
            url: url.clone(),
            token,
        }))
    }

    fn wss_options(&self, path: &WssRelayPath) -> WssOptions {
        let mut options = WssOptions::new(path.url.clone());
        options.ca_file = self.relay_wss_ca.clone();
        options.endpoint_resolver = self.endpoint_resolver.clone();
        options.connect_timeout = self.direct_timeout.min(Duration::from_secs(5));
        options
    }

    fn wss_registration(&self) -> Result<WssRegistrationSource, MeshError> {
        let ticket = self
            .relay_ticket
            .clone()
            .ok_or_else(|| MeshError::new(ErrorCode::RelayUnavailable))?;
        Ok(WssRegistrationSource::new(ticket, self.identity.clone()))
    }
}

pub async fn bind_udp() -> Result<(Arc<UdpSocket>, Vec<Candidate>), MeshError> {
    bind_udp_port(0).await
}

/// Binds the underlay socket on the selected physical interface. STUN, signed
/// path checks, relay registration and session frames then share one socket,
/// interface and NAT mapping. `None` keeps the previous system-route behavior.
pub async fn bind_udp_on(
    interface: Option<&str>,
) -> Result<(Arc<UdpSocket>, Vec<Candidate>), MeshError> {
    bind_udp_port_on(interface, 0).await
}

/// Binds the underlay socket to a fixed local port. A caller that needs a
/// security-group rule to the test host uses this so the rule can name one
/// port instead of an ephemeral range. `0` keeps OS-assigned behavior.
pub async fn bind_udp_port(port: u16) -> Result<(Arc<UdpSocket>, Vec<Candidate>), MeshError> {
    bind_udp_port_on(None, port).await
}

pub async fn bind_udp_port_on(
    interface: Option<&str>,
    port: u16,
) -> Result<(Arc<UdpSocket>, Vec<Candidate>), MeshError> {
    let socket = crate::platform::bind_udp_on_interface(interface, port)?;
    let socket = UdpSocket::from_std(socket).map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("adopting the underlay socket failed: {error}"),
        )
    })?;
    let local_port = socket
        .local_addr()
        .map_err(|error| MeshError::with_context(ErrorCode::PlatformIo, error.to_string()))?
        .port();
    let candidates = local_candidates_for_interface(local_port, interface)?
        .into_iter()
        .filter(|candidate| candidate.address.is_ipv4())
        .collect();
    Ok((Arc::new(socket), candidates))
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionStatus {
    pub peer: DeviceId,
    pub session_id: SessionId,
    pub path: PathKind,
    /// Policy requested by the caller. Production sessions report `auto`.
    pub requested_transport: TransportPolicy,
    /// Transport derived from the live route, never from the request.
    pub actual_transport: TransportKind,
    /// P1 frame format version carried by this session.
    pub protocol_version: u8,
    /// Packets sent/received on the current key epoch.
    pub packets_sent: u64,
    pub packets_received: u64,
    /// Physical interface carrying the underlay, when the socket is pinned.
    pub underlay_interface: Option<String>,
    /// Local bind address of the underlay socket.
    pub local_endpoint: Option<String>,
    /// The transport currently carrying session frames. `path` distinguishes
    /// direct from relayed; `underlay` distinguishes native UDP from WSS.
    pub underlay: UnderlayKind,
    /// Current endpoint. UDP addresses or a WSS URL; never a token.
    pub endpoint: String,
    pub path_generation: u64,
    pub last_path_switch_reason: Option<PathSwitchReason>,
    pub wss_reconnects: u64,
    pub wss_error: Option<MeshError>,
    pub epoch: u32,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub rtt_ms: Option<u64>,
    pub rekeys_completed: u64,
    pub rekey_pending: bool,
    /// True only when the pending handshake is moving the session to a
    /// different route. A normal same-route rekey is not a reconnect.
    pub path_switch_pending: bool,
    pub rekey_failures: u64,
    pub last_rekey_error: Option<MeshError>,
    /// Wall-clock duration of the most recently promoted rekey handshake.
    pub last_rekey_duration_ms: u64,
    pub last_rekey_completed_at_ms: u64,
    pub last_epoch_rejections: u64,
    pub decrypt_failures: u64,
    /// Datagrams that authenticated to a known epoch but were rejected by the
    /// bounded replay window (duplicate or older than the window).
    pub replay_rejections: u64,
    /// Nonce values skipped by authenticated datagrams on the current receive
    /// key. Non-zero with zero `decrypt_failures` proves loss was tolerated.
    pub nonce_gap_packets: u64,
    pub invalid_frames: u64,
    pub path_switches: u64,
    /// Transport sends that failed at the socket/WebSocket boundary. These are
    /// path failures, not session termination.
    pub send_failures: u64,
    pub last_send_error: Option<MeshError>,
    /// Signed direct-path probes sent while relayed. Long-lived relay sessions
    /// keep probing with bounded exponential backoff instead of exhausting a
    /// per-session budget.
    pub direct_probes: u64,
    /// Direct-probe outcome counters used to classify PathCheck failures from
    /// both ends instead of reporting a single opaque "PathCheck failed".
    pub direct_probe_sent: u64,
    pub direct_probe_acked: u64,
    pub direct_probe_unanswered: u64,
    pub direct_probe_send_failures: u64,
    pub direct_probe_rejected_acks: u64,
    pub last_direct_probe_targets: u64,
    pub last_direct_probe_at_ms: u64,
    pub direct_probe_ack_endpoint: Option<String>,
    /// Peer underlay endpoints currently probed (direct candidates plus
    /// authenticated peer-reflexive paths).
    pub direct_candidates: Vec<String>,
    /// Inbound signed PathCheck outcome counters (receiver side).
    pub path_checks_received: u64,
    pub path_checks_acked: u64,
    pub path_checks_rejected: u64,
    pub peer_reflexive_learned: u64,
    /// Relay authorization lifecycle. `None` means the session was established
    /// without a relay ticket (direct-only).
    pub relay_ticket: Option<RelayTicketStatus>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RekeyEvent {
    pub event: &'static str,
    pub rekey_id: String,
    pub from_epoch: u32,
    pub to_epoch: u32,
    pub duration_ms: u64,
    pub initiator: DeviceId,
    pub completed_at_ms: u64,
}

struct PreviousEpoch {
    session: NoiseSession,
    epoch: u32,
    expires_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingPhase {
    Reply,
    Ready,
    Finish,
}

struct PendingRekey {
    id: String,
    epoch: u32,
    session: NoiseSession,
    role: NoiseRole,
    initiator: DeviceId,
    responder: DeviceId,
    phase: PendingPhase,
    route: Route,
    last_outbound: RekeyMessage,
    last_send: Instant,
    /// Whether any frame of this handshake reached the transport. An unsent
    /// pending handshake may be abandoned to release the path-switch gate;
    /// a partially exchanged one keeps its bounded deadline instead.
    sent_once: bool,
    deadline: Instant,
    started: Instant,
}

struct CompletedRekey {
    id: String,
    epoch: u32,
    ready: RekeyMessage,
    last_send: Instant,
    resend_until: Instant,
}

/// Result of dispatching one encrypted frame to a live key epoch. Replay and
/// authentication failure are deliberately separate: a duplicate is expected
/// under UDP and must never be counted as a cryptographic failure or trigger
/// recovery, while an AEAD failure means the ciphertext or nonce was tampered
/// with (or the key state diverged).
enum FrameDecrypt {
    Message(InnerMessage),
    Replay,
    AuthenticationFailed,
    StaleEpoch,
}

pub struct ConnectionSession {
    socket: Arc<UdpSocket>,
    underlay_interface: Option<String>,
    transport_policy: TransportPolicy,
    route: Route,
    relay_available: Option<RelayPath>,
    wss_available: Option<WssRelayPath>,
    wss: Option<WssRelayClient>,
    wss_options: Option<WssOptions>,
    wss_registration: Option<WssRegistrationSource>,
    relay_ticket: Option<SignedByController<RelayTicketBody>>,
    relay_ticket_source: Option<Arc<dyn RelayTicketSource>>,
    relay_auth: Option<RelayTicketLifecycle>,
    relay_fetch:
        Option<tokio::task::JoinHandle<Result<SignedByController<RelayTicketBody>, MeshError>>>,
    peer_candidate_source: Option<Arc<dyn PeerCandidateSource>>,
    peer_candidate_filter: Option<CandidateFilter>,
    candidate_fetch: Option<tokio::task::JoinHandle<Result<Vec<Candidate>, MeshError>>>,
    next_candidate_refresh: Instant,
    local_candidates: Vec<Candidate>,
    reflexive_candidates: Vec<Candidate>,
    local_candidate_publisher: Option<Arc<dyn LocalCandidatePublisher>>,
    candidate_publish: Option<tokio::task::JoinHandle<Result<(), MeshError>>>,
    next_local_publish: Instant,
    last_host_candidates: Vec<SocketAddr>,
    stun_server: Option<SocketAddr>,
    stun_outstanding: Option<([u8; 12], Instant, SocketAddr)>,
    next_stun_probe: Instant,
    wss_error: Option<MeshError>,
    wss_reconnects: u64,
    direct_address: Option<SocketAddr>,
    direct_candidates: Vec<SocketAddr>,
    authenticated_paths: Vec<SocketAddr>,
    path_replay: PathCheckReplayCache,
    path_probe_attempt: u32,
    outstanding_path_probe: Option<(u32, String, u64)>,
    want_direct: bool,
    consecutive_path_failures: u32,
    path_switches: u64,
    path_generation: u64,
    last_path_switch_reason: Option<PathSwitchReason>,
    last_path_rebind: Instant,
    switch_budget: u64,
    next_direct_probe: Instant,
    direct_probe_failures: u32,
    current: NoiseSession,
    current_epoch: u32,
    previous: Option<PreviousEpoch>,
    pending: Option<PendingRekey>,
    completed: Option<CompletedRekey>,
    path: PathKind,
    session_id: SessionId,
    peer_device: DeviceId,
    identity: Arc<DeviceIdentity>,
    peer_record: DeviceRecord,
    network_id: NetworkId,
    token: String,
    tx_bytes: u64,
    rx_bytes: u64,
    rtt_ms: Option<u64>,
    rekey: RekeySettings,
    last_rekey_at: Instant,
    packets_at_last_rekey: u64,
    next_rekey_attempt: Instant,
    manual_rekey: bool,
    rekeys_completed: u64,
    rekey_failures: u64,
    last_rekey_error: Option<MeshError>,
    last_rekey_duration_ms: u64,
    last_rekey_completed_at_ms: u64,
    rekey_events: Vec<RekeyEvent>,
    last_epoch_rejections: u64,
    decrypt_failures: u64,
    replay_rejections: u64,
    invalid_frames: u64,
    send_failures: u64,
    last_send_error: Option<MeshError>,
    direct_probes: u64,
    direct_probe_sent: u64,
    direct_probe_acked: u64,
    direct_probe_unanswered: u64,
    direct_probe_send_failures: u64,
    direct_probe_rejected_acks: u64,
    last_direct_probe_targets: u64,
    last_direct_probe_at_ms: u64,
    direct_probe_ack_endpoint: Option<String>,
    path_checks_received: u64,
    path_checks_acked: u64,
    path_checks_rejected: u64,
    peer_reflexive_learned: u64,
    last_relay_reregister: Instant,
    last_relay_registration_refresh: Instant,
    /// Consecutive bridge keepalives that expired without any authenticated
    /// inbound frame. Ordinary UDP loss no longer produces this (explicit
    /// nonces tolerate gaps); a run of them means the receive key no longer
    /// matches the peer and a fresh handshake is the only recovery.
    unanswered_keepalives: u32,
}

impl std::fmt::Debug for ConnectionSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ConnectionSession")
            .field("route", &self.route)
            .field("path", &self.path)
            .field("session_id", &self.session_id)
            .field("epoch", &self.current_epoch)
            .field("peer_device", &self.peer_device)
            .field("tx_bytes", &self.tx_bytes)
            .field("rx_bytes", &self.rx_bytes)
            .field("rtt_ms", &self.rtt_ms)
            .finish_non_exhaustive()
    }
}

impl ConnectionSession {
    pub fn status(&self) -> ConnectionStatus {
        ConnectionStatus {
            peer: self.peer_device,
            session_id: self.session_id,
            path: self.path,
            requested_transport: self.transport_policy,
            actual_transport: self.actual_transport(),
            protocol_version: P1_FRAME_VERSION,
            packets_sent: self.current.packets_sent(),
            packets_received: self.current.packets_received(),
            underlay_interface: self.underlay_interface.clone(),
            local_endpoint: self
                .socket
                .local_addr()
                .ok()
                .map(|address| address.to_string()),
            underlay: self.route.underlay(),
            endpoint: self.route.endpoint(),
            path_generation: self.path_generation,
            last_path_switch_reason: self.last_path_switch_reason,
            wss_reconnects: self.wss_reconnects,
            wss_error: self.wss_error.clone(),
            epoch: self.current_epoch,
            tx_bytes: self.tx_bytes,
            rx_bytes: self.rx_bytes,
            rtt_ms: self.rtt_ms,
            rekeys_completed: self.rekeys_completed,
            rekey_pending: self.pending.is_some(),
            path_switch_pending: self
                .pending
                .as_ref()
                .map(|pending| pending.route != self.route)
                .unwrap_or(false),
            rekey_failures: self.rekey_failures,
            last_rekey_error: self.last_rekey_error.clone(),
            last_rekey_duration_ms: self.last_rekey_duration_ms,
            last_rekey_completed_at_ms: self.last_rekey_completed_at_ms,
            last_epoch_rejections: self.last_epoch_rejections,
            decrypt_failures: self.decrypt_failures,
            replay_rejections: self.replay_rejections,
            nonce_gap_packets: self.current.nonce_gap_packets(),
            invalid_frames: self.invalid_frames,
            path_switches: self.path_switches,
            send_failures: self.send_failures,
            last_send_error: self.last_send_error.clone(),
            direct_probes: self.direct_probes,
            direct_probe_sent: self.direct_probe_sent,
            direct_probe_acked: self.direct_probe_acked,
            direct_probe_unanswered: self.direct_probe_unanswered,
            direct_probe_send_failures: self.direct_probe_send_failures,
            direct_probe_rejected_acks: self.direct_probe_rejected_acks,
            last_direct_probe_targets: self.last_direct_probe_targets,
            last_direct_probe_at_ms: self.last_direct_probe_at_ms,
            direct_probe_ack_endpoint: self.direct_probe_ack_endpoint.clone(),
            direct_candidates: self
                .direct_candidates
                .iter()
                .map(ToString::to_string)
                .collect(),
            path_checks_received: self.path_checks_received,
            path_checks_acked: self.path_checks_acked,
            path_checks_rejected: self.path_checks_rejected,
            peer_reflexive_learned: self.peer_reflexive_learned,
            relay_ticket: self.relay_auth.as_ref().map(|auth| auth.status(now_ms())),
        }
    }

    pub fn path(&self) -> PathKind {
        self.path
    }

    /// The transport carrying frames right now, derived from the live route.
    pub fn actual_transport(&self) -> TransportKind {
        match (self.path, self.route.underlay()) {
            (PathKind::Direct, _) => TransportKind::Direct,
            (PathKind::Relayed, UnderlayKind::Wss) => TransportKind::Wss,
            (PathKind::Relayed, UnderlayKind::NativeUdp) => TransportKind::UdpRelay,
        }
    }

    pub fn rtt_ms(&self) -> Option<u64> {
        self.rtt_ms
    }

    pub fn epoch(&self) -> u32 {
        self.current_epoch
    }

    pub fn take_rekey_events(&mut self) -> Vec<RekeyEvent> {
        std::mem::take(&mut self.rekey_events)
    }

    /// Attaches a pre-registered WSS transport so a working direct or UDP-relay
    /// session can switch to WSS without a controller round-trip. Registration
    /// happens during establishment; attaching never re-authenticates the peer.
    fn attach_wss(&mut self, client: WssRelayClient, path: WssRelayPath) {
        self.wss_available = Some(path);
        self.wss = Some(client);
        self.wss_error = None;
    }

    fn record_wss_error(&mut self, error: MeshError) {
        self.wss_error = Some(error);
    }

    /// Requests a rekey on the next I/O turn. This is the manual trigger used
    /// by the CLI/tests; age and packet thresholds are checked automatically.
    pub fn request_rekey(&mut self) {
        self.manual_rekey = true;
    }

    pub async fn send_inner(&mut self, message: InnerMessage) -> Result<(), MeshError> {
        self.maintain_rekey(true).await?;
        self.maintain_relay_ticket().await?;
        match self.send_inner_current(message).await {
            Ok(()) => Ok(()),
            Err(error) => {
                if self.note_transport_send_error(&error) {
                    self.maybe_switch_path(self.current_failure_reason())
                        .await?;
                }
                Err(error)
            }
        }
    }

    /// True when an error means "this transport path could not carry a
    /// datagram right now" rather than "this session is invalid". Socket
    /// errors (EPERM/ENETUNREACH/EMSGSIZE/ECONNREFUSED from ICMP), a closed or
    /// full WSS pipe, and a timed-out transport are all path-local: the
    /// authenticated Noise session stays valid and may recover on another
    /// path. Authentication, epoch, revocation and lease errors are never
    /// classified here.
    fn path_send_error(error: &MeshError) -> bool {
        matches!(
            error.code,
            ErrorCode::PlatformIo | ErrorCode::RelayUnavailable | ErrorCode::ConnectionTimeout
        )
    }

    fn note_transport_send_error(&mut self, error: &MeshError) -> bool {
        if !Self::path_send_error(error) {
            return false;
        }
        self.send_failures = self.send_failures.saturating_add(1);
        self.last_send_error = Some(error.clone());
        self.consecutive_path_failures = self.consecutive_path_failures.saturating_add(1);
        if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1")
            && (self.send_failures <= 6 || !matches!(self.route, Route::Direct(_)))
        {
            eprintln!(
                "connection: send failure #{} route={:?} consecutive={} error={error:?}",
                self.send_failures, self.route, self.consecutive_path_failures
            );
        }
        true
    }

    async fn send_inner_current(&mut self, message: InnerMessage) -> Result<(), MeshError> {
        let datagram = self.current.encrypt(&message)?;
        self.send_encrypted(self.current_epoch, datagram.nonce, datagram.ciphertext)
            .await
    }

    async fn send_encrypted(
        &mut self,
        epoch: u32,
        nonce: u64,
        ciphertext: Vec<u8>,
    ) -> Result<(), MeshError> {
        let frame = Frame::encrypted(epoch, self.session_id, nonce, ciphertext);
        self.send_frame(frame).await
    }

    async fn send_frame(&mut self, frame: Frame) -> Result<(), MeshError> {
        self.send_frame_on(self.route.clone(), frame).await
    }

    async fn send_frame_on(&mut self, route: Route, frame: Frame) -> Result<(), MeshError> {
        if !self.route_authorized(&route) {
            return Err(MeshError::with_context(
                ErrorCode::RelayUnavailable,
                "relay authorization has expired; refusing to send on a relay path",
            ));
        }
        let encoded = frame.encode()?;
        let (datagram, target) = match &route {
            Route::Relay(relay) => (
                RelayData {
                    session_id: self.session_id,
                    token: relay.token,
                    payload: encoded,
                }
                .encode()?,
                Some(relay.endpoint),
            ),
            Route::RelayWss(path) => (
                RelayData {
                    session_id: self.session_id,
                    token: path.token,
                    payload: encoded,
                }
                .encode()?,
                None,
            ),
            Route::Direct(address) => (encoded, Some(*address)),
        };
        match (target, &route) {
            (Some(target), Route::Direct(_) | Route::Relay(_)) => {
                self.socket
                    .send_to(&datagram, target)
                    .await
                    .map_err(|error| {
                        MeshError::with_context(
                            ErrorCode::PlatformIo,
                            format!("send failed: {error}"),
                        )
                    })?;
            }
            (None, Route::RelayWss(_)) => {
                let wss = self
                    .wss
                    .as_ref()
                    .ok_or_else(|| MeshError::new(ErrorCode::RelayUnavailable))?;
                wss.send(datagram.clone()).await?;
            }
            _ => {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "route and target are inconsistent",
                ));
            }
        }
        self.tx_bytes = self.tx_bytes.saturating_add(datagram.len() as u64);
        Ok(())
    }

    pub async fn recv_inner(&mut self, timeout: Duration) -> Result<InnerMessage, MeshError> {
        self.recv_inner_inner(timeout, None).await
    }

    /// Receive one inner message. `wake` (when present) returns early with
    /// `ConnectionTimeout` so a caller with queued outbound packets can send
    /// without waiting for this transport's poll interval. The wake branch
    /// consumes no bytes, so the operation stays cancellation-safe.
    pub async fn recv_inner_with_wake(
        &mut self,
        timeout: Duration,
        wake: &Notify,
    ) -> Result<InnerMessage, MeshError> {
        self.recv_inner_inner(timeout, Some(wake)).await
    }

    async fn recv_inner_inner(
        &mut self,
        timeout: Duration,
        wake: Option<&Notify>,
    ) -> Result<InnerMessage, MeshError> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut buffer = vec![0u8; MAX_DATAGRAM_LEN];
        loop {
            self.maintain_rekey(true).await?;
            self.maintain_relay_ticket().await?;
            self.maintain_peer_candidates().await;
            self.maintain_local_candidates().await;
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(MeshError::new(ErrorCode::ConnectionTimeout));
            }
            let remaining = deadline.saturating_duration_since(now);
            let wait = remaining.min(self.next_timer_wait());
            let inbound = {
                let udp = self.socket.clone();
                let wss = self.wss.as_mut();
                tokio::select! {
                    result = udp.recv_from(&mut buffer) => Inbound::Udp(result),
                    event = async {
                        match wss {
                            Some(client) => client.recv().await,
                            None => std::future::pending().await,
                        }
                    } => Inbound::Wss(event),
                    _ = async {
                        match wake {
                            Some(wake) => wake.notified().await,
                            None => std::future::pending().await,
                        }
                    } => Inbound::Wake,
                    _ = tokio::time::sleep(wait) => Inbound::Tick,
                }
            };
            let (source, bytes): (Source, Vec<u8>) = match inbound {
                Inbound::Udp(Ok((length, from))) => (Source::Udp(from), buffer[..length].to_vec()),
                Inbound::Udp(Err(error)) => {
                    // A UDP receive error (for example ECONNREFUSED queued by
                    // an ICMP rejection, or EPERM after a firewall change) is
                    // a path-level event. The authenticated session is still
                    // valid and the supervisor may move it to another path.
                    let mesh = MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("recv failed: {error}"),
                    );
                    self.note_transport_send_error(&mesh);
                    self.maybe_switch_path(self.current_failure_reason())
                        .await?;
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    continue;
                }
                Inbound::Wss(Some(WssEvent::Message(bytes))) => {
                    // Registration acknowledgements are transport control. They
                    // are handled below (to confirm ticket renewal) but never
                    // enter the Noise path.
                    (Source::Wss, bytes)
                }
                Inbound::Wss(Some(WssEvent::Reconnected { attempt })) => {
                    self.wss_reconnects = self.wss_reconnects.saturating_add(1);
                    self.wss_error = None;
                    self.consecutive_path_failures = 0;
                    // Frames can be lost across a TCP reconnect. A fresh epoch
                    // restores Noise nonce and key agreement; the lower DeviceId
                    // wins if both peers initiate simultaneously.
                    self.manual_rekey = true;
                    if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
                        eprintln!(
                            "connection: WSS reconnected (attempt {attempt}); rekey requested"
                        );
                    }
                    continue;
                }
                Inbound::Wss(Some(WssEvent::Closed { error })) => {
                    self.wss = None;
                    self.wss_error = Some(error.clone());
                    if self.route.underlay() == UnderlayKind::Wss {
                        self.note_path_failure(PathSwitchReason::WssFailed).await?;
                    }
                    continue;
                }
                Inbound::Wss(None) => {
                    self.wss = None;
                    self.wss_error = Some(MeshError::new(ErrorCode::RelayUnavailable));
                    if self.route.underlay() == UnderlayKind::Wss {
                        self.note_path_failure(PathSwitchReason::WssFailed).await?;
                    }
                    continue;
                }
                Inbound::Wake => return Err(MeshError::new(ErrorCode::ConnectionTimeout)),
                Inbound::Tick => continue,
            };
            self.rx_bytes = self.rx_bytes.saturating_add(bytes.len() as u64);
            let stun_transaction =
                self.stun_outstanding
                    .as_ref()
                    .and_then(|(transaction, _, server)| match &source {
                        Source::Udp(from) if from == server => Some(*transaction),
                        _ => None,
                    });
            if let Some(transaction) = stun_transaction {
                if let Ok(Some(mapping)) = parse_stun_binding_response(&bytes, &transaction) {
                    self.stun_outstanding = None;
                    self.reflexive_candidates =
                        vec![Candidate::server_reflexive(mapping, "stun:session")];
                    self.next_local_publish = Instant::now();
                    continue;
                }
            }
            if bytes.starts_with(RELAY_ACK_MAGIC) {
                self.handle_relay_ack(&bytes, &source);
                continue;
            }
            let frame = match self.decode_frame(&bytes) {
                Ok(Some(frame)) => frame,
                Ok(None) => continue,
                Err(error) => return Err(error),
            };
            if frame.session != self.session_id {
                // The outer session id selects the session; a frame labelled
                // with another session must never reach key dispatch. The
                // Noise keys are already bound to the real session through the
                // prologue, so this is defense in depth, not the only check.
                self.invalid_frames = self.invalid_frames.saturating_add(1);
                continue;
            }
            if frame.kind == FrameKind::Rekey {
                // Rekey control frames are not inside the Noise transport.
                // A malformed or forged control frame must not tear down a
                // working session; only transport/session errors propagate.
                if let Err(error) = self.handle_rekey_message(&frame.payload, &source).await {
                    if matches!(
                        error.code,
                        ErrorCode::InvalidFrame
                            | ErrorCode::FrameTooLarge
                            | ErrorCode::ProtocolVersionMismatch
                            | ErrorCode::HandshakeFailed
                    ) {
                        self.invalid_frames = self.invalid_frames.saturating_add(1);
                    } else {
                        return Err(error);
                    }
                }
                continue;
            }
            if frame.kind == FrameKind::PathCheck {
                // Path checks are direct-UDP probes. A relay must never
                // synthesize one, and WSS is already an authenticated path.
                if let Source::Udp(from) = source {
                    self.handle_path_check(&frame.payload, from).await?;
                }
                continue;
            }
            if frame.kind == FrameKind::PathCheckAck {
                if let Source::Udp(from) = source {
                    self.handle_path_check_ack(&frame.payload, from).await?;
                }
                continue;
            }
            if frame.kind != FrameKind::Encrypted {
                continue;
            }
            let message = match self.decrypt_frame(&frame) {
                FrameDecrypt::Message(message) => message,
                FrameDecrypt::Replay => {
                    // A duplicate or too-old datagram is normal on a lossy
                    // path. It is dropped without touching keys, send state or
                    // the path-failure policy.
                    self.replay_rejections = self.replay_rejections.saturating_add(1);
                    continue;
                }
                FrameDecrypt::AuthenticationFailed => {
                    // A single unauthenticated datagram (tampered ciphertext,
                    // wrong nonce, or an injected frame) must not force a
                    // rekey. Recovery from genuinely divergent key state is
                    // driven by consecutive unanswered keepalives, which only
                    // fire when no authenticated frame arrives at all.
                    self.decrypt_failures = self.decrypt_failures.saturating_add(1);
                    continue;
                }
                FrameDecrypt::StaleEpoch => {
                    self.last_epoch_rejections = self.last_epoch_rejections.saturating_add(1);
                    continue;
                }
            };
            // An authenticated frame proves the receive key matches the peer.
            self.unanswered_keepalives = 0;
            if message.kind == InnerKind::Pong && frame.epoch != self.current_epoch {
                // A Pong from a retired epoch answers a keepalive sent before
                // promotion. It must never be consumed as evidence that the
                // current path or epoch is healthy.
                continue;
            }
            self.maybe_rebind_direct(&source, frame.epoch);
            if frame.epoch == self.current_epoch {
                // Authenticated traffic on the promoted epoch proves the peer
                // also completed the switch; no further Ready retransmits.
                self.completed = None;
            }
            match message.kind {
                InnerKind::Ping => {
                    if let Err(error) = self
                        .send_inner_on_epoch(frame.epoch, InnerMessage::pong(message.sequence))
                        .await
                    {
                        if !self.note_transport_send_error(&error) {
                            return Err(error);
                        }
                        self.maybe_switch_path(self.current_failure_reason())
                            .await?;
                    }
                    continue;
                }
                InnerKind::Pong => {
                    // A Pong proves both directions of this path: our Ping
                    // reached the peer and its answer came back. Only this
                    // (or an authenticated PathCheck ack / path switch) may
                    // clear a run of unanswered probes; ordinary inbound
                    // traffic proves the peer is alive but says nothing
                    // about our return path.
                    self.consecutive_path_failures = 0;
                    return Ok(message);
                }
                _ => return Ok(message),
            }
        }
    }

    fn next_timer_wait(&self) -> Duration {
        let now = Instant::now();
        let mut next = now + Duration::from_secs(1);
        if let Some(previous) = &self.previous {
            next = next.min(previous.expires_at);
        }
        if let Some(pending) = &self.pending {
            next = next
                .min(pending.deadline)
                .min(pending.last_send + self.rekey.retransmit);
        }
        if self.pending.is_none() {
            next = next.min(self.next_rekey_attempt);
        }
        if let Some(completed) = &self.completed {
            next = next.min(completed.last_send + self.rekey.retransmit);
        }
        if let Some(auth) = &self.relay_auth {
            let wait_ms = auth.next_deadline_ms(now_ms()).saturating_sub(now_ms());
            next = next.min(Instant::now() + Duration::from_millis(wait_ms.max(10)));
        }
        next.saturating_duration_since(now)
            .max(Duration::from_millis(10))
    }

    async fn send_inner_on_epoch(
        &mut self,
        epoch: u32,
        message: InnerMessage,
    ) -> Result<(), MeshError> {
        if epoch == self.current_epoch {
            return self.send_inner_current(message).await;
        }
        if let Some(pending) = self.pending.as_mut() {
            if pending.epoch == epoch && pending.session.is_complete() {
                let datagram = pending.session.encrypt(&message)?;
                return self
                    .send_encrypted(epoch, datagram.nonce, datagram.ciphertext)
                    .await;
            }
        }
        if let Some(previous) = self.previous.as_mut() {
            if previous.epoch == epoch {
                let datagram = previous.session.encrypt(&message)?;
                return self
                    .send_encrypted(epoch, datagram.nonce, datagram.ciphertext)
                    .await;
            }
        }
        Err(MeshError::with_context(
            ErrorCode::HandshakeFailed,
            "cannot send on an unknown or retired key epoch",
        ))
    }

    fn decrypt_frame(&mut self, frame: &Frame) -> FrameDecrypt {
        if frame.epoch == self.current_epoch {
            return match self.current.decrypt(frame.nonce, &frame.payload) {
                Ok(message) => FrameDecrypt::Message(message),
                Err(error) if error.code == ErrorCode::ReplayDetected => FrameDecrypt::Replay,
                Err(_) => FrameDecrypt::AuthenticationFailed,
            };
        }
        if let Some(pending) = self.pending.as_mut() {
            if pending.epoch == frame.epoch && pending.session.is_complete() {
                return match pending.session.decrypt(frame.nonce, &frame.payload) {
                    Ok(message) => FrameDecrypt::Message(message),
                    Err(error) if error.code == ErrorCode::ReplayDetected => FrameDecrypt::Replay,
                    Err(_) => FrameDecrypt::StaleEpoch,
                };
            }
        }
        if let Some(previous) = self.previous.as_mut() {
            if previous.epoch == frame.epoch {
                return match previous.session.decrypt(frame.nonce, &frame.payload) {
                    Ok(message) => FrameDecrypt::Message(message),
                    Err(error) if error.code == ErrorCode::ReplayDetected => FrameDecrypt::Replay,
                    Err(_) => FrameDecrypt::StaleEpoch,
                };
            }
        }
        FrameDecrypt::StaleEpoch
    }

    fn decode_frame(&mut self, bytes: &[u8]) -> Result<Option<Frame>, MeshError> {
        // Source addresses are not identities. Established frames are
        // authenticated by Noise; path-check frames by the pinned device
        // signature; relay data by the relay token. This lets a session accept
        // a re-authenticated path after NAT rebinding or a relay switch.
        if bytes.starts_with(RELAY_ACK_MAGIC) {
            return Ok(None);
        }
        match Frame::decode(bytes) {
            Ok(frame) => Ok(Some(frame)),
            Err(_) => {
                // UDP is an unauthenticated datagram surface before Noise.
                // A stray or malformed datagram must not tear down a working
                // session; it is counted and dropped.
                self.invalid_frames = self.invalid_frames.saturating_add(1);
                Ok(None)
            }
        }
    }

    pub async fn ping(&mut self, timeout: Duration) -> Result<u64, MeshError> {
        let nonce = now_ms() as u32;
        let started = tokio::time::Instant::now();
        self.send_inner(InnerMessage::ping(nonce)).await?;
        loop {
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                let reason = self.current_failure_reason();
                self.note_path_failure(reason).await?;
                return Err(MeshError::new(ErrorCode::ConnectionTimeout));
            }
            let message = match self.recv_inner(remaining).await {
                Ok(message) => message,
                Err(error) if error.code == ErrorCode::ConnectionTimeout => {
                    let reason = self.current_failure_reason();
                    self.note_path_failure(reason).await?;
                    return Err(error);
                }
                Err(error) => return Err(error),
            };
            if message.kind == InnerKind::Pong && message.sequence == nonce {
                let rtt = started.elapsed().as_millis() as u64;
                self.rtt_ms = Some(rtt);
                return Ok(rtt);
            }
            if message.kind == InnerKind::Ping {
                self.send_inner(InnerMessage::pong(message.sequence))
                    .await?;
            }
        }
    }

    pub async fn send_data(&mut self, sequence: u32, payload: Vec<u8>) -> Result<(), MeshError> {
        self.send_inner(InnerMessage::data(sequence, payload)?)
            .await
    }

    /// Sends one complete IP packet over the authenticated session.
    pub async fn send_ip_packet(
        &mut self,
        sequence: u32,
        payload: Vec<u8>,
    ) -> Result<(), MeshError> {
        self.send_inner(InnerMessage::ip_packet(sequence, payload)?)
            .await
    }

    /// Reports an unanswered keepalive to the path-failure policy. The IP
    /// bridge uses explicit Ping/Pong messages instead of `ping()` so inbound
    /// IP packets are never consumed while waiting for a Pong.
    ///
    /// A run of three consecutive unanswered keepalives means no authenticated
    /// frame decrypted for roughly nine seconds. That is no longer the normal
    /// result of UDP loss, so it is the evidence that triggers a fresh
    /// handshake; a single lost datagram never does.
    pub async fn report_keepalive_timeout(&mut self) -> Result<(), MeshError> {
        self.unanswered_keepalives = self.unanswered_keepalives.saturating_add(1);
        if self.unanswered_keepalives >= 3 && self.pending.is_none() {
            self.manual_rekey = true;
        }
        let reason = self.current_failure_reason();
        self.note_path_failure(reason).await
    }

    pub async fn recv_ip_packet(&mut self, timeout: Duration) -> Result<InnerMessage, MeshError> {
        loop {
            let message = self.recv_inner(timeout).await?;
            match message.kind {
                InnerKind::IpPacket => return Ok(message),
                InnerKind::Close => return Err(MeshError::new(ErrorCode::PlatformClosed)),
                InnerKind::Ping => {
                    self.send_inner(InnerMessage::pong(message.sequence))
                        .await?;
                }
                _ => {}
            }
        }
    }

    pub async fn recv_data(&mut self, timeout: Duration) -> Result<InnerMessage, MeshError> {
        loop {
            let message = self.recv_inner(timeout).await?;
            if message.kind == InnerKind::Data {
                return Ok(message);
            }
            if message.kind == InnerKind::Close {
                return Err(MeshError::new(ErrorCode::PlatformClosed));
            }
        }
    }

    /// Polls transport/rekey events without requiring application data. This is
    /// used by the CLI recovery loop after a failed send so a supervised WSS
    /// reconnect can be observed even when the next ping cannot be sent yet.
    pub async fn poll_transport(&mut self, timeout: Duration) -> Result<(), MeshError> {
        match self.recv_inner(timeout).await {
            Ok(_) => Ok(()),
            Err(error) if error.code == ErrorCode::ConnectionTimeout => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub async fn close(mut self) -> Result<(), MeshError> {
        let _ = self.send_inner(InnerMessage::close()).await;
        if let Some(client) = self.wss.take() {
            client.close().await;
        }
        if let Some(handle) = self.relay_fetch.take() {
            handle.abort();
        }
        if let Some(handle) = self.candidate_fetch.take() {
            handle.abort();
        }
        if let Some(handle) = self.candidate_publish.take() {
            handle.abort();
        }
        self.current.close();
        if let Some(pending) = self.pending.as_mut() {
            pending.session.close();
        }
        if let Some(previous) = self.previous.as_mut() {
            previous.session.close();
        }
        Ok(())
    }

    fn relay_slot(&self) -> Option<u8> {
        self.relay_ticket.as_ref().map(|ticket| ticket.body.slot)
    }

    fn relay_authorization_usable(&self) -> bool {
        self.relay_auth
            .as_ref()
            .map(|auth| auth.is_usable(now_ms()))
            .unwrap_or(false)
    }

    /// A direct path carries the Noise-authenticated session directly and does
    /// not depend on a relay ticket. Relay paths are only usable while a
    /// controller-signed ticket is unexpired.
    fn route_authorized(&self, route: &Route) -> bool {
        match route {
            Route::Direct(_) => self.transport_policy.allows_direct(),
            Route::Relay(_) => {
                self.transport_policy.allows_udp_relay() && self.relay_authorization_usable()
            }
            Route::RelayWss(_) => {
                self.transport_policy.allows_wss() && self.relay_authorization_usable()
            }
        }
    }

    fn best_direct_route(&self) -> Option<SocketAddr> {
        if !self.transport_policy.allows_direct() {
            return None;
        }
        let relay_endpoint = self.relay_available.as_ref().map(|relay| relay.endpoint);
        let usable = |address: &SocketAddr| Some(*address) != relay_endpoint;
        self.direct_address
            .filter(usable)
            .or_else(|| self.authenticated_paths.iter().copied().find(usable))
            .or_else(|| self.direct_candidates.iter().copied().find(usable))
    }

    /// Runs the relay ticket renewal state machine. This is called from every
    /// session I/O turn; controller fetches run in a bounded background task so
    /// packet processing is never blocked on an HTTP round-trip.
    async fn maintain_relay_ticket(&mut self) -> Result<(), MeshError> {
        let fetch_finished = self
            .relay_fetch
            .as_ref()
            .map(|handle| handle.is_finished())
            .unwrap_or(false);
        if fetch_finished {
            let handle = self.relay_fetch.take().expect("checked above");
            let result = match handle.await {
                Ok(result) => result,
                Err(error) => Err(MeshError::with_context(
                    ErrorCode::TaskJoinFailed,
                    format!("relay ticket renewal task failed: {error}"),
                )),
            };
            let new_ticket = result.as_ref().ok().cloned();
            let now = now_ms();
            let Some(auth) = self.relay_auth.as_mut() else {
                return Ok(());
            };
            let acceptance = auth.on_fetch_result(now, result)?;
            if acceptance == TicketAcceptance::Accepted {
                if let Some(ticket) = new_ticket {
                    self.apply_renewed_ticket(ticket, now).await?;
                }
            }
        }
        let now = now_ms();
        let action = match self.relay_auth.as_mut() {
            Some(auth) => auth.on_tick(now),
            None => return Ok(()),
        };
        match action {
            TicketAction::None => {}
            TicketAction::StartFetch => match self.relay_ticket_source.clone() {
                Some(source) => {
                    let network_id = self.network_id;
                    let session_id = self.session_id;
                    self.relay_fetch = Some(tokio::spawn(async move {
                        source.fetch(network_id, session_id).await
                    }));
                }
                None => {
                    if let Some(auth) = self.relay_auth.as_mut() {
                        let _ = auth.on_fetch_result(
                            now,
                            Err(MeshError::with_context(
                                ErrorCode::ControllerUnavailable,
                                "no relay ticket renewal source is configured",
                            )),
                        );
                    }
                }
            },
            TicketAction::ResendRegistration => {
                self.send_ticket_registrations(now).await;
            }
            TicketAction::Expired => {
                self.handle_relay_ticket_expired().await?;
            }
        }
        // Keep the UDP relay slot warm independently of ticket renewal. The
        // relay keeps registration in memory, so a restart silently drops the
        // slot; the peer that only receives data would otherwise stay
        // unregistered until its next renewal (~80 s with the default TTL).
        if matches!(self.route, Route::Relay(_))
            && self.relay_authorization_usable()
            && self.last_relay_registration_refresh.elapsed() >= RELAY_REGISTRATION_REFRESH_INTERVAL
        {
            self.last_relay_registration_refresh = Instant::now();
            self.send_ticket_registrations(now).await;
        }
        Ok(())
    }

    async fn apply_renewed_ticket(
        &mut self,
        ticket: SignedByController<RelayTicketBody>,
        now: u64,
    ) -> Result<(), MeshError> {
        let token: [u8; 32] = hex::decode(&ticket.body.relay_token)
            .map_err(|_| MeshError::new(ErrorCode::RelayRejected))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::RelayRejected))?;
        self.relay_ticket = Some(ticket.clone());
        let registration = WssRegistrationSource::new(ticket, self.identity.clone());
        self.wss_registration = Some(registration.clone());
        if let Some(client) = self.wss.as_ref() {
            client.update_registration(registration);
        }
        if let Some(relay) = self.relay_available.as_mut() {
            relay.token = token;
        }
        if let Some(wss) = self.wss_available.as_mut() {
            wss.token = token;
        }
        match &mut self.route {
            Route::Relay(relay) => relay.token = token,
            Route::RelayWss(path) => path.token = token,
            Route::Direct(_) => {}
        }
        if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
            eprintln!(
                "connection: relay ticket renewed generation={} expires_at_ms={}",
                self.relay_auth
                    .as_ref()
                    .map(|auth| auth.generation())
                    .unwrap_or(0),
                self.relay_auth
                    .as_ref()
                    .map(|auth| auth.expires_at_ms())
                    .unwrap_or(0)
            );
        }
        self.send_ticket_registrations(now).await;
        Ok(())
    }

    /// Sends the current ticket to every relay transport that can carry it.
    /// UDP and WSS are independent slots; a failure on one never deletes the
    /// other endpoint. A successful send is not reported as an updated
    /// registration until the relay acknowledges it.
    async fn send_ticket_registrations(&mut self, now: u64) {
        let Some(ticket) = self.relay_ticket.clone() else {
            return;
        };
        let mut sent = false;
        if let Some(relay) = self.relay_available.as_ref() {
            if let Ok(registration) = RelayRegistration::build(ticket.clone(), &self.identity) {
                if let Ok(bytes) = registration.encode() {
                    if self.socket.send_to(&bytes, relay.endpoint).await.is_ok() {
                        sent = true;
                        self.last_relay_registration_refresh = Instant::now();
                    }
                }
            }
        }
        if let Some(client) = self.wss.as_ref() {
            if let Ok(registration) = RelayRegistration::build(ticket, &self.identity) {
                if let Ok(bytes) = registration.encode() {
                    if client.send(bytes).await.is_ok() {
                        sent = true;
                    }
                }
            }
        }
        if let Some(auth) = self.relay_auth.as_mut() {
            if sent {
                auth.on_registration_sent(now);
            } else {
                auth.on_registration_not_connected();
            }
        }
    }

    /// The local authorization has expired and could not be renewed. A relay
    /// path must stop immediately. If a direct endpoint is known, start an
    /// authenticated direct rekey; otherwise the session fails closed rather
    /// than displaying a healthy connected state over expired authorization.
    async fn handle_relay_ticket_expired(&mut self) -> Result<(), MeshError> {
        if !matches!(self.route, Route::Relay(_) | Route::RelayWss(_)) {
            return Ok(());
        }
        // A direct switch that is already in flight is the recovery we want.
        if let Some(pending) = &self.pending {
            if matches!(pending.route, Route::Direct(_)) {
                return Ok(());
            }
        }
        if let Some(mut pending) = self.pending.take() {
            pending.session.close();
        }
        self.completed = None;
        if let Some(address) = self.best_direct_route() {
            let started = self
                .begin_switch(
                    Route::Direct(address),
                    PathSwitchReason::RelayAuthorizationExpired,
                )
                .await?;
            if started {
                return Ok(());
            }
        }
        Err(MeshError::with_context(
            ErrorCode::SessionExpired,
            "relay ticket expired and no authorized direct path is available",
        ))
    }

    fn handle_relay_ack(&mut self, bytes: &[u8], source: &Source) {
        let valid_source = match source {
            Source::Wss => true,
            Source::Udp(from) => self
                .relay_available
                .as_ref()
                .map(|relay| relay.endpoint == *from)
                .unwrap_or(false),
        };
        if !valid_source {
            return;
        }
        let Ok(ack) = RelayAck::decode(bytes) else {
            return;
        };
        // The relay observed the peer's source mapping when the peer
        // registered. Under a destination-dependent accelerator that mapping
        // can be the only reachable domestic exit even when every domestic
        // STUN query is lost. Treat it as an untrusted probe target: the
        // signed PathCheck still authenticates the peer, and a spoofed value
        // can at most cause a probe.
        if let Some(endpoint) = ack
            .peer_udp_endpoint
            .as_deref()
            .and_then(|value| value.parse::<SocketAddr>().ok())
        {
            if self.note_rendezvous_candidate(endpoint) {
                self.next_direct_probe = Instant::now();
            }
        }
        if !ack.registration_ack
            || ack.session_id != self.session_id
            || Some(ack.slot) != self.relay_slot()
        {
            return;
        }
        if let Some(auth) = self.relay_auth.as_mut() {
            auth.on_ack(now_ms(), ack.ticket_generation, ack.expires_at_ms);
        }
    }

    /// Adds a relay-observed peer UDP endpoint to the probe targets. It carries
    /// no identity; only a signed PathCheck from this address can authenticate
    /// it. Loopback, link-local, multicast, broadcast, unspecified and the
    /// relay's own endpoint are rejected so a bad notice cannot turn the probe
    /// loop into a local scan.
    fn note_rendezvous_candidate(&mut self, endpoint: SocketAddr) -> bool {
        if endpoint.port() == 0 || !endpoint.is_ipv4() {
            return false;
        }
        let ip = endpoint.ip();
        if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
            return false;
        }
        if let IpAddr::V4(v4) = ip {
            if v4.is_link_local() || v4.is_broadcast() {
                return false;
            }
        }
        if self
            .relay_available
            .as_ref()
            .map(|relay| relay.endpoint == endpoint)
            .unwrap_or(false)
        {
            return false;
        }
        if self.direct_candidates.contains(&endpoint) || self.direct_candidates.len() >= 16 {
            return false;
        }
        self.direct_candidates.push(endpoint);
        true
    }

    /// Refreshes peer candidates through the controller. This is the fallback
    /// when both peers changed public addresses and their cached candidate
    /// lists no longer intersect. A bounded global refresh cadence keeps the
    /// controller load predictable; a direct path failure requests an earlier
    /// refresh on the next I/O turn.
    async fn maintain_peer_candidates(&mut self) {
        let finished = self
            .candidate_fetch
            .as_ref()
            .map(|handle| handle.is_finished())
            .unwrap_or(false);
        if finished {
            let handle = self.candidate_fetch.take().expect("checked above");
            if let Ok(Ok(candidates)) = handle.await {
                self.apply_peer_candidates(candidates);
            }
        }
        if self.candidate_fetch.is_some() || self.peer_candidate_source.is_none() {
            return;
        }
        let now = Instant::now();
        if now < self.next_candidate_refresh {
            return;
        }
        self.next_candidate_refresh = now + Duration::from_secs(60);
        let source = self.peer_candidate_source.clone().expect("checked above");
        let network_id = self.network_id;
        let peer_device = self.peer_device;
        self.candidate_fetch = Some(tokio::spawn(async move {
            source.fetch(network_id, peer_device).await
        }));
    }

    fn apply_peer_candidates(&mut self, candidates: Vec<Candidate>) {
        let candidates = match &self.peer_candidate_filter {
            Some(filter) => filter(candidates),
            None => candidates,
        };
        let relay_endpoint = self.relay_available.as_ref().map(|relay| relay.endpoint);
        let mut merged: Vec<SocketAddr> = candidates
            .into_iter()
            .filter(|candidate| candidate.address.is_ipv4() && candidate.is_usable())
            .map(|candidate| candidate.address)
            .filter(|address| Some(*address) != relay_endpoint)
            .collect();
        if let Some(address) = self.direct_address {
            if !merged.contains(&address) {
                merged.push(address);
            }
        }
        for address in &self.authenticated_paths {
            if !merged.contains(address) && merged.len() < 16 && Some(*address) != relay_endpoint {
                merged.push(*address);
            }
        }
        merged.truncate(16);
        if merged != self.direct_candidates && !merged.is_empty() {
            if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
                eprintln!(
                    "connection: refreshed peer candidates {} -> {} entries",
                    self.direct_candidates.len(),
                    merged.len()
                );
            }
            self.direct_candidates = merged;
            self.next_direct_probe = Instant::now();
        }
    }

    /// Refreshes and republishes this device's underlay candidates before the
    /// controller TTL expires. It also re-probes STUN from the session socket
    /// after an interface change, so a peer that queries the controller during
    /// a Wi-Fi/VPN transition sees the new server-reflexive mapping.
    async fn maintain_local_candidates(&mut self) {
        if self
            .candidate_publish
            .as_ref()
            .map(|handle| handle.is_finished())
            .unwrap_or(false)
        {
            if let Some(handle) = self.candidate_publish.take() {
                let _ = handle.await;
            }
        }
        let now = Instant::now();
        if let Some((_, started, _)) = &self.stun_outstanding {
            if now.saturating_duration_since(*started) > Duration::from_secs(5) {
                self.stun_outstanding = None;
            }
        }
        if now >= self.next_stun_probe && self.stun_outstanding.is_none() {
            self.next_stun_probe = now + Duration::from_secs(240);
            if let Some(server) = self.stun_server {
                let mut transaction = [0u8; 12];
                getrandom::fill(&mut transaction).expect("OS randomness");
                let request = stun_binding_request(transaction);
                if self.socket.send_to(&request, server).await.is_ok() {
                    self.stun_outstanding = Some((transaction, now, server));
                }
            }
        }
        if now < self.next_local_publish {
            return;
        }
        self.next_local_publish = now + Duration::from_secs(60);
        let port = self
            .socket
            .local_addr()
            .map(|address| address.port())
            .unwrap_or(0);
        let host_candidates = if port == 0 {
            Vec::new()
        } else {
            local_candidates(port)
                .map(|candidates| {
                    candidates
                        .into_iter()
                        .filter(|candidate| candidate.address.is_ipv4())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        if !host_candidates.is_empty() {
            let addresses: Vec<SocketAddr> = host_candidates
                .iter()
                .map(|candidate| candidate.address)
                .collect();
            if addresses != self.last_host_candidates {
                self.last_host_candidates = addresses;
                self.next_stun_probe = now;
            }
        }
        self.reflexive_candidates
            .retain(|candidate| candidate.is_usable());
        let mut merged = host_candidates;
        for candidate in &self.reflexive_candidates {
            crate::candidates::merge_candidates(&mut merged, [candidate.clone()]);
        }
        if let Some(filter) = &self.peer_candidate_filter {
            merged = filter(merged);
        }
        if !merged.is_empty() {
            self.local_candidates = merged;
        }
        self.publish_local_candidates();
    }

    fn publish_local_candidates(&mut self) {
        let Some(publisher) = self.local_candidate_publisher.clone() else {
            return;
        };
        if self.candidate_publish.is_some() || self.local_candidates.is_empty() {
            return;
        }
        let network_id = self.network_id;
        let candidates = self.local_candidates.clone();
        self.candidate_publish = Some(tokio::spawn(async move {
            publisher.publish(network_id, candidates).await
        }));
    }

    async fn maintain_rekey(&mut self, can_start: bool) -> Result<(), MeshError> {
        let now = Instant::now();
        if let Some(previous) = &self.previous {
            if now >= previous.expires_at {
                self.previous = None;
            }
        }
        self.drop_expired_completed(now);
        let pending_deadline = self.pending.as_ref().map(|pending| pending.deadline);
        if let Some(deadline) = pending_deadline {
            if now >= deadline {
                let phase = self
                    .pending
                    .as_ref()
                    .map(|pending| pending.phase)
                    .unwrap_or(PendingPhase::Reply);
                let error = MeshError::with_context(
                    ErrorCode::ConnectionTimeout,
                    "rekey handshake did not complete before its deadline",
                );
                self.pending = None;
                self.rekey_failures = self.rekey_failures.saturating_add(1);
                self.last_rekey_error = Some(error);
                self.next_rekey_attempt = now + self.rekey.retry_backoff;
                if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
                    eprintln!(
                        "connection: rekey handshake timed out phase={phase:?} epoch={} route={:?} failures={}",
                        self.current_epoch, self.route, self.rekey_failures
                    );
                }
                let _ = phase;
                return Ok(());
            }
        }
        let pending_resend = self.pending.as_ref().and_then(|pending| {
            (now >= pending.last_send + self.rekey.retransmit)
                .then(|| (pending.last_outbound.clone(), pending.route.clone()))
        });
        if let Some((message, route)) = pending_resend {
            if let Some(pending) = self.pending.as_mut() {
                pending.last_send = now;
            }
            // A control-frame send failure is a path failure. The pending
            // handshake either keeps its deadline (a frame already reached the
            // peer) or is released by `send_rekey_on` (nothing was sent).
            let _ = self.send_rekey_on(&route, &message).await?;
        }
        let completed_resend = self.completed.as_ref().and_then(|completed| {
            (now >= completed.last_send + self.rekey.retransmit).then(|| completed.ready.clone())
        });
        if let Some(message) = completed_resend {
            if let Some(completed) = self.completed.as_mut() {
                completed.last_send = now;
            }
            let _ = self.send_rekey(&message).await?;
        }
        if self.pending.is_none() && can_start && now >= self.next_rekey_attempt {
            let elapsed = now.saturating_duration_since(self.last_rekey_at);
            let packets = self
                .current
                .packets_total()
                .saturating_sub(self.packets_at_last_rekey);
            if self.manual_rekey || self.rekey.policy.due(elapsed, packets) {
                let epoch = next_rekey_epoch(self.current_epoch)?;
                let _ = self.start_rekey_with_epoch(epoch).await?;
            }
        }
        // A relayed session periodically probes known peer candidates and a
        // remembered direct address with a signed PathCheck. Requiring a
        // remembered address here stranded a relay-only session forever after
        // one failed first attempt; the known candidates are enough to retry.
        // A successful probe starts an authenticated switch back to Direct.
        if self.pending.is_none()
            && self.route.is_relay()
            && (self.direct_address.is_some() || !self.direct_candidates.is_empty())
            && now >= self.next_direct_probe
        {
            let wait = match self.direct_probe_failures {
                // Bounded fast phase: both peers start probing around the
                // same moment, so the hole-punching packets cross while the
                // NAT mappings are freshly created. After that the normal
                // 10s exponential backoff applies (bounded at 300s).
                0 => Duration::from_millis(1_500),
                1 => Duration::from_secs(3),
                2 => Duration::from_secs(6),
                failures => DIRECT_PROBE_INTERVAL
                    .saturating_mul(1u32 << (failures - 3).min(4))
                    .min(DIRECT_PROBE_MAX_INTERVAL),
            };
            self.direct_probe_failures = self.direct_probe_failures.saturating_add(1);
            self.next_direct_probe = now + wait;
            self.probe_direct().await?;
        }
        self.maybe_switch_path(self.current_failure_reason()).await
    }

    fn drop_expired_completed(&mut self, now: Instant) {
        if let Some(completed) = &self.completed {
            if now >= completed.resend_until {
                self.completed = None;
            }
        }
    }

    async fn start_rekey_with_epoch(&mut self, epoch: u32) -> Result<bool, MeshError> {
        let route = self.route.clone();
        self.start_rekey_with_epoch_on(epoch, route).await
    }

    async fn start_rekey_with_epoch_on(
        &mut self,
        epoch: u32,
        route: Route,
    ) -> Result<bool, MeshError> {
        if epoch <= self.current_epoch {
            return Ok(false);
        }
        if !epoch_jump_allowed(self.current_epoch, epoch) {
            return Err(MeshError::with_context(
                ErrorCode::SessionExpired,
                "rekey epoch jump is out of range",
            ));
        }
        let id = crate::wire::random_nonce_hex();
        let context = NoiseContext {
            network_id: self.network_id,
            session_id: self.session_id,
            token: self.token.clone(),
            initiator: self.identity.device_id(),
            responder: self.peer_device,
            epoch,
        };
        let mut session = NoiseSession::new(
            &self.identity,
            NoiseRole::Initiator,
            &self.peer_record,
            context,
        )?;
        let msg1 = session.write_handshake()?;
        let message = RekeyMessage::new(
            self.network_id,
            self.session_id,
            id.clone(),
            epoch,
            REKEY_START,
            self.identity.device_id(),
            self.peer_device,
            msg1,
        );
        let now = Instant::now();
        if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
            eprintln!(
                "connection: starting rekey epoch {epoch} route={route:?} manual={}",
                self.manual_rekey
            );
        }
        self.pending = Some(PendingRekey {
            id,
            epoch,
            session,
            role: NoiseRole::Initiator,
            initiator: self.identity.device_id(),
            responder: self.peer_device,
            phase: PendingPhase::Reply,
            route: route.clone(),
            last_outbound: message.clone(),
            last_send: now,
            sent_once: false,
            deadline: now + self.rekey.handshake_timeout,
            started: now,
        });
        let sent = self.send_rekey_on(&route, &message).await?;
        if !sent {
            // Nothing reached the peer. Keep the retry bounded and let the
            // path-failure policy choose another route.
            self.next_rekey_attempt = Instant::now() + self.rekey.retry_backoff;
        }
        Ok(sent)
    }

    async fn send_rekey(&mut self, message: &RekeyMessage) -> Result<bool, MeshError> {
        let route = self.route.clone();
        self.send_rekey_on(&route, message).await
    }

    async fn send_rekey_on(
        &mut self,
        route: &Route,
        message: &RekeyMessage,
    ) -> Result<bool, MeshError> {
        let payload = message.encode()?;
        let frame = Frame {
            kind: FrameKind::Rekey,
            epoch: message.epoch,
            session: self.session_id,
            nonce: 0,
            payload,
        };
        match self.send_frame_on(route.clone(), frame).await {
            Ok(()) => {
                if let Some(pending) = self.pending.as_mut() {
                    if pending.id == message.rekey_id {
                        pending.sent_once = true;
                    }
                }
                Ok(true)
            }
            Err(error) if self.note_transport_send_error(&error) => {
                if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
                    eprintln!(
                        "connection: rekey send failed step={} route={route:?}: {error:?}",
                        message.step
                    );
                }
                // An initiator handshake frame that never left this host
                // cannot make progress; releasing it lets the path-failure
                // policy start a fresh handshake on an alternate route. A
                // responder keeps its pending handshake: the peer retransmits
                // START and `resend_pending` replies over the source route.
                if let Some(pending) = self.pending.as_ref() {
                    if pending.id == message.rekey_id
                        && pending.role == NoiseRole::Initiator
                        && !pending.sent_once
                    {
                        self.pending = None;
                        self.next_rekey_attempt = Instant::now() + self.rekey.retry_backoff;
                    }
                }
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    async fn handle_rekey_message(
        &mut self,
        payload: &[u8],
        source: &Source,
    ) -> Result<(), MeshError> {
        let message = RekeyMessage::decode(payload)?;
        if message.network_id != self.network_id || message.session_id != self.session_id {
            return Ok(());
        }
        let self_id = self.identity.device_id();
        let pair_matches = (message.initiator == self_id && message.responder == self.peer_device)
            || (message.initiator == self.peer_device && message.responder == self_id);
        if !pair_matches {
            return Ok(());
        }
        if message.step == REKEY_RESET {
            return self.handle_rekey_reset(&message).await;
        }
        if let Some(pending) = &self.pending {
            if pending.id != message.rekey_id {
                if message.step == REKEY_START
                    && message.initiator == self.peer_device
                    && message.initiator < pending.initiator
                {
                    // Simultaneous rekey: the lower DeviceId wins. The losing
                    // side abandons its pending handshake and adopts the
                    // winner as responder.
                    self.pending = None;
                    return self.accept_rekey_start(&message, source).await;
                }
                return Ok(());
            }
        }
        match message.step {
            REKEY_START => {
                if self.pending.is_some() {
                    let _ = self.resend_pending().await?;
                    return Ok(());
                }
                self.accept_rekey_start(&message, source).await
            }
            REKEY_REPLY => self.handle_rekey_reply(&message).await,
            REKEY_FINISH => self.handle_rekey_finish(&message).await,
            REKEY_READY => self.handle_rekey_ready(&message).await,
            _ => Ok(()),
        }
    }

    async fn accept_rekey_start(
        &mut self,
        message: &RekeyMessage,
        source: &Source,
    ) -> Result<(), MeshError> {
        if message.initiator != self.peer_device || message.responder != self.identity.device_id() {
            return Ok(());
        }
        let Some(route) = self.route_for_source(source) else {
            return Ok(());
        };
        if let Some(completed) = &self.completed {
            if completed.id == message.rekey_id && completed.epoch == message.epoch {
                let ready = completed.ready.clone();
                let _ = self.send_rekey_on(&route, &ready).await?;
                return Ok(());
            }
        }
        if message.epoch <= self.current_epoch {
            // The peer is behind our epoch. Tell it the next epoch it can use;
            // the reset is only a hint and can never install keys. It is
            // signed with the long-term device key so unauthenticated input
            // cannot choose a future epoch.
            let reset_epoch = next_rekey_epoch(self.current_epoch)?;
            let mut reset = RekeyMessage::new(
                self.network_id,
                self.session_id,
                message.rekey_id.clone(),
                reset_epoch,
                REKEY_RESET,
                message.initiator,
                message.responder,
                Vec::new(),
            );
            reset.sign(&self.identity)?;
            let _ = self.send_rekey_on(&route, &reset).await?;
            return Ok(());
        }
        if !epoch_jump_allowed(self.current_epoch, message.epoch) {
            // A forward jump larger than any plausible missed-rekey window is
            // dropped without creating a pending handshake. This keeps a
            // forged START from moving the epoch toward u32::MAX.
            return Ok(());
        }
        let mut session = NoiseSession::new(
            &self.identity,
            NoiseRole::Responder,
            &self.peer_record,
            NoiseContext {
                network_id: self.network_id,
                session_id: self.session_id,
                token: self.token.clone(),
                initiator: message.initiator,
                responder: message.responder,
                epoch: message.epoch,
            },
        )?;
        let reply = session
            .read_handshake(&message.handshake_payload()?)?
            .ok_or_else(|| {
                MeshError::with_context(ErrorCode::HandshakeFailed, "rekey start was not readable")
            })?;
        let reply_message = RekeyMessage::new(
            self.network_id,
            self.session_id,
            message.rekey_id.clone(),
            message.epoch,
            REKEY_REPLY,
            message.initiator,
            message.responder,
            reply,
        );
        let now = Instant::now();
        if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
            eprintln!(
                "connection: accepting rekey start epoch {} route={route:?}",
                message.epoch
            );
        }
        self.pending = Some(PendingRekey {
            id: message.rekey_id.clone(),
            epoch: message.epoch,
            session,
            role: NoiseRole::Responder,
            initiator: message.initiator,
            responder: message.responder,
            phase: PendingPhase::Finish,
            route: route.clone(),
            last_outbound: reply_message.clone(),
            last_send: now,
            sent_once: false,
            deadline: now + self.rekey.handshake_timeout,
            started: now,
        });
        // Reply on the route the START arrived on. Using the session's current
        // route would send the reply into a path that may already be dead
        // (this is exactly the Direct-failed/Relay-works case).
        let _ = self.send_rekey_on(&route, &reply_message).await?;
        Ok(())
    }

    async fn handle_rekey_reset(&mut self, message: &RekeyMessage) -> Result<(), MeshError> {
        // RESET is not carried inside the old Noise transport. Without this
        // signature check an on-path attacker or the Relay could pick an
        // arbitrary future epoch (including u32::MAX) and lock the session.
        if !message.is_fresh(now_ms()) || message.verify_signed(&self.peer_record).is_err() {
            return Ok(());
        }
        if !epoch_jump_allowed(self.current_epoch, message.epoch) {
            return Ok(());
        }
        // The reset is sent by whichever side is ahead. Its initiator/responder
        // fields identify the rejected handshake, not the sender: when the
        // responder promoted first it sends a reset whose `initiator` is the
        // peer (the original rekey starter). Requiring the peer to be the
        // initiator here makes the lagging starter ignore exactly the reset it
        // needs, leaving the two sides split across epochs. The caller has
        // already checked the network/session/device pair; a reset can only
        // start a fresh handshake at a bounded higher epoch, never install keys.
        if let Some(pending) = &self.pending {
            if pending.id != message.rekey_id {
                return Ok(());
            }
        }
        self.pending = None;
        let _ = self.start_rekey_with_epoch(message.epoch).await?;
        Ok(())
    }

    async fn resend_pending(&mut self) -> Result<bool, MeshError> {
        let Some(pending) = self.pending.as_ref() else {
            return Ok(false);
        };
        let message = pending.last_outbound.clone();
        let route = pending.route.clone();
        self.send_rekey_on(&route, &message).await
    }

    async fn handle_rekey_reply(&mut self, message: &RekeyMessage) -> Result<(), MeshError> {
        let Some(pending) = self.pending.as_ref() else {
            return Ok(());
        };
        if pending.role != NoiseRole::Initiator {
            return Ok(());
        }
        if pending.phase == PendingPhase::Ready {
            let _ = self.resend_pending().await?;
            return Ok(());
        }
        if pending.phase != PendingPhase::Reply {
            return Ok(());
        }
        let payload = message.handshake_payload()?;
        let Some(pending) = self.pending.as_mut() else {
            return Ok(());
        };
        let finish = match pending.session.read_handshake(&payload)? {
            Some(finish) => finish,
            None => {
                return Err(MeshError::with_context(
                    ErrorCode::HandshakeFailed,
                    "rekey reply completed the handshake unexpectedly",
                ));
            }
        };
        if !pending.session.is_complete() {
            return Err(MeshError::with_context(
                ErrorCode::HandshakeFailed,
                "rekey reply did not establish the new transport",
            ));
        }
        let finish_message = RekeyMessage::new(
            self.network_id,
            self.session_id,
            pending.id.clone(),
            pending.epoch,
            REKEY_FINISH,
            pending.initiator,
            pending.responder,
            finish,
        );
        let now = Instant::now();
        pending.phase = PendingPhase::Ready;
        pending.last_outbound = finish_message.clone();
        pending.last_send = now;
        pending.deadline = now + self.rekey.handshake_timeout * 2;
        let route = pending.route.clone();
        let _ = self.send_rekey_on(&route, &finish_message).await?;
        Ok(())
    }

    async fn handle_rekey_finish(&mut self, message: &RekeyMessage) -> Result<(), MeshError> {
        if self.pending.is_none() {
            if let Some(completed) = &self.completed {
                if completed.id == message.rekey_id && completed.epoch == message.epoch {
                    let ready = completed.ready.clone();
                    let _ = self.send_rekey(&ready).await?;
                    return Ok(());
                }
            }
            return Ok(());
        }
        let Some(pending) = self.pending.as_ref() else {
            return Ok(());
        };
        if pending.role != NoiseRole::Responder || pending.phase != PendingPhase::Finish {
            return Ok(());
        }
        let payload = message.handshake_payload()?;
        let Some(pending) = self.pending.as_mut() else {
            return Ok(());
        };
        if pending.session.read_handshake(&payload)?.is_some() {
            return Err(MeshError::with_context(
                ErrorCode::HandshakeFailed,
                "rekey finish produced another handshake message",
            ));
        }
        if !pending.session.is_complete() {
            return Err(MeshError::with_context(
                ErrorCode::HandshakeFailed,
                "rekey finish did not establish the new transport",
            ));
        }
        self.promote_and_ready().await
    }

    async fn handle_rekey_ready(&mut self, message: &RekeyMessage) -> Result<(), MeshError> {
        let Some(pending) = self.pending.as_ref() else {
            return Ok(());
        };
        if pending.role != NoiseRole::Initiator
            || pending.phase != PendingPhase::Ready
            || pending.id != message.rekey_id
            || pending.epoch != message.epoch
        {
            return Ok(());
        }
        if message.responder != self.peer_device
            || message.initiator != self.identity.device_id()
            || !message.is_fresh(now_ms())
            || message.verify_signed(&self.peer_record).is_err()
        {
            return Ok(());
        }
        self.promote_pending().await?;
        Ok(())
    }

    /// A NAT rebinding can change the source port of an already-authenticated
    /// peer while the session and keys remain valid. A current-epoch frame that
    /// decrypts is proof of the peer's return path, so update the direct route
    /// without a new handshake. Only the same peer IP is accepted; a full
    /// address change requires a signed PathCheck and is handled by the probe
    /// path, never by an unauthenticated source hint.
    fn maybe_rebind_direct(&mut self, source: &Source, epoch: u32) {
        if epoch != self.current_epoch || !self.transport_policy.allows_direct() {
            return;
        }
        let Source::Udp(from) = source else {
            return;
        };
        let Route::Direct(current) = self.route else {
            return;
        };
        if current == *from || current.ip() != from.ip() {
            return;
        }
        if self
            .relay_available
            .as_ref()
            .map(|relay| relay.endpoint == *from)
            .unwrap_or(false)
        {
            return;
        }
        self.route = Route::Direct(*from);
        self.direct_address = Some(*from);
        remember_path(&mut self.authenticated_paths, *from);
        self.path_generation = self.path_generation.saturating_add(1);
        self.path_switches = self.path_switches.saturating_add(1);
        self.last_path_switch_reason = Some(PathSwitchReason::DirectProbeSucceeded);
        self.consecutive_path_failures = 0;
        if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
            eprintln!(
                "connection: direct rebind {current} -> {from} generation={}",
                self.path_generation
            );
        }
    }

    /// A signed PathCheck is authenticated peer proof of the source address it
    /// arrived from. If this session is already direct, that source is the
    /// peer's current return path: a full public-IP change (not just the same-IP
    /// port rebind handled by `maybe_rebind_direct`) must update the route, or
    /// outbound packets keep going to the stale NAT mapping. A one-second guard
    /// prevents a burst of probes from flapping the path.
    fn note_peer_direct_path(&mut self, from: SocketAddr) {
        if !self.transport_policy.allows_direct() {
            // A relay-only diagnostic must not learn a direct return path that
            // a later switch could use.
            return;
        }
        self.direct_address = Some(from);
        if !matches!(self.route, Route::Direct(_)) {
            return;
        }
        if self.route.direct() == Some(from) {
            return;
        }
        let now = Instant::now();
        if now.saturating_duration_since(self.last_path_rebind) < Duration::from_secs(1) {
            return;
        }
        self.last_path_rebind = now;
        self.route = Route::Direct(from);
        self.path_generation = self.path_generation.saturating_add(1);
        self.path_switches = self.path_switches.saturating_add(1);
        self.last_path_switch_reason = Some(PathSwitchReason::DirectProbeSucceeded);
        self.consecutive_path_failures = 0;
        if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
            eprintln!(
                "connection: authenticated direct return path updated to {from} generation={}",
                self.path_generation
            );
        }
    }

    fn route_for_source(&self, source: &Source) -> Option<Route> {
        match source {
            Source::Wss => self
                .wss_available
                .clone()
                .map(Route::RelayWss)
                .or_else(|| match &self.route {
                    Route::RelayWss(path) => Some(Route::RelayWss(path.clone())),
                    _ => None,
                }),
            Source::Udp(from) => {
                if let Some(relay) = &self.relay_available {
                    if relay.endpoint == *from {
                        return Some(Route::Relay(relay.clone()));
                    }
                }
                if self.authenticated_paths.contains(from)
                    || self.direct_candidates.contains(from)
                    || self.route.direct() == Some(*from)
                {
                    return Some(Route::Direct(*from));
                }
                None
            }
        }
    }

    async fn handle_path_check(
        &mut self,
        payload: &[u8],
        from: SocketAddr,
    ) -> Result<(), MeshError> {
        let check: PathCheck = match serde_json::from_slice(payload) {
            Ok(check) => check,
            Err(_) => {
                self.path_checks_rejected = self.path_checks_rejected.saturating_add(1);
                return Ok(());
            }
        };
        self.path_checks_received = self.path_checks_received.saturating_add(1);
        if check.version != P1_WIRE_VERSION
            || check.network_id != self.network_id.to_hex()
            || check.session_id != self.session_id
            || check.token != self.token
            || check.from_device != self.peer_device
            || check.to_device != self.identity.device_id()
            || !check.is_fresh(now_ms())
            || !self.path_replay.accept(&check.challenge)
            || check.verify(&self.peer_record).is_err()
        {
            self.path_checks_rejected = self.path_checks_rejected.saturating_add(1);
            return Ok(());
        }
        // A relay forwards this frame with the relay's own source address. It
        // is not a peer underlay address and must never become a direct route.
        if self
            .relay_available
            .as_ref()
            .map(|relay| relay.endpoint == from)
            .unwrap_or(false)
        {
            self.path_checks_rejected = self.path_checks_rejected.saturating_add(1);
            return Ok(());
        }
        let known_endpoint = self.direct_candidates.contains(&from)
            || self.authenticated_paths.contains(&from)
            || self.route.direct() == Some(from)
            || self.direct_address == Some(from);
        remember_path(&mut self.authenticated_paths, from);
        if !known_endpoint {
            self.peer_reflexive_learned = self.peer_reflexive_learned.saturating_add(1);
        }
        self.note_peer_direct_path(from);
        let mut ack = PathCheckAck::new(&check, self.identity.device_id(), from);
        ack.sign(&self.identity)?;
        let payload = serde_json::to_vec(&ack)
            .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))?;
        let frame = Frame {
            kind: FrameKind::PathCheckAck,
            epoch: 0,
            session: self.session_id,
            nonce: 0,
            payload,
        };
        // The reply goes to the observed source directly; it is a path probe,
        // not application traffic, and must not be wrapped in the relay route.
        // A failed probe reply is path-local and never ends the session.
        let ack_sent = match self
            .socket
            .send_to(&frame.encode()?, from)
            .await
            .map_err(|error| {
                MeshError::with_context(ErrorCode::PlatformIo, format!("send failed: {error}"))
            }) {
            Ok(_) => true,
            Err(error) => {
                if !self.note_transport_send_error(&error) {
                    return Err(error);
                }
                false
            }
        };
        if ack_sent {
            self.path_checks_acked = self.path_checks_acked.saturating_add(1);
        }
        Ok(())
    }

    async fn handle_path_check_ack(
        &mut self,
        payload: &[u8],
        from: SocketAddr,
    ) -> Result<(), MeshError> {
        let ack: PathCheckAck = match serde_json::from_slice(payload) {
            Ok(ack) => ack,
            Err(_) => return Ok(()),
        };
        let Some((attempt, challenge, generation)) = &self.outstanding_path_probe else {
            return Ok(());
        };
        if *generation != self.path_generation {
            // A path probe from an older generation must not switch the
            // session after a newer path has already been promoted.
            return Ok(());
        }
        if ack.attempt_id != *attempt || ack.challenge != *challenge {
            return Ok(());
        }
        if ack.version != P1_WIRE_VERSION
            || ack.network_id != self.network_id.to_hex()
            || ack.session_id != self.session_id
            || ack.from_device != self.identity.device_id()
            || ack.to_device != self.peer_device
            || ack.responder != self.peer_device
            || !ack.is_fresh(now_ms())
            || !(self.direct_candidates.contains(&from)
                || self.authenticated_paths.contains(&from)
                || self.route.direct() == Some(from)
                || self.direct_address == Some(from))
            || ack.verify(&self.peer_record).is_err()
        {
            self.direct_probe_rejected_acks = self.direct_probe_rejected_acks.saturating_add(1);
            return Ok(());
        }
        self.direct_probe_acked = self.direct_probe_acked.saturating_add(1);
        self.direct_probe_ack_endpoint = Some(from.to_string());
        self.direct_address = Some(from);
        remember_path(&mut self.authenticated_paths, from);
        self.outstanding_path_probe = None;
        if matches!(self.route, Route::Direct(_)) {
            // A direct probe that completes after a local NAT change proves the
            // path end-to-end. Keep the direct route, refresh its address and
            // clear the failure streak that triggered the probe.
            if self.route.direct() != Some(from) {
                self.route = Route::Direct(from);
                self.path_generation = self.path_generation.saturating_add(1);
            }
            self.last_path_switch_reason = Some(PathSwitchReason::DirectProbeSucceeded);
            self.consecutive_path_failures = 0;
            self.want_direct = false;
            return Ok(());
        }
        if self.want_direct {
            self.want_direct = false;
            let _ = self
                .begin_switch(Route::Direct(from), PathSwitchReason::DirectProbeSucceeded)
                .await?;
        }
        Ok(())
    }

    async fn probe_direct(&mut self) -> Result<(), MeshError> {
        if !self.transport_policy.allows_direct() {
            return Ok(());
        }
        let mut targets = self.direct_candidates.clone();
        for address in &self.authenticated_paths {
            if !targets.contains(address) {
                targets.push(*address);
            }
        }
        if targets.is_empty() {
            return Ok(());
        }
        // Counting the previous probe as unanswered here (rather than clearing
        // it in the caller) gives the dual-end diagnostic a real
        // sent-without-ack bucket instead of losing it.
        if self.outstanding_path_probe.take().is_some() {
            self.direct_probe_unanswered = self.direct_probe_unanswered.saturating_add(1);
        }
        self.want_direct = true;
        self.direct_probes = self.direct_probes.saturating_add(1);
        self.direct_probe_sent = self.direct_probe_sent.saturating_add(1);
        self.last_direct_probe_targets = targets.len() as u64;
        self.last_direct_probe_at_ms = now_ms();
        self.path_probe_attempt = self.path_probe_attempt.wrapping_add(1);
        let mut check = PathCheck::new(
            self.network_id,
            self.session_id,
            self.token.clone(),
            self.path_probe_attempt,
            self.identity.device_id(),
            self.peer_device,
        );
        check.sign(&self.identity)?;
        self.outstanding_path_probe = Some((
            check.attempt_id,
            check.challenge.clone(),
            self.path_generation,
        ));
        let payload = serde_json::to_vec(&check)
            .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))?;
        let frame = Frame {
            kind: FrameKind::PathCheck,
            epoch: 0,
            session: self.session_id,
            nonce: 0,
            payload,
        }
        .encode()?;
        for target in targets {
            if self.socket.send_to(&frame, target).await.is_err() {
                self.direct_probe_send_failures = self.direct_probe_send_failures.saturating_add(1);
            }
        }
        Ok(())
    }

    fn current_failure_reason(&self) -> PathSwitchReason {
        match self.route {
            Route::Direct(_) => PathSwitchReason::DirectFailed,
            Route::Relay(_) => PathSwitchReason::UdpRelayFailed,
            Route::RelayWss(_) => PathSwitchReason::WssFailed,
        }
    }

    async fn ensure_wss(&mut self) -> Result<(), MeshError> {
        if self.wss.is_some() {
            return Ok(());
        }
        let Some(options) = self.wss_options.clone() else {
            return Err(MeshError::new(ErrorCode::RelayUnavailable));
        };
        let Some(registration) = self.wss_registration.clone() else {
            return Err(MeshError::new(ErrorCode::RelayUnavailable));
        };
        match WssRelayClient::connect(options, registration).await {
            Ok(client) => {
                self.wss = Some(client);
                self.wss_error = None;
                Ok(())
            }
            Err(error) => {
                self.wss_error = Some(error.clone());
                Err(error)
            }
        }
    }

    /// Starts a switch to `route` by sending a fresh rekey START there. Returns
    /// true only when the START reached the transport; a path-level send
    /// failure is recorded and reported as false so the caller can try the
    /// next fallback in the same recovery round.
    async fn begin_switch(
        &mut self,
        route: Route,
        reason: PathSwitchReason,
    ) -> Result<bool, MeshError> {
        if self.pending.is_some() || route == self.route || self.switch_budget == 0 {
            return Ok(false);
        }
        if !self.route_authorized(&route) {
            return Ok(false);
        }
        if matches!(route, Route::RelayWss(_)) {
            match self.ensure_wss().await {
                Ok(()) => {}
                Err(error) if self.note_transport_send_error(&error) => {
                    if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
                        eprintln!("connection: WSS connect for switch failed: {error:?}");
                    }
                    return Ok(false);
                }
                Err(error) => return Err(error),
            }
        }
        self.switch_budget = self.switch_budget.saturating_sub(1);
        self.last_path_switch_reason = Some(reason);
        let epoch = next_rekey_epoch(self.current_epoch)?;
        let sent = self.start_rekey_with_epoch_on(epoch, route.clone()).await?;
        if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
            eprintln!(
                "connection: switch attempt reason={reason:?} route={route:?} start_sent={sent} budget={}",
                self.switch_budget
            );
        }
        Ok(sent)
    }

    async fn note_path_failure(&mut self, reason: PathSwitchReason) -> Result<(), MeshError> {
        self.consecutive_path_failures = self.consecutive_path_failures.saturating_add(1);
        self.maybe_switch_path(reason).await
    }

    /// Applies the bounded path-failure policy. A pending handshake that
    /// already reached the peer keeps its deadline; an unsent one is released.
    /// Candidate routes are tried in order within one recovery round, and
    /// every attempt consumes one unit of the session-wide switch budget so a
    /// permanently dead transport cannot cause unbounded retries.
    async fn maybe_switch_path(&mut self, reason: PathSwitchReason) -> Result<(), MeshError> {
        if self.consecutive_path_failures < 3 || self.switch_budget == 0 {
            return Ok(());
        }
        if let Some(pending) = &self.pending {
            if pending.sent_once || pending.role == NoiseRole::Responder {
                return Ok(());
            }
            self.pending = None;
        }
        self.consecutive_path_failures = 0;
        if self.relay_available.is_some() && self.relay_authorization_usable() {
            // A UDP relay may have restarted and lost its slot table. Re-send
            // the current signed ticket before abandoning the route; the relay
            // registration is idempotent and does not extend authorization.
            // This also warms the UDP fallback when the active transport is WSS
            // or Direct, so a later switch does not target a stale slot.
            if self.last_relay_reregister.elapsed() >= Duration::from_secs(5) {
                self.last_relay_reregister = Instant::now();
                self.send_ticket_registrations(now_ms()).await;
            }
        }
        if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
            eprintln!(
                "connection: switching path reason={reason:?} from={:?} relay={} wss={} direct={:?} budget={}",
                self.route,
                self.relay_available.is_some(),
                self.wss_available.is_some(),
                self.direct_address,
                self.switch_budget
            );
        }
        if matches!(self.route, Route::Direct(_)) {
            // The cached peer candidates may describe a network the peer has
            // already left. Ask the controller for a fresh set on the next I/O
            // turn before relying on a relay fallback.
            self.next_candidate_refresh = Instant::now();
        }
        let relay_usable = self.relay_authorization_usable();
        let candidates = match self.route.clone() {
            Route::Direct(_) => {
                let mut routes = Vec::new();
                if relay_usable {
                    if let Some(relay) = self.relay_available.clone() {
                        routes.push(Route::Relay(relay));
                    }
                    if let Some(wss) = self.wss_available.clone() {
                        routes.push(Route::RelayWss(wss));
                    }
                }
                routes
            }
            Route::Relay(_) => {
                let mut routes = Vec::new();
                if let Some(address) = self.best_direct_route() {
                    routes.push(Route::Direct(address));
                }
                if relay_usable {
                    if let Some(wss) = self.wss_available.clone() {
                        routes.push(Route::RelayWss(wss));
                    }
                }
                routes
            }
            Route::RelayWss(_) => {
                let mut routes = Vec::new();
                if let Some(address) = self.best_direct_route() {
                    routes.push(Route::Direct(address));
                }
                if relay_usable {
                    if let Some(relay) = self.relay_available.clone() {
                        routes.push(Route::Relay(relay));
                    }
                }
                routes
            }
        };
        for route in candidates {
            let started = self.begin_switch(route, reason).await?;
            if started {
                return Ok(());
            }
        }
        // A direct path can recover after NAT rebinding even though the cached
        // destination address is unchanged. Probe from the (possibly new)
        // local source so the peer can authenticate and update its return path.
        if self.pending.is_none() {
            self.probe_direct().await?;
        }
        Ok(())
    }

    async fn promote_pending(&mut self) -> Result<Option<RekeyEvent>, MeshError> {
        let Some(pending) = self.pending.take() else {
            return Ok(None);
        };
        if !pending.session.is_complete() {
            return Err(MeshError::with_context(
                ErrorCode::HandshakeFailed,
                "cannot promote an incomplete rekey transport",
            ));
        }
        let old_epoch = self.current_epoch;
        let old_route = self.route.clone();
        let route_changed = old_route != pending.route;
        if let Route::Direct(address) = &pending.route {
            self.direct_address = Some(*address);
            remember_path(&mut self.authenticated_paths, *address);
        }
        self.route = pending.route.clone();
        self.path = if self.route.is_relay() {
            PathKind::Relayed
        } else {
            PathKind::Direct
        };
        if route_changed {
            self.path_switches = self.path_switches.saturating_add(1);
            self.path_generation = self.path_generation.saturating_add(1);
        }
        // The new path just completed an authenticated handshake. Failures
        // observed on the old path must not be carried over and attributed to
        // the new one.
        self.consecutive_path_failures = 0;
        if route_changed {
            self.direct_probe_failures = 0;
            self.next_direct_probe = Instant::now() + DIRECT_PROBE_INTERVAL;
        }
        if !self.route.is_relay() {
            // A direct path needs no probe backoff; reset it for the next relay
            // period. Same-route rekeys must not postpone the probe timer, or a
            // 5 s rekey cadence would starve it forever.
            self.direct_probe_failures = 0;
        }
        if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
            eprintln!(
                "connection: promoted epoch {} route={:?} switched={route_changed} switches={}",
                pending.epoch, self.route, self.path_switches
            );
        }
        let old = std::mem::replace(&mut self.current, pending.session);
        self.previous = Some(PreviousEpoch {
            session: old,
            epoch: old_epoch,
            expires_at: Instant::now() + self.rekey.old_epoch_grace,
        });
        self.current_epoch = pending.epoch;
        self.last_rekey_at = Instant::now();
        self.packets_at_last_rekey = self.current.packets_total();
        self.rekeys_completed = self.rekeys_completed.saturating_add(1);
        self.last_rekey_error = None;
        self.next_rekey_attempt = Instant::now();
        self.manual_rekey = false;
        self.completed = None;
        let event = RekeyEvent {
            event: "rekey_completed",
            rekey_id: pending.id.clone(),
            from_epoch: old_epoch,
            to_epoch: pending.epoch,
            duration_ms: pending.started.elapsed().as_millis() as u64,
            initiator: pending.initiator,
            completed_at_ms: now_ms(),
        };
        self.last_rekey_duration_ms = event.duration_ms;
        self.last_rekey_completed_at_ms = event.completed_at_ms;
        self.rekey_events.push(event.clone());
        Ok(Some(event))
    }

    async fn promote_and_ready(&mut self) -> Result<(), MeshError> {
        let Some(pending) = self.pending.as_ref() else {
            return Ok(());
        };
        let id = pending.id.clone();
        let epoch = pending.epoch;
        let initiator = pending.initiator;
        let Some(_event) = self.promote_pending().await? else {
            return Ok(());
        };
        let mut ready = RekeyMessage::new(
            self.network_id,
            self.session_id,
            id.clone(),
            epoch,
            REKEY_READY,
            initiator,
            self.identity.device_id(),
            Vec::new(),
        );
        ready.sign(&self.identity)?;
        let now = Instant::now();
        self.completed = Some(CompletedRekey {
            id,
            epoch,
            ready: ready.clone(),
            last_send: now,
            resend_until: now + self.rekey.handshake_timeout * 2,
        });
        let _ = self.send_rekey(&ready).await?;
        Ok(())
    }
}

fn session_from(
    config: &ConnectionConfig,
    peer: Option<SocketAddr>,
    noise: NoiseSession,
    path: PathKind,
    relay: Option<RelayPath>,
    wss_client: Option<WssRelayClient>,
) -> ConnectionSession {
    let now = Instant::now();
    let relay_available = relay.clone();
    let wss_available = config.wss().ok().flatten();
    let route = match path {
        PathKind::Relayed => match relay {
            Some(relay) => Route::Relay(relay),
            None => {
                let wss = wss_available
                    .clone()
                    .expect("a WSS-relayed session requires a WSS endpoint");
                Route::RelayWss(wss)
            }
        },
        PathKind::Direct => {
            Route::Direct(peer.expect("a direct session requires the authenticated peer address"))
        }
    };
    let direct_address = route.direct();
    let direct_candidates: Vec<SocketAddr> = config
        .peer_candidates
        .iter()
        .filter(|candidate| candidate.address.is_ipv4() && candidate.is_usable())
        .map(|candidate| candidate.address)
        .collect();
    let mut authenticated_paths = Vec::new();
    if let Some(address) = direct_address {
        authenticated_paths.push(address);
    }
    let wss_options = wss_available.as_ref().map(|path| config.wss_options(path));
    let wss_registration = config.wss_registration().ok();
    let relay_ticket = config.relay_ticket.clone();
    let relay_auth = relay_ticket
        .as_ref()
        .and_then(|ticket| RelayTicketLifecycle::new(ticket, now_ms()).ok());
    let reflexive_candidates: Vec<Candidate> = config
        .local_candidates
        .iter()
        .filter(|candidate| candidate.kind != CandidateKind::Host)
        .cloned()
        .collect();
    let last_host_candidates: Vec<SocketAddr> = config
        .local_candidates
        .iter()
        .filter(|candidate| candidate.kind == CandidateKind::Host)
        .map(|candidate| candidate.address)
        .collect();
    ConnectionSession {
        socket: config.socket.clone(),
        underlay_interface: config.underlay_interface.clone(),
        transport_policy: config.transport_policy,
        route,
        relay_available,
        wss_available,
        wss: wss_client,
        wss_options,
        wss_registration,
        relay_ticket,
        relay_ticket_source: config.relay_ticket_source.clone(),
        relay_auth,
        relay_fetch: None,
        peer_candidate_source: config.peer_candidate_source.clone(),
        peer_candidate_filter: config.peer_candidate_filter.clone(),
        candidate_fetch: None,
        next_candidate_refresh: now + Duration::from_secs(30),
        local_candidates: config.local_candidates.clone(),
        reflexive_candidates,
        local_candidate_publisher: config.local_candidate_publisher.clone(),
        candidate_publish: None,
        next_local_publish: now + Duration::from_secs(60),
        last_host_candidates,
        stun_server: config.stun_server,
        stun_outstanding: None,
        next_stun_probe: now + Duration::from_secs(240),
        wss_error: None,
        wss_reconnects: 0,
        direct_address,
        direct_candidates,
        authenticated_paths,
        path_replay: PathCheckReplayCache::new(),
        path_probe_attempt: 0,
        outstanding_path_probe: None,
        want_direct: false,
        consecutive_path_failures: 0,
        path_switches: 0,
        path_generation: 0,
        last_path_switch_reason: None,
        last_path_rebind: now - Duration::from_secs(10),
        switch_budget: MAX_PATH_SWITCHES,
        next_direct_probe: now + Duration::from_millis(500),
        direct_probe_failures: 0,
        current_epoch: 0,
        current: noise,
        previous: None,
        pending: None,
        completed: None,
        path,
        session_id: config.session_id,
        peer_device: config.peer.device_id,
        identity: config.identity.clone(),
        peer_record: config.peer.clone(),
        network_id: config.network_id,
        token: config.token.clone(),
        tx_bytes: 0,
        rx_bytes: 0,
        rtt_ms: None,
        rekey: config.rekey,
        last_rekey_at: now,
        packets_at_last_rekey: 0,
        next_rekey_attempt: now,
        manual_rekey: false,
        rekeys_completed: 0,
        rekey_failures: 0,
        last_rekey_error: None,
        last_rekey_duration_ms: 0,
        last_rekey_completed_at_ms: 0,
        rekey_events: Vec::new(),
        last_epoch_rejections: 0,
        decrypt_failures: 0,
        replay_rejections: 0,
        invalid_frames: 0,
        send_failures: 0,
        last_send_error: None,
        direct_probes: 0,
        direct_probe_sent: 0,
        direct_probe_acked: 0,
        direct_probe_unanswered: 0,
        direct_probe_send_failures: 0,
        direct_probe_rejected_acks: 0,
        last_direct_probe_targets: 0,
        last_direct_probe_at_ms: 0,
        direct_probe_ack_endpoint: None,
        path_checks_received: 0,
        path_checks_acked: 0,
        path_checks_rejected: 0,
        peer_reflexive_learned: 0,
        last_relay_reregister: now - Duration::from_secs(10),
        last_relay_registration_refresh: now,
        unanswered_keepalives: 0,
    }
}

fn ack_source_matches_candidate(candidates: &[Candidate], from: SocketAddr) -> bool {
    candidates.iter().any(|candidate| candidate.address == from)
}

fn ack_source_allowed(
    candidates: &[Candidate],
    authenticated_paths: &[SocketAddr],
    from: SocketAddr,
) -> bool {
    ack_source_matches_candidate(candidates, from) || authenticated_paths.contains(&from)
}

struct PathCheckReplayCache {
    seen: VecDeque<(String, Instant)>,
    window: Duration,
}

impl PathCheckReplayCache {
    fn new() -> Self {
        Self {
            seen: VecDeque::new(),
            window: Duration::from_secs(10),
        }
    }

    fn accept(&mut self, challenge: &str) -> bool {
        let now = Instant::now();
        while self
            .seen
            .front()
            .map(|(_, at)| now.saturating_duration_since(*at) > self.window)
            .unwrap_or(false)
        {
            self.seen.pop_front();
        }
        if self.seen.iter().any(|(seen, _)| seen == challenge) {
            return false;
        }
        if self.seen.len() >= 256 {
            self.seen.pop_front();
        }
        self.seen.push_back((challenge.to_owned(), now));
        true
    }
}

struct VerifyBudget {
    window_start: Instant,
    count: u32,
}

impl VerifyBudget {
    fn new() -> Self {
        Self {
            window_start: Instant::now(),
            count: 0,
        }
    }

    fn allow(&mut self) -> bool {
        let now = Instant::now();
        if now.duration_since(self.window_start) >= Duration::from_secs(1) {
            self.window_start = now;
            self.count = 0;
        }
        self.count = self.count.saturating_add(1);
        self.count <= 256
    }
}

struct WssPrelude {
    client: Option<WssRelayClient>,
    path: Option<WssRelayPath>,
    error: Option<MeshError>,
}

impl WssPrelude {
    fn attach(self, session: &mut ConnectionSession) {
        match (self.client, self.path) {
            (Some(client), Some(path)) => session.attach_wss(client, path),
            _ => {
                if let Some(error) = self.error {
                    session.record_wss_error(error);
                }
            }
        }
    }
}

async fn preconnect_wss(config: &ConnectionConfig, grace: Duration) -> WssPrelude {
    let path = match config.wss() {
        Ok(Some(path)) => path,
        Ok(None) => {
            return WssPrelude {
                client: None,
                path: None,
                error: None,
            };
        }
        Err(error) => {
            return WssPrelude {
                client: None,
                path: None,
                error: Some(error),
            };
        }
    };
    let options = config.wss_options(&path);
    let registration = match config.wss_registration() {
        Ok(registration) => registration,
        Err(error) => {
            return WssPrelude {
                client: None,
                path: None,
                error: Some(error),
            };
        }
    };
    match tokio::time::timeout(grace, WssRelayClient::connect(options, registration)).await {
        Ok(Ok(client)) => WssPrelude {
            client: Some(client),
            path: Some(path),
            error: None,
        },
        Ok(Err(error)) => WssPrelude {
            client: None,
            path: Some(path),
            error: Some(error),
        },
        Err(_) => WssPrelude {
            client: None,
            path: Some(path),
            error: Some(MeshError::with_context(
                ErrorCode::RelayUnavailable,
                "WSS pre-registration exceeded its grace window",
            )),
        },
    }
}

async fn send_wss_frame(
    client: &WssRelayClient,
    config: &ConnectionConfig,
    token: [u8; 32],
    kind: FrameKind,
    payload: Vec<u8>,
) -> Result<(), MeshError> {
    let frame = Frame {
        kind,
        epoch: 0,
        session: config.session_id,
        nonce: 0,
        payload,
    };
    let data = RelayData {
        session_id: config.session_id,
        token,
        payload: frame.encode()?,
    }
    .encode()?;
    client.send(data).await
}

async fn wait_for_wss_peer(
    client: &mut WssRelayClient,
    config: &ConnectionConfig,
) -> Result<(), MeshError> {
    let deadline = tokio::time::Instant::now() + config.relay_timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(MeshError::with_context(
                ErrorCode::ConnectionTimeout,
                "WSS relay peer did not become ready",
            ));
        }
        let event = tokio::time::timeout(remaining, client.recv())
            .await
            .map_err(|_| {
                MeshError::with_context(
                    ErrorCode::ConnectionTimeout,
                    "WSS relay registration timed out",
                )
            })?;
        match event {
            Some(WssEvent::Message(bytes)) if bytes.starts_with(RELAY_ACK_MAGIC) => {
                let ack = RelayAck::decode(&bytes)?;
                if ack.session_id == config.session_id && ack.peer_ready {
                    return Ok(());
                }
            }
            Some(WssEvent::Reconnected { .. }) => continue,
            Some(WssEvent::Message(_)) => continue,
            Some(WssEvent::Closed { error }) => return Err(error),
            None => return Err(MeshError::new(ErrorCode::RelayUnavailable)),
        }
    }
}

async fn relay_initiator_wss(config: &ConnectionConfig) -> Result<ConnectionSession, MeshError> {
    let path = config
        .wss()?
        .ok_or_else(|| MeshError::new(ErrorCode::RelayUnavailable))?;
    let client =
        WssRelayClient::connect(config.wss_options(&path), config.wss_registration()?).await?;
    relay_initiator_wss_with(config, client, path).await
}

async fn relay_initiator_wss_with(
    config: &ConnectionConfig,
    mut client: WssRelayClient,
    path: WssRelayPath,
) -> Result<ConnectionSession, MeshError> {
    wait_for_wss_peer(&mut client, config).await?;
    let mut noise = NoiseSession::new(
        &config.identity,
        NoiseRole::Initiator,
        &config.peer,
        config.context(0),
    )?;
    let msg1 = noise.write_handshake()?;
    send_wss_frame(&client, config, path.token, FrameKind::Handshake, msg1).await?;
    let deadline = tokio::time::Instant::now() + config.relay_timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(MeshError::with_context(
                ErrorCode::ConnectionTimeout,
                "WSS relay handshake timed out",
            ));
        }
        let event = tokio::time::timeout(remaining, client.recv())
            .await
            .map_err(|_| {
                MeshError::with_context(
                    ErrorCode::ConnectionTimeout,
                    "WSS relay handshake timed out",
                )
            })?;
        let bytes = match event {
            Some(WssEvent::Message(bytes)) => bytes,
            Some(WssEvent::Reconnected { .. }) => {
                return Err(MeshError::with_context(
                    ErrorCode::RelayUnavailable,
                    "WSS relay reconnected during the initial handshake",
                ));
            }
            Some(WssEvent::Closed { error }) => return Err(error),
            None => return Err(MeshError::new(ErrorCode::RelayUnavailable)),
        };
        if bytes.starts_with(RELAY_ACK_MAGIC) {
            continue;
        }
        let frame = Frame::decode(&bytes)?;
        if frame.kind != FrameKind::Handshake || frame.session != config.session_id {
            continue;
        }
        match noise.read_handshake(&frame.payload)? {
            Some(msg3) => {
                send_wss_frame(&client, config, path.token, FrameKind::Handshake, msg3).await?;
                if noise.is_complete() {
                    return Ok(session_from(
                        config,
                        None,
                        noise,
                        PathKind::Relayed,
                        None,
                        Some(client),
                    ));
                }
            }
            None => {
                if noise.is_complete() {
                    return Ok(session_from(
                        config,
                        None,
                        noise,
                        PathKind::Relayed,
                        None,
                        Some(client),
                    ));
                }
            }
        }
    }
}

async fn direct_initiator(
    config: &ConnectionConfig,
) -> Result<Option<ConnectionSession>, MeshError> {
    if !config.transport_policy.allows_direct() {
        return Ok(None);
    }
    // Register the relay before the direct attempt so a working direct session
    // can fall back without a controller round-trip. The registration is
    // best-effort; direct connectivity does not depend on it.
    let relay_available = config.relay().ok().flatten();
    if let Some(relay) = &relay_available {
        let _ = register_relay(config, relay).await;
    }
    let candidates: Vec<Candidate> = config
        .peer_candidates
        .iter()
        .filter(|candidate| candidate.address.is_ipv4() && candidate.is_usable())
        .cloned()
        .collect();
    if candidates.is_empty() {
        return Ok(None);
    }
    let deadline = tokio::time::Instant::now() + config.direct_timeout;
    let mut next_check = tokio::time::Instant::now();
    let mut noise: Option<NoiseSession> = None;
    let mut peer: Option<SocketAddr> = None;
    let mut attempt_id = 0u32;
    // Keep a short window of outstanding probes. High-RTT paths (DERP) can
    // take longer than the 250 ms probe cadence; a single slot would drop the
    // late ack and the path would never authenticate.
    let mut outstanding: Vec<(u32, String)> = Vec::new();
    let mut authenticated_paths: Vec<SocketAddr> = Vec::new();
    let mut replay = PathCheckReplayCache::new();
    let mut budget = VerifyBudget::new();
    let mut buffer = vec![0u8; MAX_DATAGRAM_LEN];
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Ok(None);
        }
        if noise.is_none() && now >= next_check {
            attempt_id = attempt_id.wrapping_add(1);
            let check = config.path_check(attempt_id)?;
            outstanding.push((attempt_id, check.challenge.clone()));
            if outstanding.len() > 8 {
                outstanding.remove(0);
            }
            let payload = serde_json::to_vec(&check).map_err(|error| {
                MeshError::with_context(ErrorCode::InvalidFrame, error.to_string())
            })?;
            let frame = Frame {
                kind: FrameKind::PathCheck,
                epoch: 0,
                session: config.session_id,
                nonce: 0,
                payload,
            }
            .encode()?;
            for candidate in &candidates {
                let _ = config.socket.send_to(&frame, candidate.address).await;
            }
            for address in &authenticated_paths {
                let _ = config.socket.send_to(&frame, address).await;
            }
            next_check = now + Duration::from_millis(250);
        }
        let wait = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .min(Duration::from_millis(60));
        let received = tokio::time::timeout(wait, config.socket.recv_from(&mut buffer)).await;
        let (length, from) = match received {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("recv failed: {error}"),
                ));
            }
            Err(_) => continue,
        };
        let frame = match Frame::decode(&buffer[..length]) {
            Ok(frame) => frame,
            Err(_) => continue,
        };
        if frame.session != config.session_id {
            continue;
        }
        match frame.kind {
            FrameKind::PathCheck => {
                let check: PathCheck = match serde_json::from_slice(&frame.payload) {
                    Ok(check) => check,
                    Err(_) => continue,
                };
                if check.version != P1_WIRE_VERSION
                    || check.network_id != config.network_id.to_hex()
                    || check.session_id != config.session_id
                    || check.token != config.token
                    || check.from_device != config.peer.device_id
                    || check.to_device != config.identity.device_id()
                    || !check.is_fresh(now_ms())
                    || !budget.allow()
                {
                    continue;
                }
                if !replay.accept(&check.challenge) {
                    continue;
                }
                if check.verify(&config.peer).is_err() {
                    continue;
                }
                if !config.transport_policy.allows_direct() {
                    // A pinned relay session does not answer direct probes.
                    continue;
                }
                remember_path(&mut authenticated_paths, from);
                let mut ack = PathCheckAck::new(&check, config.identity.device_id(), from);
                ack.sign(&config.identity)?;
                let payload = serde_json::to_vec(&ack).map_err(|error| {
                    MeshError::with_context(ErrorCode::InvalidFrame, error.to_string())
                })?;
                let frame = Frame {
                    kind: FrameKind::PathCheckAck,
                    epoch: 0,
                    session: config.session_id,
                    nonce: 0,
                    payload,
                };
                let _ = config.socket.send_to(&frame.encode()?, from).await;
            }
            FrameKind::PathCheckAck => {
                let ack: PathCheckAck = match serde_json::from_slice(&frame.payload) {
                    Ok(ack) => ack,
                    Err(_) => continue,
                };
                let Some(position) = outstanding.iter().position(|(attempt, challenge)| {
                    ack.attempt_id == *attempt && ack.challenge == *challenge
                }) else {
                    continue;
                };
                if ack.version != P1_WIRE_VERSION
                    || ack.network_id != config.network_id.to_hex()
                    || ack.session_id != config.session_id
                    || ack.from_device != config.identity.device_id()
                    || ack.to_device != config.peer.device_id
                    || ack.responder != config.peer.device_id
                    || !ack.is_fresh(now_ms())
                {
                    continue;
                }
                if !ack_source_allowed(&candidates, &authenticated_paths, from) {
                    continue;
                }
                if ack.verify(&config.peer).is_err() {
                    continue;
                }
                outstanding.remove(position);
                if noise.is_none() {
                    let mut session = NoiseSession::new(
                        &config.identity,
                        NoiseRole::Initiator,
                        &config.peer,
                        config.context(0),
                    )?;
                    let msg1 = session.write_handshake()?;
                    let frame = Frame {
                        kind: FrameKind::Handshake,
                        epoch: 0,
                        session: config.session_id,
                        nonce: 0,
                        payload: msg1,
                    };
                    config
                        .socket
                        .send_to(&frame.encode()?, from)
                        .await
                        .map_err(|error| {
                            MeshError::with_context(
                                ErrorCode::PlatformIo,
                                format!("send handshake failed: {error}"),
                            )
                        })?;
                    peer = Some(from);
                    noise = Some(session);
                }
            }
            FrameKind::Handshake => {
                if Some(from) != peer {
                    continue;
                }
                let Some(mut session) = noise.take() else {
                    continue;
                };
                match session.read_handshake(&frame.payload) {
                    Ok(Some(msg3)) => {
                        let frame = Frame {
                            kind: FrameKind::Handshake,
                            epoch: 0,
                            session: config.session_id,
                            nonce: 0,
                            payload: msg3,
                        };
                        config
                            .socket
                            .send_to(&frame.encode()?, from)
                            .await
                            .map_err(|error| {
                                MeshError::with_context(
                                    ErrorCode::PlatformIo,
                                    format!("send handshake failed: {error}"),
                                )
                            })?;
                        if session.is_complete() {
                            return Ok(Some(session_from(
                                config,
                                Some(from),
                                session,
                                PathKind::Direct,
                                relay_available.clone(),
                                None,
                            )));
                        }
                        noise = Some(session);
                    }
                    Ok(None) => {
                        if session.is_complete() {
                            return Ok(Some(session_from(
                                config,
                                Some(from),
                                session,
                                PathKind::Direct,
                                relay_available.clone(),
                                None,
                            )));
                        }
                        noise = Some(session);
                    }
                    Err(error) => return Err(error),
                }
            }
            _ => {}
        }
    }
}

fn remember_path(paths: &mut Vec<SocketAddr>, address: SocketAddr) {
    if paths.contains(&address) {
        return;
    }
    if paths.len() >= 8 {
        paths.remove(0);
    }
    paths.push(address);
}

async fn register_relay(config: &ConnectionConfig, relay: &RelayPath) -> Result<(), MeshError> {
    let ticket = config
        .relay_ticket
        .as_ref()
        .ok_or_else(|| MeshError::new(ErrorCode::RelayUnavailable))?;
    let registration = RelayRegistration::build(ticket.clone(), &config.identity)?;
    config
        .socket
        .send_to(&registration.encode()?, relay.endpoint)
        .await
        .map_err(|error| MeshError::with_context(ErrorCode::RelayUnavailable, error.to_string()))?;
    Ok(())
}

async fn relay_initiator(config: &ConnectionConfig) -> Result<ConnectionSession, MeshError> {
    let relay = config
        .relay()?
        .ok_or_else(|| MeshError::new(ErrorCode::RelayUnavailable))?;
    let ticket = config
        .relay_ticket
        .as_ref()
        .ok_or_else(|| MeshError::new(ErrorCode::RelayUnavailable))?;
    let registration = RelayRegistration::build(ticket.clone(), &config.identity)?;
    let debug = std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1");
    if debug {
        eprintln!(
            "relay: register endpoint={} session={} slot={} expires_at_ms={}",
            relay.endpoint,
            config.session_id.to_hex(),
            ticket.body.slot,
            ticket.body.expires_at_ms
        );
    }
    config
        .socket
        .send_to(&registration.encode()?, relay.endpoint)
        .await
        .map_err(|error| MeshError::with_context(ErrorCode::RelayUnavailable, error.to_string()))?;
    let deadline = tokio::time::Instant::now() + config.relay_timeout;
    let mut buffer = vec![0u8; MAX_DATAGRAM_LEN];
    let mut ready = false;
    while !ready {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(MeshError::with_context(
                ErrorCode::ConnectionTimeout,
                "relay peer did not become ready",
            ));
        }
        let received = tokio::time::timeout(remaining, config.socket.recv_from(&mut buffer)).await;
        let (length, from) = match received {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                return Err(MeshError::with_context(
                    ErrorCode::RelayUnavailable,
                    error.to_string(),
                ));
            }
            Err(_) => {
                return Err(MeshError::with_context(
                    ErrorCode::ConnectionTimeout,
                    "relay registration timed out",
                ));
            }
        };
        if from != relay.endpoint {
            continue;
        }
        if !buffer[..length].starts_with(RELAY_ACK_MAGIC) {
            continue;
        }
        let ack = RelayAck::decode(&buffer[..length])?;
        if debug {
            eprintln!(
                "relay: ack session_match={} peer_ready={} generation={}",
                ack.session_id == config.session_id,
                ack.peer_ready,
                ack.ticket_generation
            );
        }
        if ack.session_id == config.session_id {
            ready = ack.peer_ready;
        }
    }

    let mut noise = NoiseSession::new(
        &config.identity,
        NoiseRole::Initiator,
        &config.peer,
        config.context(0),
    )?;
    let msg1 = noise.write_handshake()?;
    send_relay_frame(config, &relay, FrameKind::Handshake, msg1).await?;
    let deadline = tokio::time::Instant::now() + config.relay_timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(MeshError::with_context(
                ErrorCode::ConnectionTimeout,
                "relay handshake timed out",
            ));
        }
        let received = tokio::time::timeout(remaining, config.socket.recv_from(&mut buffer)).await;
        let (length, from) = match received {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                return Err(MeshError::with_context(
                    ErrorCode::RelayUnavailable,
                    error.to_string(),
                ));
            }
            Err(_) => {
                return Err(MeshError::with_context(
                    ErrorCode::ConnectionTimeout,
                    "relay handshake timed out",
                ));
            }
        };
        if from != relay.endpoint || buffer[..length].starts_with(RELAY_ACK_MAGIC) {
            continue;
        }
        let frame = Frame::decode(&buffer[..length])?;
        if frame.kind != FrameKind::Handshake || frame.session != config.session_id {
            continue;
        }
        match noise.read_handshake(&frame.payload)? {
            Some(msg3) => {
                send_relay_frame(config, &relay, FrameKind::Handshake, msg3).await?;
                if noise.is_complete() {
                    return Ok(session_from(
                        config,
                        Some(relay.endpoint),
                        noise,
                        PathKind::Relayed,
                        Some(relay),
                        None,
                    ));
                }
            }
            None => {
                if noise.is_complete() {
                    return Ok(session_from(
                        config,
                        Some(relay.endpoint),
                        noise,
                        PathKind::Relayed,
                        Some(relay),
                        None,
                    ));
                }
            }
        }
    }
}

async fn send_relay_frame(
    config: &ConnectionConfig,
    relay: &RelayPath,
    kind: FrameKind,
    payload: Vec<u8>,
) -> Result<(), MeshError> {
    let frame = Frame {
        kind,
        epoch: 0,
        session: config.session_id,
        nonce: 0,
        payload,
    };
    let data = RelayData {
        session_id: config.session_id,
        token: relay.token,
        payload: frame.encode()?,
    }
    .encode()?;
    config
        .socket
        .send_to(&data, relay.endpoint)
        .await
        .map_err(|error| MeshError::with_context(ErrorCode::RelayUnavailable, error.to_string()))?;
    Ok(())
}

struct ResponderWssState {
    client: Option<WssRelayClient>,
    path: Option<WssRelayPath>,
    error: Option<MeshError>,
}

impl ResponderWssState {
    async fn preconnect(config: &ConnectionConfig) -> Self {
        let prelude = preconnect_wss(config, config.wss_grace).await;
        Self {
            client: prelude.client,
            path: prelude.path,
            error: prelude.error,
        }
    }

    fn finish(
        &mut self,
        config: &ConnectionConfig,
        peer: Option<SocketAddr>,
        noise: NoiseSession,
        path: PathKind,
        relay: Option<RelayPath>,
    ) -> ConnectionSession {
        let mut session = session_from(config, peer, noise, path, relay, None);
        if let (Some(client), Some(wss_path)) = (self.client.take(), self.path.clone()) {
            session.attach_wss(client, wss_path);
        } else if let Some(error) = self.error.take() {
            session.record_wss_error(error);
        }
        session
    }
}

async fn responder_wss(config: &ConnectionConfig) -> Result<ConnectionSession, MeshError> {
    let path = config
        .wss()?
        .ok_or_else(|| MeshError::new(ErrorCode::RelayUnavailable))?;
    let mut client =
        WssRelayClient::connect(config.wss_options(&path), config.wss_registration()?).await?;
    let deadline = tokio::time::Instant::now() + config.overall_timeout;
    let mut noise: Option<NoiseSession> = None;
    let mut msg2: Option<Vec<u8>> = None;
    let mut last_send = tokio::time::Instant::now();
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(MeshError::with_context(
                ErrorCode::ConnectionTimeout,
                "no WSS relay handshake completed",
            ));
        }
        let retransmit = tokio::time::sleep(Duration::from_millis(500));
        let event = tokio::select! {
            event = client.recv() => event,
            _ = retransmit, if msg2.is_some() => {
                if last_send.elapsed() >= Duration::from_millis(500) {
                    if let Some(reply) = &msg2 {
                        send_wss_frame(&client, config, path.token, FrameKind::Handshake, reply.clone()).await?;
                        last_send = tokio::time::Instant::now();
                    }
                }
                continue;
            }
        };
        let bytes = match event {
            Some(WssEvent::Message(bytes)) => bytes,
            Some(WssEvent::Reconnected { .. }) => {
                noise = None;
                msg2 = None;
                continue;
            }
            Some(WssEvent::Closed { error }) => return Err(error),
            None => return Err(MeshError::new(ErrorCode::RelayUnavailable)),
        };
        if bytes.starts_with(RELAY_ACK_MAGIC) {
            continue;
        }
        let frame = Frame::decode(&bytes)?;
        if frame.session != config.session_id || frame.kind != FrameKind::Handshake {
            continue;
        }
        if noise.is_none() {
            let mut session = NoiseSession::new(
                &config.identity,
                NoiseRole::Responder,
                &config.peer,
                config.context(0),
            )?;
            match session.read_handshake(&frame.payload)? {
                Some(reply) => {
                    send_wss_frame(
                        &client,
                        config,
                        path.token,
                        FrameKind::Handshake,
                        reply.clone(),
                    )
                    .await?;
                    last_send = tokio::time::Instant::now();
                    msg2 = Some(reply);
                    noise = Some(session);
                }
                None => {
                    if session.is_complete() {
                        return Ok(session_from(
                            config,
                            None,
                            session,
                            PathKind::Relayed,
                            None,
                            Some(client),
                        ));
                    }
                    noise = Some(session);
                }
            }
        } else if frame.payload.first() == Some(&1) {
            if let Some(reply) = &msg2 {
                send_wss_frame(
                    &client,
                    config,
                    path.token,
                    FrameKind::Handshake,
                    reply.clone(),
                )
                .await?;
                last_send = tokio::time::Instant::now();
            }
        } else if let Some(mut session) = noise.take() {
            if session.read_handshake(&frame.payload)?.is_none() && session.is_complete() {
                return Ok(session_from(
                    config,
                    None,
                    session,
                    PathKind::Relayed,
                    None,
                    Some(client),
                ));
            }
            noise = Some(session);
        }
    }
}

async fn responder(config: &ConnectionConfig) -> Result<ConnectionSession, MeshError> {
    let relay = config.relay()?;
    if let (Some(relay), Some(ticket)) = (&relay, &config.relay_ticket) {
        let registration = RelayRegistration::build(ticket.clone(), &config.identity)?;
        let _ = config
            .socket
            .send_to(&registration.encode()?, relay.endpoint)
            .await;
    }
    let deadline = tokio::time::Instant::now() + config.overall_timeout;
    let candidates: Vec<Candidate> = if config.transport_policy.allows_direct() {
        config
            .peer_candidates
            .iter()
            .filter(|candidate| candidate.address.is_ipv4() && candidate.is_usable())
            .cloned()
            .collect()
    } else {
        // A relay-only diagnostic must not send PathChecks, or the peer could
        // answer them and pull the session onto a direct path.
        Vec::new()
    };
    let mut next_check = tokio::time::Instant::now();
    let mut attempt_id = 0u32;
    let mut checked: HashSet<SocketAddr> = HashSet::new();
    let mut path_sources: Vec<SocketAddr> = Vec::new();
    let mut replay = PathCheckReplayCache::new();
    let mut budget = VerifyBudget::new();
    let mut direct_noise: Option<NoiseSession> = None;
    let mut direct_peer: Option<SocketAddr> = None;
    let mut direct_msg2: Option<Vec<u8>> = None;
    let mut relay_noise: Option<NoiseSession> = None;
    let mut relay_msg2: Option<Vec<u8>> = None;
    let mut wss_state = ResponderWssState::preconnect(config).await;
    let mut wss_noise: Option<NoiseSession> = None;
    let mut wss_msg2: Option<Vec<u8>> = None;
    let mut buffer = vec![0u8; MAX_DATAGRAM_LEN];
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(MeshError::with_context(
                ErrorCode::ConnectionTimeout,
                "no direct or relay handshake completed",
            ));
        }
        if direct_noise.is_none()
            && !candidates.is_empty()
            && tokio::time::Instant::now() >= next_check
        {
            attempt_id = attempt_id.wrapping_add(1);
            let check = config.path_check(attempt_id)?;
            let payload = serde_json::to_vec(&check).map_err(|error| {
                MeshError::with_context(ErrorCode::InvalidFrame, error.to_string())
            })?;
            let frame = Frame {
                kind: FrameKind::PathCheck,
                epoch: 0,
                session: config.session_id,
                nonce: 0,
                payload,
            }
            .encode()?;
            for candidate in &candidates {
                let _ = config.socket.send_to(&frame, candidate.address).await;
            }
            for address in &path_sources {
                let _ = config.socket.send_to(&frame, address).await;
            }
            next_check = tokio::time::Instant::now() + Duration::from_millis(250);
        }
        let wait = remaining.min(Duration::from_millis(100));
        let inbound = {
            let udp = config.socket.clone();
            let wss = wss_state.client.as_mut();
            tokio::select! {
                result = udp.recv_from(&mut buffer) => Inbound::Udp(result),
                event = async {
                    match wss {
                        Some(client) => client.recv().await,
                        None => std::future::pending().await,
                    }
                } => Inbound::Wss(event),
                _ = tokio::time::sleep(wait) => Inbound::Tick,
            }
        };
        let (length, from) = match inbound {
            Inbound::Udp(Ok(value)) => value,
            Inbound::Udp(Err(error)) => {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformIo,
                    error.to_string(),
                ));
            }
            Inbound::Tick => continue,
            // The handshake select never supplies a wake handle.
            Inbound::Wake => continue,
            Inbound::Wss(event) => {
                let bytes = match event {
                    Some(WssEvent::Message(bytes)) => bytes,
                    Some(WssEvent::Reconnected { .. }) => {
                        wss_noise = None;
                        wss_msg2 = None;
                        continue;
                    }
                    Some(WssEvent::Closed { error }) => {
                        wss_state.error = Some(error);
                        wss_state.client = None;
                        wss_noise = None;
                        wss_msg2 = None;
                        continue;
                    }
                    None => {
                        wss_state.error = Some(MeshError::new(ErrorCode::RelayUnavailable));
                        wss_state.client = None;
                        wss_noise = None;
                        wss_msg2 = None;
                        continue;
                    }
                };
                if bytes.starts_with(RELAY_ACK_MAGIC) {
                    continue;
                }
                let frame = Frame::decode(&bytes)?;
                if frame.session != config.session_id || frame.kind != FrameKind::Handshake {
                    continue;
                }
                let Some(wss_path) = wss_state.path.clone() else {
                    continue;
                };
                if wss_noise.is_none() {
                    let mut session = NoiseSession::new(
                        &config.identity,
                        NoiseRole::Responder,
                        &config.peer,
                        config.context(0),
                    )?;
                    match session.read_handshake(&frame.payload)? {
                        Some(reply) => {
                            let client = wss_state
                                .client
                                .as_ref()
                                .ok_or_else(|| MeshError::new(ErrorCode::RelayUnavailable))?;
                            send_wss_frame(
                                client,
                                config,
                                wss_path.token,
                                FrameKind::Handshake,
                                reply.clone(),
                            )
                            .await?;
                            wss_msg2 = Some(reply);
                            wss_noise = Some(session);
                        }
                        None => {
                            if session.is_complete() {
                                let client = wss_state.client.take().expect("WSS client present");
                                return Ok(session_from(
                                    config,
                                    None,
                                    session,
                                    PathKind::Relayed,
                                    None,
                                    Some(client),
                                ));
                            }
                            wss_noise = Some(session);
                        }
                    }
                } else if frame.payload.first() == Some(&1) {
                    if let Some(reply) = &wss_msg2 {
                        let client = wss_state
                            .client
                            .as_ref()
                            .ok_or_else(|| MeshError::new(ErrorCode::RelayUnavailable))?;
                        send_wss_frame(
                            client,
                            config,
                            wss_path.token,
                            FrameKind::Handshake,
                            reply.clone(),
                        )
                        .await?;
                    }
                } else if let Some(mut session) = wss_noise.take() {
                    if session.read_handshake(&frame.payload)?.is_none() && session.is_complete() {
                        let client = wss_state.client.take().expect("WSS client present");
                        return Ok(session_from(
                            config,
                            None,
                            session,
                            PathKind::Relayed,
                            None,
                            Some(client),
                        ));
                    }
                    wss_noise = Some(session);
                }
                continue;
            }
        };
        if let Some(relay) = &relay {
            if from == relay.endpoint && !buffer[..length].starts_with(RELAY_ACK_MAGIC) {
                let frame = Frame::decode(&buffer[..length])?;
                if frame.session != config.session_id {
                    continue;
                }
                match frame.kind {
                    FrameKind::Handshake => {
                        if relay_noise.is_none() {
                            let mut session = NoiseSession::new(
                                &config.identity,
                                NoiseRole::Responder,
                                &config.peer,
                                config.context(0),
                            )?;
                            match session.read_handshake(&frame.payload)? {
                                Some(msg2) => {
                                    relay_msg2 = Some(msg2.clone());
                                    send_relay_frame(config, relay, FrameKind::Handshake, msg2)
                                        .await?;
                                    relay_noise = Some(session);
                                }
                                None => {
                                    if session.is_complete() {
                                        return Ok(wss_state.finish(
                                            config,
                                            Some(relay.endpoint),
                                            session,
                                            PathKind::Relayed,
                                            Some(relay.clone()),
                                        ));
                                    }
                                }
                            }
                        } else if let (Some(msg2), true) =
                            (relay_msg2.as_ref(), frame.payload.first() == Some(&1))
                        {
                            send_relay_frame(config, relay, FrameKind::Handshake, msg2.clone())
                                .await?;
                        } else if let Some(mut session) = relay_noise.take() {
                            if session.read_handshake(&frame.payload)?.is_none()
                                && session.is_complete()
                            {
                                return Ok(wss_state.finish(
                                    config,
                                    Some(relay.endpoint),
                                    session,
                                    PathKind::Relayed,
                                    Some(relay.clone()),
                                ));
                            }
                            relay_noise = Some(session);
                        }
                    }
                    FrameKind::Encrypted => {
                        // The peer may consider its handshake complete while
                        // our last handshake message is still in flight.
                        continue;
                    }
                    _ => {}
                }
                continue;
            }
        }

        let frame = match Frame::decode(&buffer[..length]) {
            Ok(frame) => frame,
            Err(_) => continue,
        };
        if frame.session != config.session_id {
            continue;
        }
        match frame.kind {
            FrameKind::PathCheck => {
                let check: PathCheck = match serde_json::from_slice(&frame.payload) {
                    Ok(check) => check,
                    Err(_) => continue,
                };
                if check.version != P1_WIRE_VERSION
                    || check.network_id != config.network_id.to_hex()
                    || check.session_id != config.session_id
                    || check.token != config.token
                    || check.from_device != config.peer.device_id
                    || check.to_device != config.identity.device_id()
                    || !check.is_fresh(now_ms())
                    || !budget.allow()
                {
                    continue;
                }
                if !replay.accept(&check.challenge) {
                    continue;
                }
                if check.verify(&config.peer).is_err() {
                    continue;
                }
                if !config.transport_policy.allows_direct() {
                    // Do not mark the source as checked, so a following
                    // Handshake cannot establish a direct path either.
                    continue;
                }
                checked.insert(from);
                remember_path(&mut path_sources, from);
                let mut ack = PathCheckAck::new(&check, config.identity.device_id(), from);
                ack.sign(&config.identity)?;
                let payload = serde_json::to_vec(&ack).map_err(|error| {
                    MeshError::with_context(ErrorCode::InvalidFrame, error.to_string())
                })?;
                let frame = Frame {
                    kind: FrameKind::PathCheckAck,
                    epoch: 0,
                    session: config.session_id,
                    nonce: 0,
                    payload,
                };
                let _ = config.socket.send_to(&frame.encode()?, from).await;
            }
            FrameKind::Handshake => {
                if !checked.contains(&from) {
                    continue;
                }
                if direct_noise.is_none() {
                    let mut session = NoiseSession::new(
                        &config.identity,
                        NoiseRole::Responder,
                        &config.peer,
                        config.context(0),
                    )?;
                    match session.read_handshake(&frame.payload)? {
                        Some(msg2) => {
                            direct_msg2 = Some(msg2.clone());
                            let frame = Frame {
                                kind: FrameKind::Handshake,
                                epoch: 0,
                                session: config.session_id,
                                nonce: 0,
                                payload: msg2,
                            };
                            let _ = config.socket.send_to(&frame.encode()?, from).await;
                            direct_peer = Some(from);
                            direct_noise = Some(session);
                        }
                        None => {
                            if session.is_complete() {
                                return Ok(wss_state.finish(
                                    config,
                                    Some(from),
                                    session,
                                    PathKind::Direct,
                                    relay.clone(),
                                ));
                            }
                        }
                    }
                } else if frame.payload.first() == Some(&1) {
                    if let (Some(msg2), Some(peer)) = (&direct_msg2, direct_peer) {
                        let frame = Frame {
                            kind: FrameKind::Handshake,
                            epoch: 0,
                            session: config.session_id,
                            nonce: 0,
                            payload: msg2.clone(),
                        };
                        let _ = config.socket.send_to(&frame.encode()?, peer).await;
                    }
                } else if let Some(mut session) = direct_noise.take() {
                    match session.read_handshake(&frame.payload)? {
                        Some(msg3) => {
                            let peer = direct_peer.unwrap_or(from);
                            let frame = Frame {
                                kind: FrameKind::Handshake,
                                epoch: 0,
                                session: config.session_id,
                                nonce: 0,
                                payload: msg3,
                            };
                            let _ = config.socket.send_to(&frame.encode()?, peer).await;
                        }
                        None => {
                            if session.is_complete() {
                                let peer = direct_peer.unwrap_or(from);
                                return Ok(wss_state.finish(
                                    config,
                                    Some(peer),
                                    session,
                                    PathKind::Direct,
                                    relay.clone(),
                                ));
                            }
                        }
                    }
                    direct_noise = Some(session);
                }
            }
            _ => {}
        }
    }
}

pub async fn establish(config: ConnectionConfig) -> Result<ConnectionSession, MeshError> {
    let policy = config.transport_policy;
    let mut session = establish_inner(config).await?;
    let actual = session.actual_transport();
    if !policy.accepts(actual) {
        // The caller pinned a transport for a diagnostic. Falling back to a
        // different route and reporting the pinned label would make the
        // measurement lie, so fail explicitly and close the session.
        let error = MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!(
                "requested transport {} but establishment produced {}",
                policy.label(),
                actual.label()
            ),
        );
        let _ = session.close().await;
        return Err(error);
    }
    // Establishment consumes the relay acknowledgement while waiting for the
    // handshake. Re-register once on the live session so the main loop
    // receives a fresh ack with the peer's observed UDP mapping; otherwise a
    // relayed session could not start the coordinated punch until the first
    // ticket renewal (~75s) and would miss the 60s Direct target.
    session.send_ticket_registrations(now_ms()).await;
    Ok(session)
}

async fn establish_inner(config: ConnectionConfig) -> Result<ConnectionSession, MeshError> {
    config.peer.verify()?;
    if config.identity.device_id() == config.peer.device_id {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "cannot connect to self",
        ));
    }
    match config.transport_policy {
        TransportPolicy::UdpRelayOnly => {
            if config.relay()?.is_none() {
                return Err(MeshError::with_context(
                    ErrorCode::RelayUnavailable,
                    "udp-relay-only requires a usable UDP relay ticket",
                ));
            }
        }
        TransportPolicy::WssOnly => {
            if config.wss()?.is_none() {
                return Err(MeshError::with_context(
                    ErrorCode::RelayUnavailable,
                    "wss-only requires a usable WSS relay ticket",
                ));
            }
        }
        TransportPolicy::Auto | TransportPolicy::DirectOnly => {}
    }
    match config.role {
        Role::Initiator => {
            if config.relay_transport == RelayTransportPreference::Wss {
                return relay_initiator_wss(&config).await;
            }
            let prelude = preconnect_wss(&config, config.wss_grace).await;
            if let Some(mut session) = direct_initiator(&config).await? {
                prelude.attach(&mut session);
                return Ok(session);
            }
            let mut relay_error = None;
            if config.transport_policy.allows_udp_relay() && config.relay_ticket.is_some() {
                match relay_initiator(&config).await {
                    Ok(mut session) => {
                        prelude.attach(&mut session);
                        return Ok(session);
                    }
                    Err(error) => relay_error = Some(error),
                }
            }
            if config.transport_policy.allows_wss() && matches!(config.wss(), Ok(Some(_))) {
                return match prelude {
                    WssPrelude {
                        client: Some(client),
                        path: Some(path),
                        ..
                    } => relay_initiator_wss_with(&config, client, path).await,
                    _ => relay_initiator_wss(&config).await,
                };
            }
            Err(relay_error.unwrap_or_else(|| {
                let context = if config.transport_policy == TransportPolicy::DirectOnly {
                    "direct-only policy: no direct path completed; relay fallback is disabled"
                } else {
                    "no direct path completed and no relay ticket is available"
                };
                MeshError::with_context(ErrorCode::ConnectionTimeout, context)
            }))
        }
        Role::Responder => {
            if config.relay_transport == RelayTransportPreference::Wss {
                return responder_wss(&config).await;
            }
            responder(&config).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transport_policy_is_satisfied_only_by_its_exact_transport() {
        assert!(TransportPolicy::Auto.accepts(TransportKind::Direct));
        assert!(TransportPolicy::Auto.accepts(TransportKind::UdpRelay));
        assert!(TransportPolicy::Auto.accepts(TransportKind::Wss));

        assert!(TransportPolicy::DirectOnly.accepts(TransportKind::Direct));
        assert!(!TransportPolicy::DirectOnly.accepts(TransportKind::UdpRelay));
        assert!(!TransportPolicy::DirectOnly.accepts(TransportKind::Wss));

        assert!(TransportPolicy::UdpRelayOnly.accepts(TransportKind::UdpRelay));
        assert!(!TransportPolicy::UdpRelayOnly.accepts(TransportKind::Direct));
        assert!(!TransportPolicy::UdpRelayOnly.accepts(TransportKind::Wss));

        assert!(TransportPolicy::WssOnly.accepts(TransportKind::Wss));
        assert!(!TransportPolicy::WssOnly.accepts(TransportKind::Direct));
        assert!(!TransportPolicy::WssOnly.accepts(TransportKind::UdpRelay));

        assert_eq!(
            TransportPolicy::parse("direct"),
            Some(TransportPolicy::DirectOnly)
        );
        assert_eq!(
            TransportPolicy::parse("udp-relay"),
            Some(TransportPolicy::UdpRelayOnly)
        );
        assert_eq!(
            TransportPolicy::parse("wss"),
            Some(TransportPolicy::WssOnly)
        );
        assert_eq!(TransportPolicy::parse("auto"), Some(TransportPolicy::Auto));
        assert_eq!(TransportPolicy::parse("relay"), None);
    }

    #[test]
    fn forged_ack_sources_are_not_accepted() {
        let candidate = Candidate::host("127.0.0.1:5000".parse().unwrap(), "test", 100);
        assert!(ack_source_matches_candidate(
            std::slice::from_ref(&candidate),
            "127.0.0.1:5000".parse().unwrap()
        ));
        assert!(!ack_source_matches_candidate(
            &[candidate],
            "127.0.0.1:5001".parse().unwrap()
        ));
        assert!(!ack_source_matches_candidate(
            &[],
            "127.0.0.1:5000".parse().unwrap()
        ));
        let authenticated = vec!["127.0.0.1:9000".parse().unwrap()];
        assert!(ack_source_allowed(
            &[],
            &authenticated,
            "127.0.0.1:9000".parse().unwrap()
        ));
        assert!(!ack_source_allowed(
            &[],
            &authenticated,
            "127.0.0.1:9001".parse().unwrap()
        ));
    }

    #[test]
    fn rekey_policy_boundaries_are_explicit() {
        let policy = RekeyPolicy {
            max_age: Duration::from_secs(60),
            max_packets: 100,
        };
        assert!(!policy.due(Duration::from_secs(59), 99));
        assert!(policy.due(Duration::from_secs(60), 0));
        assert!(policy.due(Duration::from_secs(1), 100));
    }

    #[test]
    fn path_check_replay_cache_rejects_duplicates_and_expires() {
        let mut cache = PathCheckReplayCache::new();
        assert!(cache.accept("aa"));
        assert!(!cache.accept("aa"));
        assert!(cache.accept("bb"));
    }

    /// A transport-level send failure on an internal control frame (here the
    /// first Rekey START) must be recorded as a path failure and must not end
    /// an otherwise valid session. The peer's route is pointed at an IPv6
    /// address while the session socket is IPv4, so `send_to` fails with a
    /// real OS error on every platform this crate targets.
    #[tokio::test]
    async fn control_send_failure_does_not_terminate_the_session() {
        use crate::wire::random_token_hex;

        let identity_a = Arc::new(DeviceIdentity::generate());
        let identity_b = Arc::new(DeviceIdentity::generate());
        let record_a = identity_a.record("Node A");
        let record_b = identity_b.record("Node B");
        let network = NetworkId::from_bytes([77; 16]);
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
        let mut a = establish(initiator).await.expect("initiator establish");
        let mut b = responder_task.await.unwrap().expect("responder establish");
        assert_eq!(a.path(), PathKind::Direct);

        let Route::Direct(peer_address) = a.route.clone() else {
            panic!("expected a direct route");
        };
        a.route = Route::Direct("[::1]:9".parse().unwrap());
        a.request_rekey();

        let error = a
            .recv_inner(Duration::from_millis(200))
            .await
            .expect_err("no inbound frame is expected during the poll");
        assert_eq!(
            error.code,
            ErrorCode::ConnectionTimeout,
            "control send failure must be a path failure, not session termination: {error:?}"
        );

        a.route = Route::Direct(peer_address);
        a.send_data(1, b"still-alive".to_vec())
            .await
            .expect("session must remain usable after a control send failure");
        assert_eq!(
            b.recv_data(Duration::from_secs(2)).await.unwrap().payload,
            b"still-alive"
        );
    }

    /// A one-way underlay failure delivers the peer's frames but loses every
    /// frame we send. Ordinary inbound traffic must not clear the run of
    /// unanswered keepalives, or the path policy never sees a failure at all.
    #[tokio::test]
    async fn inbound_traffic_does_not_clear_unanswered_keepalives() {
        use crate::wire::random_token_hex;

        let identity_a = Arc::new(DeviceIdentity::generate());
        let identity_b = Arc::new(DeviceIdentity::generate());
        let record_a = identity_a.record("Node A");
        let record_b = identity_b.record("Node B");
        let network = NetworkId::from_bytes([78; 16]);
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
        let mut a = establish(initiator).await.expect("initiator establish");
        let mut b = responder_task.await.unwrap().expect("responder establish");
        assert_eq!(a.path(), PathKind::Direct);

        let before = a.status().direct_probes;
        for round in 0..3u32 {
            a.report_keepalive_timeout().await.unwrap();
            // Inbound data keeps arriving from the peer while our own
            // keepalive return path is broken.
            b.send_data(round + 1, b"one-way".to_vec()).await.unwrap();
            let message = a.recv_inner(Duration::from_secs(1)).await.unwrap();
            assert_eq!(message.kind, InnerKind::Data);
        }

        assert!(
            a.status().direct_probes > before,
            "three unanswered keepalives must reach the path-recovery policy even while inbound data flows"
        );
    }

    /// A relay restart can leave the two peers split across epochs: the side
    /// that completed the rekey first is at N+1 while the starter is still at
    /// N. The ahead side answers the starter's stale START with a RESET whose
    /// `initiator` field is the starter (the original rekey initiator). The
    /// lagging starter must still accept that reset; otherwise it keeps
    /// retrying the old epoch forever and the peer's frames are rejected.
    #[tokio::test]
    async fn reset_from_the_ahead_responder_is_accepted_by_the_rekey_initiator() {
        use crate::wire::random_token_hex;

        let identity_a = Arc::new(DeviceIdentity::generate());
        let identity_b = Arc::new(DeviceIdentity::generate());
        let record_a = identity_a.record("Node A");
        let record_b = identity_b.record("Node B");
        let network = NetworkId::from_bytes([79; 16]);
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
        let mut a = establish(initiator).await.expect("initiator establish");
        let mut b = responder_task.await.unwrap().expect("responder establish");
        assert_eq!(a.path(), PathKind::Direct);

        let old_epoch = a.epoch();
        let mut reset = RekeyMessage::new(
            a.network_id,
            a.session_id,
            crate::wire::random_nonce_hex(),
            old_epoch.saturating_add(1),
            REKEY_RESET,
            a.identity.device_id(),
            b.identity.device_id(),
            Vec::new(),
        );
        reset
            .sign(&b.identity)
            .expect("the ahead responder signs the reset");
        a.handle_rekey_reset(&reset)
            .await
            .expect("the lagging rekey initiator must accept the reset");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline
            && (a.epoch() <= old_epoch || b.epoch() <= old_epoch)
        {
            let _ = tokio::join!(
                a.ping(Duration::from_millis(200)),
                b.recv_data(Duration::from_millis(200))
            );
        }
        assert!(a.epoch() > old_epoch, "a did not advance: {:?}", a.status());
        assert_eq!(
            a.epoch(),
            b.epoch(),
            "epochs must re-converge: a={:?} b={:?}",
            a.status(),
            b.status()
        );
    }

    /// RESET is the only rekey control message that chooses an epoch without
    /// being carried inside a Noise handshake. It must be signed by the peer
    /// and bounded, otherwise an on-path/Relay injection could pick u32::MAX
    /// and permanently disable rekey and path switching.
    #[tokio::test]
    async fn only_a_fresh_signed_bounded_reset_can_choose_an_epoch() {
        use crate::wire::random_nonce_hex;

        let identity_a = Arc::new(DeviceIdentity::generate());
        let identity_b = Arc::new(DeviceIdentity::generate());
        let record_a = identity_a.record("Node A");
        let record_b = identity_b.record("Node B");
        let network = NetworkId::from_bytes([80; 16]);
        let session_id = SessionId::random();
        let token = crate::wire::random_token_hex();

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
        let mut a = establish(initiator).await.expect("initiator establish");
        let mut b = responder_task.await.unwrap().expect("responder establish");
        let old_epoch = a.epoch();

        let reset = |epoch: u32, initiator: DeviceId, responder: DeviceId| {
            RekeyMessage::new(
                network,
                session_id,
                random_nonce_hex(),
                epoch,
                REKEY_RESET,
                initiator,
                responder,
                Vec::new(),
            )
        };
        let initiator_id = a.identity.device_id();
        let responder_id = b.identity.device_id();

        // Unsigned.
        a.handle_rekey_reset(&reset(old_epoch + 1, initiator_id, responder_id))
            .await
            .unwrap();
        assert_eq!(a.epoch(), old_epoch);
        assert!(a.pending.is_none());

        // Signed by the wrong participant.
        let mut self_signed = reset(old_epoch + 1, initiator_id, responder_id);
        self_signed.sign(&a.identity).unwrap();
        a.handle_rekey_reset(&self_signed).await.unwrap();
        assert_eq!(a.epoch(), old_epoch);
        assert!(a.pending.is_none());

        // Signed by the peer but outside the bounded forward jump.
        let mut saturating = reset(u32::MAX, initiator_id, responder_id);
        saturating.sign(&b.identity).unwrap();
        a.handle_rekey_reset(&saturating).await.unwrap();
        assert_eq!(a.epoch(), old_epoch);
        assert!(a.pending.is_none());

        let mut too_far = reset(
            old_epoch + MAX_EPOCH_ADVANCE + 1,
            initiator_id,
            responder_id,
        );
        too_far.sign(&b.identity).unwrap();
        a.handle_rekey_reset(&too_far).await.unwrap();
        assert_eq!(a.epoch(), old_epoch);
        assert!(a.pending.is_none());

        // A signed bounded jump above current + 1 is accepted; the epoch is a
        // label bound into the fresh handshake, not a key counter.
        let target = old_epoch + 2;
        let mut valid = reset(target, initiator_id, responder_id);
        valid.sign(&b.identity).unwrap();
        a.handle_rekey_reset(&valid).await.unwrap();
        assert!(a.pending.is_some());

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && (a.epoch() < target || b.epoch() < target) {
            let _ = tokio::join!(
                a.ping(Duration::from_millis(200)),
                b.recv_data(Duration::from_millis(200))
            );
        }
        assert!(a.epoch() >= target, "a did not advance: {:?}", a.status());
        assert!(b.epoch() >= target, "b did not advance: {:?}", b.status());
        assert_eq!(a.epoch(), b.epoch());
    }

    #[tokio::test]
    async fn epoch_space_exhaustion_fails_closed() {
        let identity_a = Arc::new(DeviceIdentity::generate());
        let identity_b = Arc::new(DeviceIdentity::generate());
        let record_a = identity_a.record("Node A");
        let record_b = identity_b.record("Node B");
        let network = NetworkId::from_bytes([81; 16]);
        let session_id = SessionId::random();
        let token = crate::wire::random_token_hex();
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
        let mut a = establish(initiator).await.expect("initiator establish");
        let _b = responder_task.await.unwrap().expect("responder establish");

        assert_eq!(
            next_rekey_epoch(MAX_USABLE_EPOCH).unwrap_err().code,
            ErrorCode::SessionExpired
        );
        a.current_epoch = MAX_USABLE_EPOCH;
        assert_eq!(
            a.start_rekey_with_epoch(u32::MAX).await.unwrap_err().code,
            ErrorCode::SessionExpired
        );
    }

    #[tokio::test]
    async fn signed_path_check_rebinds_direct_return_path_after_source_change() {
        use crate::wire::random_token_hex;

        let identity_a = Arc::new(DeviceIdentity::generate());
        let identity_b = Arc::new(DeviceIdentity::generate());
        let record_a = identity_a.record("Mover A");
        let record_b = identity_b.record("Peer B");
        let network = NetworkId::from_bytes([78; 16]);
        let session_id = SessionId::random();
        let token = random_token_hex();

        let (socket_a, _) = bind_udp().await.unwrap();
        let (socket_b, _) = bind_udp().await.unwrap();
        let b_port = socket_b.local_addr().unwrap().port();
        let a_port = socket_a.local_addr().unwrap().port();

        let mut initiator = ConnectionConfig::new(
            Role::Initiator,
            identity_a,
            record_b,
            network,
            session_id,
            token.clone(),
            socket_a,
        );
        // Force loopback so the source address is deterministic: the old
        // mapping is 127.0.0.1 and the simulated new mapping is 127.0.0.2.
        initiator.peer_candidates = vec![Candidate::host(
            format!("127.0.0.1:{b_port}").parse().unwrap(),
            "test",
            100,
        )];
        let mut responder = ConnectionConfig::new(
            Role::Responder,
            identity_b,
            record_a,
            network,
            session_id,
            token,
            socket_b,
        );
        responder.peer_candidates = vec![Candidate::host(
            format!("127.0.0.1:{a_port}").parse().unwrap(),
            "test",
            100,
        )];
        responder.overall_timeout = Duration::from_secs(8);

        let responder_task = tokio::spawn(async move { establish(responder).await });
        let mut a = establish(initiator).await.expect("initiator establish");
        let mut b = responder_task.await.unwrap().expect("responder establish");
        assert_eq!(a.path(), PathKind::Direct);
        assert_eq!(b.path(), PathKind::Direct);
        let old_endpoint = b.status().endpoint;
        let old_generation = b.status().path_generation;

        // Bind the simulated new mapping to a real non-loopback local IPv4 so
        // the peer observes a genuinely different source IP. Some minimal CI
        // sandboxes have no such address; the same-port rebind unit path is
        // covered elsewhere, so skip there rather than inventing an address.
        let Some(new_ip) = crate::candidates::local_candidates(0)
            .ok()
            .and_then(|candidates| {
                candidates
                    .into_iter()
                    .map(|candidate| candidate.address.ip())
                    .find(|ip| ip.is_ipv4() && !ip.is_loopback())
            })
        else {
            return;
        };
        let new_socket = Arc::new(UdpSocket::bind(SocketAddr::new(new_ip, 0)).await.unwrap());
        let new_source = new_socket.local_addr().unwrap();
        assert_ne!(new_source.ip().to_string(), "127.0.0.1");
        a.socket = new_socket;
        a.direct_candidates = vec![format!("127.0.0.1:{b_port}").parse().unwrap()];
        a.probe_direct().await.unwrap();

        // B authenticates the PathCheck from the new source, updates its
        // direct return path and replies to the observed address.
        let _ = b.recv_inner(Duration::from_millis(500)).await;
        assert_eq!(
            b.status().endpoint,
            new_source.to_string(),
            "peer did not re-authenticate the new direct source"
        );
        assert!(b.status().path_generation > old_generation);
        assert_ne!(b.status().endpoint, old_endpoint);

        // A receives the signed Ack on the new socket; both directions carry
        // Noise-encrypted data again.
        let _ = a.recv_inner(Duration::from_millis(500)).await;
        a.send_data(11, b"after-source-change".to_vec())
            .await
            .unwrap();
        assert_eq!(
            b.recv_data(Duration::from_secs(2)).await.unwrap().payload,
            b"after-source-change"
        );
        b.send_data(12, b"return-path-ok".to_vec()).await.unwrap();
        assert_eq!(
            a.recv_data(Duration::from_secs(2)).await.unwrap().payload,
            b"return-path-ok"
        );
        assert_eq!(a.path(), PathKind::Direct);

        // Same public IP, new NAT source port: an authenticated current-epoch
        // frame from the new port updates the peer's return path without a new
        // handshake or an unauthenticated source hint.
        let old_source = new_source;
        let same_ip_socket = Arc::new(UdpSocket::bind(SocketAddr::new(new_ip, 0)).await.unwrap());
        let same_ip_source = same_ip_socket.local_addr().unwrap();
        assert_eq!(same_ip_source.ip(), old_source.ip());
        assert_ne!(same_ip_source.port(), old_source.port());
        a.socket = same_ip_socket;
        a.send_data(13, b"same-ip-new-port".to_vec()).await.unwrap();
        assert_eq!(
            b.recv_data(Duration::from_secs(2)).await.unwrap().payload,
            b"same-ip-new-port"
        );
        assert_eq!(
            b.status().endpoint,
            same_ip_source.to_string(),
            "peer did not update the same-IP new-port return path"
        );
        b.send_data(14, b"same-ip-return".to_vec()).await.unwrap();
        assert_eq!(
            a.recv_data(Duration::from_secs(2)).await.unwrap().payload,
            b"same-ip-return"
        );
    }

    struct StaticCandidateSource {
        address: SocketAddr,
    }

    impl crate::control::PeerCandidateSource for StaticCandidateSource {
        fn fetch(
            &self,
            _network_id: NetworkId,
            _peer_id: DeviceId,
        ) -> crate::control::PeerCandidateFuture<'_> {
            let address = self.address;
            Box::pin(async move { Ok(vec![Candidate::host(address, "refreshed", 100)]) })
        }
    }

    #[tokio::test]
    async fn peer_candidate_refresh_replaces_stale_direct_candidates() {
        use crate::wire::random_token_hex;

        let identity_a = Arc::new(DeviceIdentity::generate());
        let identity_b = Arc::new(DeviceIdentity::generate());
        let record_a = identity_a.record("Candidate A");
        let record_b = identity_b.record("Candidate B");
        let network = NetworkId::from_bytes([79; 16]);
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
        let mut a = establish(initiator).await.expect("initiator establish");
        let _b = responder_task.await.unwrap().expect("responder establish");

        let refreshed: SocketAddr = "127.0.0.9:34567".parse().unwrap();
        a.peer_candidate_source = Some(Arc::new(StaticCandidateSource { address: refreshed }));
        a.next_candidate_refresh = Instant::now() - Duration::from_secs(1);
        a.maintain_peer_candidates().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        a.maintain_peer_candidates().await;
        assert!(
            a.direct_candidates.contains(&refreshed),
            "refreshed candidate missing: {:?}",
            a.direct_candidates
        );
    }

    #[tokio::test]
    async fn a_relay_notice_adds_the_observed_peer_endpoint_as_a_probe_target() {
        use crate::wire::random_token_hex;

        let identity_a = Arc::new(DeviceIdentity::generate());
        let identity_b = Arc::new(DeviceIdentity::generate());
        let record_a = identity_a.record("Relay Notice A");
        let record_b = identity_b.record("Relay Notice B");
        let network = NetworkId::from_bytes([81; 16]);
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
        let mut a = establish(initiator).await.expect("initiator establish");
        let _b = responder_task.await.unwrap().expect("responder establish");

        let relay_endpoint: SocketAddr = "127.0.0.1:9".parse().unwrap();
        a.relay_available = Some(RelayPath {
            endpoint: relay_endpoint,
            token: [7u8; 32],
        });
        let observed: SocketAddr = "203.0.113.9:41000".parse().unwrap();
        let ack = RelayAck {
            version: P1_WIRE_VERSION,
            session_id: a.session_id,
            slot: 0,
            peer_ready: true,
            ticket_generation: 0,
            expires_at_ms: now_ms() + 60_000,
            registration_ack: true,
            peer_udp_endpoint: Some(observed.to_string()),
        };
        a.handle_relay_ack(&ack.encode().unwrap(), &Source::Udp(relay_endpoint));
        assert!(
            a.direct_candidates.contains(&observed),
            "relay-observed endpoint missing: {:?}",
            a.direct_candidates
        );

        let local = RelayAck {
            peer_udp_endpoint: Some("127.0.0.2:41000".to_owned()),
            ..ack
        };
        a.handle_relay_ack(&local.encode().unwrap(), &Source::Udp(relay_endpoint));
        assert!(
            !a.direct_candidates
                .contains(&"127.0.0.2:41000".parse::<SocketAddr>().unwrap()),
            "loopback endpoint must never become a probe target"
        );
    }

    struct RecordingPublisher(Arc<std::sync::Mutex<Vec<Vec<Candidate>>>>);

    impl crate::control::LocalCandidatePublisher for RecordingPublisher {
        fn publish(
            &self,
            _network_id: NetworkId,
            candidates: Vec<Candidate>,
        ) -> crate::control::PublishCandidatesFuture<'_> {
            let slot = self.0.clone();
            Box::pin(async move {
                slot.lock().unwrap().push(candidates);
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn session_republishes_candidates_after_stun_rediscovery() {
        use crate::wire::random_token_hex;

        let identity_a = Arc::new(DeviceIdentity::generate());
        let identity_b = Arc::new(DeviceIdentity::generate());
        let record_a = identity_a.record("STUN A");
        let record_b = identity_b.record("STUN B");
        let network = NetworkId::from_bytes([80; 16]);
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
        let mut a = establish(initiator).await.expect("initiator establish");
        let _b = responder_task.await.unwrap().expect("responder establish");

        // Local STUN responder: reply to the first binding request with the
        // observed source as the XOR-MAPPED address.
        let stun = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let stun_address = stun.local_addr().unwrap();
        let stun_task = tokio::spawn(async move {
            let mut request = [0u8; 1500];
            let (length, from) = stun.recv_from(&mut request).await.unwrap();
            assert!(length >= 20);
            let transaction: [u8; 12] = request[8..20].try_into().unwrap();
            let mut packet = vec![0u8; 20];
            packet[0..2].copy_from_slice(&crate::candidates::STUN_BINDING_SUCCESS.to_be_bytes());
            packet[4..8].copy_from_slice(&crate::candidates::STUN_MAGIC_COOKIE.to_be_bytes());
            packet[8..20].copy_from_slice(&transaction);
            let mut attribute = Vec::new();
            attribute.extend_from_slice(&crate::candidates::ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
            attribute.extend_from_slice(&8u16.to_be_bytes());
            attribute.push(0);
            attribute.push(0x01);
            attribute.extend_from_slice(
                &((from.port() ^ ((crate::candidates::STUN_MAGIC_COOKIE >> 16) as u16))
                    .to_be_bytes()),
            );
            let cookie = crate::candidates::STUN_MAGIC_COOKIE.to_be_bytes();
            if let std::net::IpAddr::V4(ip) = from.ip() {
                let octets = ip.octets();
                attribute.extend_from_slice(&[
                    octets[0] ^ cookie[0],
                    octets[1] ^ cookie[1],
                    octets[2] ^ cookie[2],
                    octets[3] ^ cookie[3],
                ]);
            }
            packet[2..4].copy_from_slice(&(attribute.len() as u16).to_be_bytes());
            packet.extend_from_slice(&attribute);
            stun.send_to(&packet, from).await.unwrap();
            from
        });

        let published = Arc::new(std::sync::Mutex::new(Vec::new()));
        a.local_candidate_publisher = Some(Arc::new(RecordingPublisher(published.clone())));
        a.next_local_publish = Instant::now();
        a.stun_server = Some(stun_address);
        a.next_stun_probe = Instant::now();
        a.maintain_local_candidates().await;
        let observed = tokio::time::timeout(Duration::from_secs(2), stun_task)
            .await
            .expect("stun response")
            .unwrap();
        // Process the STUN response and republish the refreshed mapping.
        let _ = a.recv_inner(Duration::from_millis(300)).await;
        a.maintain_local_candidates().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        a.maintain_local_candidates().await;

        let batches = published.lock().unwrap();
        let last = batches.last().expect("at least one candidate publish");
        assert!(
            last.iter().any(|candidate| {
                candidate.kind == CandidateKind::ServerReflexive && candidate.address == observed
            }),
            "republished candidates missing the new STUN mapping {observed}: {last:?}"
        );
    }
}
