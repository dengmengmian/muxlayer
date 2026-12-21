//! MeshVia P1 relay, with native UDP and WebSocket-over-TLS transports.
//!
//! The relay accepts controller-signed, device-registration-signed tickets and
//! forwards opaque P1 frames between two registered endpoints of the same
//! session token. It never has a device private key or a Noise session key.
//!
//! Both transports share one registration and data state machine:
//! - UDP: `MVREG1` registration, `MVACK1` acknowledgement, `MVR1` data.
//! - WSS: the same messages as binary WebSocket messages. TLS is terminated by
//!   the relay itself (`--wss-listen`) or by a reverse proxy on loopback
//!   (`--ws-listen`); the application protocol is identical.
//!
//! A session slot records its transport. Relaying between a UDP slot and a WSS
//! slot is therefore explicit and uses the same token, ticket and revocation
//! checks. The relay still sees only opaque P1 frames.

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message;

use meshvia_connect::control::RelayRevocationNotice;
use meshvia_connect::identity::DeviceId;
use meshvia_connect::relay::{
    RelayAck, RelayData, RelayRegistration, MAX_RELAY_DATA, RELAY_DATA_MAGIC, RELAY_REGISTER_MAGIC,
    RELAY_REGISTER_SKEW_MS,
};
use meshvia_connect::wire::{now_ms, SessionId, SignedByController, P1_WIRE_VERSION};
use meshvia_connect::wss::{accept_relay_websocket, MAX_WSS_MESSAGE};
use meshvia_types::{ErrorCode, MeshError, NetworkId};

const SESSION_IDLE_MS: u64 = 120_000;

fn verbose() -> bool {
    matches!(std::env::var("MESHVIA_RELAY_DEBUG").as_deref(), Ok("1"))
}
const WSS_QUEUE_DEPTH: usize = 64;
/// How long a revoked device is refused by the relay even if it still holds an
/// unexpired controller ticket. Tickets live at most two minutes; ten minutes
/// leaves margin for clock skew and delayed revocation delivery.
const REVOCATION_HOLD_MS: u64 = 10 * 60 * 1000;

/// Per-session forwarding budget. A session is the pair of slots that share a
/// controller ticket; both directions and both transports draw from the same
/// budget, so a UDP/WSS path switch cannot double the cap and one session's
/// traffic stays isolated from every other session.
#[derive(Debug, Clone, Copy)]
pub struct RelayPolicy {
    pub rate_bytes_per_sec: u64,
    pub rate_burst_bytes: u64,
    pub rate_packets_per_sec: u64,
    pub rate_packet_burst: u64,
    pub max_sessions: usize,
}

impl Default for RelayPolicy {
    fn default() -> Self {
        Self {
            // 2 MB/s per session is the historical production value
            // (RATE_BYTES = 2_000_000). It is a policy default, not a wire
            // contract: operators may raise it for an isolated relay.
            rate_bytes_per_sec: 2_000_000,
            rate_burst_bytes: 2_000_000,
            rate_packets_per_sec: 2_000,
            rate_packet_burst: 2_000,
            max_sessions: 4096,
        }
    }
}

impl RelayPolicy {
    /// Rejects configurations that could never forward a maximum relay frame,
    /// or that would remove every bound. The relay refuses to start instead of
    /// silently forwarding zero packets.
    pub fn validate(&self) -> Result<(), MeshError> {
        let max_frame = meshvia_connect::relay::MAX_RELAY_DATA as u64;
        if self.rate_bytes_per_sec == 0 || self.rate_packets_per_sec == 0 || self.max_sessions == 0
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "relay rate and max-sessions values must be greater than zero",
            ));
        }
        if self.rate_burst_bytes < max_frame || self.rate_packet_burst == 0 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "relay burst must admit at least one maximum relay frame",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WssServerPolicy {
    pub handshake_timeout: Duration,
    pub ping_interval: Duration,
    pub idle_timeout: Duration,
    pub max_connections: usize,
}

impl Default for WssServerPolicy {
    fn default() -> Self {
        Self {
            handshake_timeout: Duration::from_secs(10),
            ping_interval: Duration::from_secs(25),
            idle_timeout: Duration::from_secs(120),
            max_connections: 1024,
        }
    }
}

#[derive(Debug, Clone)]
pub enum WssOutbound {
    Binary(Vec<u8>),
    Close,
}

#[derive(Debug, Clone)]
enum SlotEndpoint {
    Udp(SocketAddr),
    Wss {
        connection: u64,
        sender: mpsc::Sender<WssOutbound>,
    },
}

impl SlotEndpoint {
    fn udp(address: SocketAddr) -> Self {
        Self::Udp(address)
    }

    fn wss(connection: u64, sender: mpsc::Sender<WssOutbound>) -> Self {
        Self::Wss { connection, sender }
    }

    fn connection(&self) -> Option<u64> {
        match self {
            Self::Udp(_) => None,
            Self::Wss { connection, .. } => Some(*connection),
        }
    }
}

#[derive(Debug, Clone)]
struct Slot {
    device_id: DeviceId,
    /// One device slot may be registered on both transports. Direct sessions
    /// pre-register UDP relay and WSS so either can carry a path switch; the
    /// transport is a property of the endpoint, not of the slot identity.
    udp: Option<SlotEndpoint>,
    wss: Option<SlotEndpoint>,
}

impl Slot {
    fn new(device_id: DeviceId) -> Self {
        Self {
            device_id,
            udp: None,
            wss: None,
        }
    }

    fn endpoint(&self, transport: Transport) -> Option<&SlotEndpoint> {
        match transport {
            Transport::Udp => self.udp.as_ref(),
            Transport::Wss => self.wss.as_ref(),
        }
    }

    fn set(&mut self, endpoint: SlotEndpoint) {
        match endpoint {
            SlotEndpoint::Udp(_) => self.udp = Some(endpoint),
            SlotEndpoint::Wss { .. } => self.wss = Some(endpoint),
        }
    }

    fn has_endpoint(&self) -> bool {
        self.udp.is_some() || self.wss.is_some()
    }

    /// Prefer the same transport the peer used, then fall back to the other
    /// registered transport. Both node transports always read both sockets, so
    /// either direction is valid; symmetry keeps one-transport peers working.
    fn preferred(&self, prefer: Transport) -> Option<&SlotEndpoint> {
        self.endpoint(prefer)
            .or_else(|| self.endpoint(prefer.other()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transport {
    Udp,
    Wss,
}

impl Transport {
    fn other(self) -> Self {
        match self {
            Self::Udp => Self::Wss,
            Self::Wss => Self::Udp,
        }
    }
}

#[derive(Debug)]
struct Session {
    session_id: SessionId,
    network_id: NetworkId,
    token: [u8; 32],
    expires_at_ms: u64,
    ticket_generation: u64,
    slots: [Option<Slot>; 2],
    last_activity_ms: u64,
    rate: SessionRate,
}

/// Integer token bucket. `now_ms` is injected so tests can advance time
/// deterministically instead of sleeping. A packet costs its payload bytes and
/// one packet token; both budgets must admit it. Refills are capped at the
/// configured burst, so an idle session cannot accumulate unbounded credit.
#[derive(Debug)]
struct SessionRate {
    bytes_per_sec: u64,
    burst_bytes: u64,
    packets_per_sec: u64,
    burst_packets: u64,
    tokens_bytes: u64,
    tokens_packets: u64,
    last_refill_ms: u64,
}

impl SessionRate {
    fn new(policy: &RelayPolicy, now: u64) -> Self {
        Self {
            bytes_per_sec: policy.rate_bytes_per_sec,
            burst_bytes: policy.rate_burst_bytes,
            packets_per_sec: policy.rate_packets_per_sec,
            burst_packets: policy.rate_packet_burst,
            tokens_bytes: policy.rate_burst_bytes,
            tokens_packets: policy.rate_packet_burst,
            last_refill_ms: now,
        }
    }

    fn refill(&mut self, now: u64) {
        let elapsed = now.saturating_sub(self.last_refill_ms);
        if elapsed == 0 {
            return;
        }
        self.last_refill_ms = now;
        let bytes = u128::from(elapsed).saturating_mul(u128::from(self.bytes_per_sec)) / 1000;
        let packets = u128::from(elapsed).saturating_mul(u128::from(self.packets_per_sec)) / 1000;
        self.tokens_bytes = self
            .tokens_bytes
            .saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX))
            .min(self.burst_bytes);
        self.tokens_packets = self
            .tokens_packets
            .saturating_add(u64::try_from(packets).unwrap_or(u64::MAX))
            .min(self.burst_packets);
    }

    fn allow(&mut self, now: u64, bytes: u64) -> bool {
        self.refill(now);
        if self.tokens_bytes < bytes || self.tokens_packets == 0 {
            return false;
        }
        self.tokens_bytes -= bytes;
        self.tokens_packets -= 1;
        true
    }
}

impl Session {
    fn new(
        session_id: SessionId,
        network_id: NetworkId,
        token: [u8; 32],
        expires_at_ms: u64,
        ticket_generation: u64,
        policy: &RelayPolicy,
    ) -> Self {
        let now = now_ms();
        Self {
            session_id,
            network_id,
            token,
            expires_at_ms,
            ticket_generation,
            slots: [None, None],
            last_activity_ms: now,
            rate: SessionRate::new(policy, now),
        }
    }

    fn allow(&mut self, now: u64, bytes: usize) -> bool {
        self.rate.allow(now, bytes as u64)
    }
}

struct Registration {
    ack: Vec<u8>,
    peer_ready: bool,
    peer_notice: Option<(SlotEndpoint, Vec<u8>)>,
    session_key: String,
    slot: u8,
}

/// How a registration arrived. A WSS connection may renew its authorization
/// in-band with the existing sender; it must not replace or reopen the data
/// channel just to extend the ticket.
enum RegistrationEndpoint {
    Udp(SocketAddr),
    WssNew {
        connection: u64,
        sender: mpsc::Sender<WssOutbound>,
    },
    WssRenew {
        connection: u64,
    },
}

impl RegistrationEndpoint {
    fn transport(&self) -> Transport {
        match self {
            Self::Udp(_) => Transport::Udp,
            Self::WssNew { .. } | Self::WssRenew { .. } => Transport::Wss,
        }
    }
}

#[derive(Debug, Clone)]
struct WssBinding {
    session_id: SessionId,
}

pub struct Relay {
    controller_public: [u8; 32],
    policy: RelayPolicy,
    sessions: Mutex<HashMap<String, Session>>,
    registration_nonces: Mutex<HashMap<(String, String), u64>>,
    revoked_devices: Mutex<HashMap<(NetworkId, DeviceId), u64>>,
    wss_bindings: Mutex<HashMap<u64, WssBinding>>,
    udp_socket: Mutex<Option<Arc<UdpSocket>>>,
    wss_policy: WssServerPolicy,
    next_connection: AtomicU64,
    wss_active: AtomicUsize,
    forwarded_packets: AtomicU64,
    forwarded_bytes: AtomicU64,
    rejected: AtomicU64,
    rate_limited_packets: AtomicU64,
    rate_limited_bytes: AtomicU64,
    wss_backpressure: AtomicU64,
    revoked_sessions: AtomicU64,
    wss_connections: AtomicU64,
    wss_messages: AtomicU64,
    wss_rejected: AtomicU64,
}

impl Relay {
    pub fn new(controller_public: [u8; 32]) -> Arc<Self> {
        Self::with_policy(controller_public, RelayPolicy::default())
    }

    pub fn with_policy(controller_public: [u8; 32], policy: RelayPolicy) -> Arc<Self> {
        Self::with_policies(controller_public, policy, WssServerPolicy::default())
    }

    pub fn with_wss_policy(controller_public: [u8; 32], wss_policy: WssServerPolicy) -> Arc<Self> {
        Self::with_policies(controller_public, RelayPolicy::default(), wss_policy)
    }

    pub fn with_policies(
        controller_public: [u8; 32],
        policy: RelayPolicy,
        wss_policy: WssServerPolicy,
    ) -> Arc<Self> {
        Arc::new(Self {
            controller_public,
            policy,
            sessions: Mutex::new(HashMap::new()),
            registration_nonces: Mutex::new(HashMap::new()),
            revoked_devices: Mutex::new(HashMap::new()),
            wss_bindings: Mutex::new(HashMap::new()),
            udp_socket: Mutex::new(None),
            wss_policy,
            next_connection: AtomicU64::new(1),
            wss_active: AtomicUsize::new(0),
            forwarded_packets: AtomicU64::new(0),
            forwarded_bytes: AtomicU64::new(0),
            rejected: AtomicU64::new(0),
            rate_limited_packets: AtomicU64::new(0),
            rate_limited_bytes: AtomicU64::new(0),
            wss_backpressure: AtomicU64::new(0),
            revoked_sessions: AtomicU64::new(0),
            wss_connections: AtomicU64::new(0),
            wss_messages: AtomicU64::new(0),
            wss_rejected: AtomicU64::new(0),
        })
    }

    /// Read-only transport counters for health checks and tests.
    pub fn forwarded_packets(&self) -> u64 {
        self.forwarded_packets.load(Ordering::Relaxed)
    }

    pub fn forwarded_bytes(&self) -> u64 {
        self.forwarded_bytes.load(Ordering::Relaxed)
    }

    pub fn rejected(&self) -> u64 {
        self.rejected.load(Ordering::Relaxed)
    }

    pub fn rate_limited_packets(&self) -> u64 {
        self.rate_limited_packets.load(Ordering::Relaxed)
    }

    pub fn rate_limited_bytes(&self) -> u64 {
        self.rate_limited_bytes.load(Ordering::Relaxed)
    }

    pub fn wss_backpressure(&self) -> u64 {
        self.wss_backpressure.load(Ordering::Relaxed)
    }

    pub fn wss_rejected(&self) -> u64 {
        self.wss_rejected.load(Ordering::Relaxed)
    }

    pub fn session_count(&self) -> usize {
        self.sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    pub async fn serve_udp(self: Arc<Self>, socket: Arc<UdpSocket>) {
        {
            let mut slot = self
                .udp_socket
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *slot = Some(socket.clone());
        }
        let mut buffer = vec![0u8; 2048];
        loop {
            match socket.recv_from(&mut buffer).await {
                Ok((length, from)) => {
                    if let Err(error) = self.handle_datagram(&buffer[..length], from).await {
                        self.rejected.fetch_add(1, Ordering::Relaxed);
                        if verbose() {
                            eprintln!("meshvia-relay: rejected datagram from {from}: {error}");
                        }
                    }
                }
                Err(error) => {
                    eprintln!("meshvia-relay: recv failed: {error}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }

    /// Serves the plaintext WebSocket transport. This is intended only behind a
    /// TLS-terminating reverse proxy on loopback; `main` enforces a loopback
    /// bind so a misconfiguration cannot expose plaintext relay traffic.
    pub async fn serve_ws(self: Arc<Self>, listener: TcpListener) {
        let policy = self.wss_policy;
        loop {
            let (stream, peer) = match listener.accept().await {
                Ok(value) => value,
                Err(error) => {
                    eprintln!("meshvia-relay: ws accept failed: {error}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            let guard = match self.acquire_wss_slot(policy.max_connections) {
                Some(guard) => guard,
                None => {
                    self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                    drop(stream);
                    continue;
                }
            };
            let relay = self.clone();
            tokio::spawn(async move {
                let _guard = guard;
                relay.handle_ws_connection(stream, Some(peer), policy).await;
            });
        }
    }

    /// Serves WebSocket-over-TLS directly. The certificate and key are loaded
    /// once; each connection gets standard rustls server-side authentication.
    pub async fn serve_wss(self: Arc<Self>, listener: TcpListener, tls: Arc<rustls::ServerConfig>) {
        let acceptor = tokio_rustls::TlsAcceptor::from(tls);
        let policy = self.wss_policy;
        loop {
            let (stream, peer) = match listener.accept().await {
                Ok(value) => value,
                Err(error) => {
                    eprintln!("meshvia-relay: wss accept failed: {error}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            };
            if self.wss_active.load(Ordering::Relaxed) >= policy.max_connections {
                self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                drop(stream);
                continue;
            }
            let relay = self.clone();
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                match tokio::time::timeout(policy.handshake_timeout, acceptor.accept(stream)).await
                {
                    Ok(Ok(tls_stream)) => {
                        relay
                            .handle_ws_connection(tls_stream, Some(peer), policy)
                            .await;
                    }
                    Ok(Err(error)) => {
                        relay.wss_rejected.fetch_add(1, Ordering::Relaxed);
                        if verbose() {
                            eprintln!(
                                "meshvia-relay: wss TLS handshake failed from {peer}: {error}"
                            );
                        }
                    }
                    Err(_) => {
                        relay.wss_rejected.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    }

    pub fn health_router(self: Arc<Self>) -> Router {
        Router::new()
            .route("/healthz", get(health))
            .route("/p1/revoke", post(revoke))
            .with_state(self)
    }

    /// Drops every relay session that contains the revoked device. Every frame
    /// of that session is discarded afterwards; both endpoints must establish a
    /// new controller-authorized session to use the relay again. Open WSS
    /// connections in the removed sessions are closed immediately.
    pub fn revoke_device(&self, network_id: NetworkId, device: DeviceId) -> usize {
        let mut closed = Vec::new();
        let mut removed_sessions = Vec::new();
        let removed = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let before = sessions.len();
            let revoked: Vec<String> = sessions
                .iter()
                .filter(|(_, session)| {
                    session.network_id == network_id
                        && session.slots.iter().any(|slot| {
                            slot.as_ref()
                                .map(|slot| slot.device_id == device)
                                .unwrap_or(false)
                        })
                })
                .map(|(key, _)| key.clone())
                .collect();
            for key in &revoked {
                if let Some(session) = sessions.remove(key) {
                    for slot in session.slots.iter().flatten() {
                        if let Some(SlotEndpoint::Wss { connection, sender }) = &slot.wss {
                            let _ = sender.try_send(WssOutbound::Close);
                            closed.push(*connection);
                        }
                    }
                    removed_sessions.push(key.clone());
                }
            }
            before.saturating_sub(sessions.len())
        };
        let now = now_ms();
        {
            let mut revoked = self
                .revoked_devices
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            revoked.retain(|_, until| *until > now);
            revoked.insert((network_id, device), now + REVOCATION_HOLD_MS);
        }
        if let Ok(mut bindings) = self.wss_bindings.lock() {
            for connection in closed {
                bindings.remove(&connection);
            }
        }
        if removed > 0 {
            self.revoked_sessions
                .fetch_add(removed as u64, Ordering::Relaxed);
        }
        for key in removed_sessions {
            if verbose() {
                eprintln!("meshvia-relay: revoked session {key}");
            }
        }
        removed
    }

    async fn handle_datagram(&self, bytes: &[u8], from: SocketAddr) -> Result<(), MeshError> {
        if bytes.starts_with(RELAY_REGISTER_MAGIC) {
            let registration = RelayRegistration::decode(bytes)?;
            let result = self.register(&registration, RegistrationEndpoint::Udp(from))?;
            if let Some((endpoint, ack)) = result.peer_notice {
                let _ = self.deliver(&endpoint, &ack).await;
            }
            let socket = self.udp_socket().ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::RelayUnavailable,
                    "UDP relay transport is not running",
                )
            })?;
            socket.send_to(&result.ack, from).await.map_err(|error| {
                MeshError::with_context(ErrorCode::RelayUnavailable, error.to_string())
            })?;
            if verbose() {
                eprintln!(
                    "meshvia-relay: registered session {} slot {} peer_ready {} from {from}",
                    registration.ticket.body.session_id.to_hex(),
                    registration.ticket.body.slot,
                    result.peer_ready
                );
            }
            return Ok(());
        }
        if bytes.starts_with(RELAY_DATA_MAGIC) {
            let data = RelayData::decode(bytes)?;
            let payload_len = data.payload.len();
            let Some((target, payload)) = self.route_data(&data, &Sender::Udp(from))? else {
                if verbose() {
                    eprintln!(
                        "meshvia-relay: no target slot for session {} from {from}",
                        data.session_id.to_hex()
                    );
                }
                return Ok(());
            };
            self.deliver(&target, &payload).await?;
            if verbose() {
                eprintln!(
                    "meshvia-relay: forwarded session {} payload {} to {:?}",
                    data.session_id.to_hex(),
                    payload_len,
                    target
                );
            }
            self.forwarded_packets.fetch_add(1, Ordering::Relaxed);
            self.forwarded_bytes
                .fetch_add(payload_len as u64, Ordering::Relaxed);
            return Ok(());
        }
        Err(MeshError::new(ErrorCode::InvalidFrame))
    }

    fn udp_socket(&self) -> Option<Arc<UdpSocket>> {
        self.udp_socket
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn register(
        &self,
        registration: &RelayRegistration,
        endpoint: RegistrationEndpoint,
    ) -> Result<Registration, MeshError> {
        if registration.version != P1_WIRE_VERSION {
            return Err(MeshError::new(ErrorCode::ProtocolVersionMismatch));
        }
        let now = now_ms();
        if now.abs_diff(registration.timestamp_ms) > RELAY_REGISTER_SKEW_MS {
            return Err(MeshError::new(ErrorCode::InvalidSignature));
        }
        registration.ticket.verify(
            Some(&self.controller_public),
            meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
        )?;
        let body = &registration.ticket.body;
        if body.version != P1_WIRE_VERSION || body.expires_at_ms <= now || body.slot > 1 {
            return Err(MeshError::new(ErrorCode::RelayRejected));
        }
        registration.verify_device_signature(body)?;
        let revoked_until = self
            .revoked_devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&(body.network_id, body.device_id))
            .copied()
            .unwrap_or(0);
        if revoked_until > now {
            return Err(MeshError::new(ErrorCode::RelayRejected));
        }
        let token_bytes: [u8; 32] = hex::decode(&body.relay_token)
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
        {
            let mut nonces = self
                .registration_nonces
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            nonces.retain(|_, timestamp| now.saturating_sub(*timestamp) <= 120_000);
            let key = (body.device_id.to_hex(), registration.nonce.clone());
            if nonces.contains_key(&key) {
                return Err(MeshError::new(ErrorCode::ReplayDetected));
            }
            nonces.insert(key, now);
        }

        let transport = endpoint.transport();
        let self_udp = match &endpoint {
            RegistrationEndpoint::Udp(address) => Some(*address),
            RegistrationEndpoint::WssNew { .. } | RegistrationEndpoint::WssRenew { .. } => None,
        };
        let session_key = body.session_id.to_hex();
        let slot_index = body.slot as usize;
        let (ack, peer_ready, peer_notice, replaced_connection) = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            sessions.retain(|_, session| {
                now.saturating_sub(session.last_activity_ms) <= SESSION_IDLE_MS
                    && session.expires_at_ms > now
            });
            if sessions.len() >= self.policy.max_sessions && !sessions.contains_key(&session_key) {
                return Err(MeshError::new(ErrorCode::RelayRejected));
            }
            if let Some(existing) = sessions.get(&session_key) {
                if existing.token.ct_eq(&token_bytes).unwrap_u8() != 1
                    || existing.network_id != body.network_id
                {
                    return Err(MeshError::new(ErrorCode::RelayRejected));
                }
                // Accept the current generation and one previous generation so
                // two peers renewing at slightly different times keep a bounded
                // transition window. A ticket older than that is not live
                // authorization any more.
                if existing.ticket_generation > body.ticket_generation.saturating_add(1) {
                    return Err(MeshError::new(ErrorCode::RelayRejected));
                }
            }
            let session = sessions.entry(session_key.clone()).or_insert_with(|| {
                Session::new(
                    body.session_id,
                    body.network_id,
                    token_bytes,
                    body.expires_at_ms,
                    body.ticket_generation,
                    &self.policy,
                )
            });
            session.expires_at_ms = session.expires_at_ms.max(body.expires_at_ms);
            if body.ticket_generation > session.ticket_generation {
                session.ticket_generation = body.ticket_generation;
            }
            let generation = session.ticket_generation;
            let expiry = session.expires_at_ms;
            let replaced_connection = if matches!(&endpoint, RegistrationEndpoint::WssRenew { .. })
            {
                // The same connection re-registers in band; its binding must
                // stay live or the renewed data channel would be unusable.
                None
            } else {
                session.slots[slot_index]
                    .as_ref()
                    .and_then(|existing| existing.endpoint(transport))
                    .and_then(SlotEndpoint::connection)
            };
            if let Some(existing) = &session.slots[slot_index] {
                if existing.device_id != body.device_id {
                    return Err(MeshError::new(ErrorCode::RelayRejected));
                }
            }
            let other = 1 - slot_index;
            if let Some(existing) = &session.slots[other] {
                if existing.device_id == body.device_id {
                    return Err(MeshError::new(ErrorCode::RelayRejected));
                }
            }
            match &endpoint {
                RegistrationEndpoint::WssNew { sender, .. } => {
                    if sender.is_closed() {
                        return Err(MeshError::new(ErrorCode::RelayUnavailable));
                    }
                }
                RegistrationEndpoint::WssRenew { connection } => {
                    let matches = session.slots[slot_index]
                        .as_ref()
                        .and_then(|slot| slot.endpoint(Transport::Wss))
                        .and_then(SlotEndpoint::connection)
                        == Some(*connection);
                    if !matches {
                        return Err(MeshError::new(ErrorCode::RelayRejected));
                    }
                }
                RegistrationEndpoint::Udp(_) => {}
            }
            let slot = session.slots[slot_index].get_or_insert_with(|| Slot::new(body.device_id));
            match endpoint {
                RegistrationEndpoint::Udp(address) => {
                    slot.set(SlotEndpoint::udp(address));
                }
                RegistrationEndpoint::WssNew { connection, sender } => {
                    slot.set(SlotEndpoint::wss(connection, sender));
                }
                RegistrationEndpoint::WssRenew { .. } => {}
            }
            session.last_activity_ms = now;
            let peer_ready = session.slots[other]
                .as_ref()
                .map(Slot::has_endpoint)
                .unwrap_or(false);
            let session_id = session.session_id;
            let peer_udp = session.slots[other]
                .as_ref()
                .and_then(|peer| peer.endpoint(Transport::Udp))
                .and_then(|endpoint| match endpoint {
                    SlotEndpoint::Udp(address) => Some(*address),
                    SlotEndpoint::Wss { .. } => None,
                });
            let peer_notice = session.slots[other]
                .as_ref()
                .and_then(|peer| peer.preferred(transport).cloned())
                .map(|peer_endpoint| {
                    (
                        peer_endpoint,
                        RelayAck {
                            version: P1_WIRE_VERSION,
                            session_id,
                            slot: other as u8,
                            peer_ready: true,
                            ticket_generation: generation,
                            expires_at_ms: expiry,
                            registration_ack: false,
                            // Tell the already-registered peer where this
                            // registration came from, so it can start the
                            // direct punch toward the domestic mapping that
                            // STUN may not be able to discover.
                            peer_udp_endpoint: self_udp.map(|address| address.to_string()),
                        }
                        .encode(),
                    )
                });
            let self_ack = RelayAck {
                version: P1_WIRE_VERSION,
                session_id,
                slot: slot_index as u8,
                peer_ready,
                ticket_generation: generation,
                expires_at_ms: expiry,
                registration_ack: true,
                peer_udp_endpoint: peer_udp.map(|address| address.to_string()),
            }
            .encode()?;
            let peer_notice = match peer_notice {
                Some((address, encoded)) => Some((address, encoded?)),
                None => None,
            };
            (self_ack, peer_ready, peer_notice, replaced_connection)
        };
        if let Some(connection) = replaced_connection {
            if let Ok(mut bindings) = self.wss_bindings.lock() {
                bindings.remove(&connection);
            }
        }
        Ok(Registration {
            ack,
            peer_ready,
            peer_notice,
            session_key,
            slot: slot_index as u8,
        })
    }

    fn route_data(
        &self,
        data: &RelayData,
        sender: &Sender,
    ) -> Result<Option<(SlotEndpoint, Vec<u8>)>, MeshError> {
        if data.payload.len() > MAX_RELAY_DATA {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        let payload_len = data.payload.len();
        let now = now_ms();
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let session = sessions
            .get_mut(&data.session_id.to_hex())
            .ok_or_else(|| MeshError::new(ErrorCode::RelayRejected))?;
        if session.expires_at_ms <= now {
            return Err(MeshError::new(ErrorCode::RelayRejected));
        }
        if session.token.ct_eq(&data.token).unwrap_u8() != 1 {
            return Err(MeshError::new(ErrorCode::RelayRejected));
        }
        let sender_transport = match sender {
            Sender::Udp(_) => Transport::Udp,
            Sender::Wss { .. } => Transport::Wss,
        };
        let sender_index = match sender {
            Sender::Udp(address) => session.slots.iter().position(|slot| {
                slot.as_ref()
                    .and_then(|slot| slot.endpoint(Transport::Udp))
                    .map(|endpoint| {
                        matches!(endpoint, SlotEndpoint::Udp(candidate) if candidate == address)
                    })
                    .unwrap_or(false)
            }),
            Sender::Wss { connection } => session.slots.iter().position(|slot| {
                slot.as_ref()
                    .and_then(|slot| slot.endpoint(Transport::Wss))
                    .map(|endpoint| endpoint.connection() == Some(*connection))
                    .unwrap_or(false)
            }),
        }
        .ok_or_else(|| MeshError::new(ErrorCode::RelayRejected))?;
        let other = 1 - sender_index;
        let Some(target) = session.slots[other]
            .as_ref()
            .and_then(|slot| slot.preferred(sender_transport))
            .cloned()
        else {
            return Ok(None);
        };
        if !session.allow(now, payload_len) {
            self.rate_limited_packets.fetch_add(1, Ordering::Relaxed);
            self.rate_limited_bytes
                .fetch_add(payload_len as u64, Ordering::Relaxed);
            return Err(MeshError::new(ErrorCode::ControllerRejected));
        }
        session.last_activity_ms = now;
        Ok(Some((target, data.payload.clone())))
    }

    async fn deliver(&self, endpoint: &SlotEndpoint, bytes: &[u8]) -> Result<(), MeshError> {
        match endpoint {
            SlotEndpoint::Udp(address) => {
                if bytes.is_empty() {
                    return Ok(());
                }
                let socket = self.udp_socket().ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::RelayUnavailable,
                        "UDP relay transport is not running",
                    )
                })?;
                socket.send_to(bytes, address).await.map_err(|error| {
                    MeshError::with_context(ErrorCode::RelayUnavailable, error.to_string())
                })?;
                Ok(())
            }
            SlotEndpoint::Wss { connection, sender } => {
                if bytes.is_empty() {
                    return Ok(());
                }
                sender
                    .try_send(WssOutbound::Binary(bytes.to_vec()))
                    .map_err(|error| {
                        self.wss_backpressure.fetch_add(1, Ordering::Relaxed);
                        self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                        let _ = connection;
                        MeshError::with_context(
                            ErrorCode::Backpressure,
                            format!("WSS peer queue is full or closed: {error}"),
                        )
                    })
            }
        }
    }

    async fn handle_ws_renewal(&self, connection: u64, bytes: &[u8]) -> Result<Vec<u8>, MeshError> {
        let registration = RelayRegistration::decode(bytes)?;
        let result = self.register(&registration, RegistrationEndpoint::WssRenew { connection })?;
        if let Some((endpoint, ack)) = &result.peer_notice {
            let _ = self.deliver(endpoint, ack).await;
        }
        Ok(result.ack)
    }

    async fn handle_ws_data(&self, connection: u64, bytes: &[u8]) -> Result<(), MeshError> {
        let binding = self
            .wss_bindings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&connection)
            .cloned()
            .ok_or_else(|| MeshError::new(ErrorCode::RelayRejected))?;
        let data = RelayData::decode(bytes)?;
        if data.session_id != binding.session_id {
            return Err(MeshError::new(ErrorCode::RelayRejected));
        }
        let (target, payload) = match self.route_data(&data, &Sender::Wss { connection })? {
            Some(value) => value,
            None => {
                if verbose() {
                    eprintln!(
                        "meshvia-relay: no target slot for WSS session {}",
                        data.session_id.to_hex()
                    );
                }
                return Ok(());
            }
        };
        if payload.is_empty() {
            return Ok(());
        }
        self.deliver(&target, &payload).await?;
        self.wss_messages.fetch_add(1, Ordering::Relaxed);
        self.forwarded_packets.fetch_add(1, Ordering::Relaxed);
        self.forwarded_bytes
            .fetch_add(payload.len() as u64, Ordering::Relaxed);
        Ok(())
    }

    async fn handle_ws_connection<S>(
        self: Arc<Self>,
        stream: S,
        peer: Option<SocketAddr>,
        policy: WssServerPolicy,
    ) where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let mut websocket =
            match tokio::time::timeout(policy.handshake_timeout, accept_relay_websocket(stream))
                .await
            {
                Ok(Ok(websocket)) => websocket,
                Ok(Err(error)) => {
                    self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                    if verbose() {
                        eprintln!("meshvia-relay: WSS upgrade rejected: {error}");
                    }
                    return;
                }
                Err(_) => {
                    self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            };
        let first = tokio::time::timeout(policy.handshake_timeout, websocket.next()).await;
        let registration_bytes = match first {
            Ok(Some(Ok(Message::Binary(bytes)))) if bytes.starts_with(RELAY_REGISTER_MAGIC) => {
                bytes.to_vec()
            }
            _ => {
                self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                let _ = close_ws(&mut websocket, CloseCode::Policy, "registration required").await;
                return;
            }
        };
        let connection = self.next_connection.fetch_add(1, Ordering::Relaxed);
        let (sender, mut receiver) = mpsc::channel(WSS_QUEUE_DEPTH);
        let registration = match RelayRegistration::decode(&registration_bytes) {
            Ok(registration) => registration,
            Err(_) => {
                self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                let _ = close_ws(&mut websocket, CloseCode::Policy, "invalid registration").await;
                return;
            }
        };
        let result = match self.register(
            &registration,
            RegistrationEndpoint::WssNew {
                connection,
                sender: sender.clone(),
            },
        ) {
            Ok(result) => result,
            Err(error) => {
                self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                if verbose() {
                    eprintln!("meshvia-relay: rejected WSS registration from {peer:?}: {error}");
                }
                let _ = close_ws(&mut websocket, CloseCode::Policy, "registration rejected").await;
                return;
            }
        };
        // The session slot owns the only sender. Dropping this local clone
        // means replacing the slot (duplicate connection) closes this handler
        // instead of leaving an orphaned receiver alive.
        drop(sender);
        {
            let mut bindings = self
                .wss_bindings
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            bindings.insert(
                connection,
                WssBinding {
                    session_id: registration.ticket.body.session_id,
                },
            );
        }
        self.wss_connections.fetch_add(1, Ordering::Relaxed);
        if let Some((endpoint, ack)) = &result.peer_notice {
            let _ = self.deliver(endpoint, ack).await;
        }
        if websocket
            .send(Message::Binary(result.ack.clone().into()))
            .await
            .is_err()
        {
            self.cleanup_wss(connection, &result.session_key, result.slot)
                .await;
            return;
        }
        if verbose() {
            eprintln!(
                "meshvia-relay: registered WSS session {} slot {} peer_ready {} peer={peer:?}",
                registration.ticket.body.session_id.to_hex(),
                result.slot,
                result.peer_ready
            );
        }

        let (mut sink, mut source) = websocket.split();
        let mut ping = tokio::time::interval(policy.ping_interval);
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ping.reset();
        let mut last_activity = tokio::time::Instant::now();
        loop {
            tokio::select! {
                outgoing = receiver.recv() => {
                    match outgoing {
                        Some(WssOutbound::Binary(bytes)) => {
                            if sink.send(Message::Binary(bytes.into())).await.is_err() {
                                break;
                            }
                        }
                        Some(WssOutbound::Close) | None => {
                            let _ = sink.send(Message::Close(Some(CloseFrame {
                                code: CloseCode::Normal,
                                reason: "relay session closed".into(),
                            }))).await;
                            break;
                        }
                    }
                }
                message = source.next() => {
                    match message {
                        Some(Ok(Message::Binary(bytes))) => {
                            last_activity = tokio::time::Instant::now();
                            if bytes.starts_with(RELAY_REGISTER_MAGIC) {
                                // In-band re-registration of the same WSS
                                // connection. The renewed ticket extends the
                                // session authorization without closing the
                                // data channel or touching the other transport.
                                match self.handle_ws_renewal(connection, &bytes).await {
                                    Ok(ack) => {
                                        if sink.send(Message::Binary(ack.into())).await.is_err() {
                                            break;
                                        }
                                    }
                                    Err(error) => {
                                        self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                                        if verbose() {
                                            eprintln!(
                                                "meshvia-relay: WSS renewal rejected: {error}"
                                            );
                                        }
                                    }
                                }
                                continue;
                            }
                            if bytes.len() > MAX_WSS_MESSAGE || !bytes.starts_with(RELAY_DATA_MAGIC) {
                                self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                                let _ = sink.send(Message::Close(Some(CloseFrame {
                                    code: CloseCode::Policy,
                                    reason: "invalid relay data message".into(),
                                }))).await;
                                break;
                            }
                            if let Err(error) = self.handle_ws_data(connection, &bytes).await {
                                self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                                if verbose() {
                                    eprintln!("meshvia-relay: WSS data rejected: {error}");
                                }
                                if error.code == ErrorCode::Backpressure {
                                    // The receiving peer is not keeping up. Drop its
                                    // slot, which closes its connection and prevents
                                    // unbounded buffering.
                                    self.drop_backpressured_peer(&result.session_key, result.slot)
                                        .await;
                                }
                            }
                        }
                        Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => {
                            last_activity = tokio::time::Instant::now();
                        }
                        Some(Ok(Message::Close(_))) | None => break,
                        Some(Ok(Message::Text(_))) => {
                            self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                            let _ = sink.send(Message::Close(Some(CloseFrame {
                                code: CloseCode::Unsupported,
                                reason: "binary messages only".into(),
                            }))).await;
                            break;
                        }
                        Some(Ok(Message::Frame(_))) => {}
                        Some(Err(error)) => {
                            self.wss_rejected.fetch_add(1, Ordering::Relaxed);
                            if verbose() {
                                eprintln!("meshvia-relay: WSS receive error: {error}");
                            }
                            break;
                        }
                    }
                }
                _ = ping.tick() => {
                    if last_activity.elapsed() > policy.idle_timeout {
                        let _ = sink.send(Message::Close(Some(CloseFrame {
                            code: CloseCode::Away,
                            reason: "relay idle timeout".into(),
                        }))).await;
                        break;
                    }
                    if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
        self.cleanup_wss(connection, &result.session_key, result.slot)
            .await;
    }

    async fn drop_backpressured_peer(&self, session_key: &str, sender_slot: u8) {
        let peer_slot = 1 - sender_slot as usize;
        let endpoint = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match sessions.get_mut(session_key) {
                Some(session) => session.slots[peer_slot]
                    .as_mut()
                    .and_then(|slot| slot.wss.take()),
                None => None,
            }
        };
        if let Some(SlotEndpoint::Wss { connection, sender }) = endpoint {
            let _ = sender.try_send(WssOutbound::Close);
            if let Ok(mut bindings) = self.wss_bindings.lock() {
                bindings.remove(&connection);
            }
        }
    }

    async fn cleanup_wss(&self, connection: u64, session_key: &str, slot: u8) {
        {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(session) = sessions.get_mut(session_key) {
                if let Some(slot) = session.slots[slot as usize].as_mut() {
                    let matches =
                        slot.wss.as_ref().and_then(SlotEndpoint::connection) == Some(connection);
                    if matches {
                        slot.wss = None;
                    }
                }
            }
        }
        if let Ok(mut bindings) = self.wss_bindings.lock() {
            bindings.remove(&connection);
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Sender {
    Udp(SocketAddr),
    Wss { connection: u64 },
}

struct ActiveConnection(Arc<Relay>);

impl Drop for ActiveConnection {
    fn drop(&mut self) {
        self.0.wss_active.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Relay {
    /// Reserves one of the bounded WSS connection slots before spawning. The
    /// returned guard decrements the counter on every exit path, including TLS
    /// and WebSocket handshake failures.
    fn acquire_wss_slot(self: &Arc<Self>, max_connections: usize) -> Option<ActiveConnection> {
        let mut current = self.wss_active.load(Ordering::Relaxed);
        loop {
            if current >= max_connections {
                return None;
            }
            match self.wss_active.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(ActiveConnection(self.clone())),
                Err(observed) => current = observed,
            }
        }
    }
}

async fn close_ws<S>(
    websocket: &mut tokio_tungstenite::WebSocketStream<S>,
    code: CloseCode,
    reason: &'static str,
) -> Result<(), tokio_tungstenite::tungstenite::Error>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    websocket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await
}

async fn health(State(relay): State<Arc<Relay>>) -> Json<serde_json::Value> {
    let sessions = relay
        .sessions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .len();
    Json(serde_json::json!({
        "service": "relay",
        "service_version": env!("CARGO_PKG_VERSION"),
        "build": meshvia_types::BuildIdentity::current(env!("CARGO_PKG_VERSION")),
        "protocol_domain": "MESH/1-P1",
        "status": "p1-ready",
        "sessions": sessions,
        "max_sessions": relay.policy.max_sessions,
        "rate_bytes_per_sec": relay.policy.rate_bytes_per_sec,
        "rate_burst_bytes": relay.policy.rate_burst_bytes,
        "rate_packets_per_sec": relay.policy.rate_packets_per_sec,
        "rate_packet_burst": relay.policy.rate_packet_burst,
        "wss_queue_depth": WSS_QUEUE_DEPTH,
        "forwarded_packets": relay.forwarded_packets.load(Ordering::Relaxed),
        "forwarded_bytes": relay.forwarded_bytes.load(Ordering::Relaxed),
        "rejected": relay.rejected.load(Ordering::Relaxed),
        "rate_limited_packets": relay.rate_limited_packets.load(Ordering::Relaxed),
        "rate_limited_bytes": relay.rate_limited_bytes.load(Ordering::Relaxed),
        "wss_backpressure": relay.wss_backpressure.load(Ordering::Relaxed),
        "revoked_sessions": relay.revoked_sessions.load(Ordering::Relaxed),
        "revoked_devices": relay
            .revoked_devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len(),
        "wss_connections": relay.wss_connections.load(Ordering::Relaxed),
        "wss_active": relay.wss_active.load(Ordering::Relaxed),
        "wss_messages": relay.wss_messages.load(Ordering::Relaxed),
        "wss_rejected": relay.wss_rejected.load(Ordering::Relaxed)
    }))
}

async fn revoke(
    State(relay): State<Arc<Relay>>,
    Json(signed): Json<SignedByController<RelayRevocationNotice>>,
) -> (axum::http::StatusCode, Json<serde_json::Value>) {
    use axum::http::StatusCode;
    let now = now_ms();
    let verified = signed.verify(
        Some(&relay.controller_public),
        meshvia_connect::wire::CONTROLLER_KIND_RELAY_REVOCATION,
    );
    if let Err(error) = verified {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"ok": false, "error": error})),
        );
    }
    let notice = &signed.body;
    if notice.version != P1_WIRE_VERSION
        || notice.issued_at_ms.abs_diff(now) > meshvia_connect::wire::MAX_CONTROL_CLOCK_SKEW_MS
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok": false, "error": "stale revocation notice"})),
        );
    }
    let removed = relay.revoke_device(notice.network_id, notice.device_id);
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "removed_sessions": removed,
            "epoch": notice.epoch
        })),
    )
}

pub fn parse_public_key(value: &str) -> Result<[u8; 32], MeshError> {
    hex::decode(value.trim())
        .map_err(|_| MeshError::new(ErrorCode::InvalidConfiguration))?
        .try_into()
        .map_err(|_| MeshError::new(ErrorCode::InvalidConfiguration))
}

pub use meshvia_connect::wss::server_tls_config;

#[cfg(test)]
mod tests {
    use super::*;

    fn rate(
        bytes_per_sec: u64,
        burst_bytes: u64,
        packets_per_sec: u64,
        burst_packets: u64,
    ) -> SessionRate {
        SessionRate::new(
            &RelayPolicy {
                rate_bytes_per_sec: bytes_per_sec,
                rate_burst_bytes: burst_bytes,
                rate_packets_per_sec: packets_per_sec,
                rate_packet_burst: burst_packets,
                max_sessions: 16,
            },
            1_000,
        )
    }

    #[test]
    fn default_policy_preserves_the_historical_rate_and_limits() {
        let policy = RelayPolicy::default();
        assert_eq!(policy.rate_bytes_per_sec, 2_000_000);
        assert_eq!(policy.rate_burst_bytes, 2_000_000);
        assert_eq!(policy.rate_packets_per_sec, 2_000);
        assert_eq!(policy.rate_packet_burst, 2_000);
        assert_eq!(policy.max_sessions, 4_096);
        assert!(policy.validate().is_ok());
    }

    #[test]
    fn a_burst_is_admitted_then_the_sustained_rate_applies() {
        let mut bucket = rate(1_000, 2_000, 1_000, 10);
        assert!(bucket.allow(1_000, 2_000), "initial burst must pass");
        assert!(!bucket.allow(1_000, 1), "empty bucket must reject");
        assert!(bucket.allow(2_000, 1_000), "one second refills 1000 bytes");
        assert!(!bucket.allow(2_000, 1));
        assert!(bucket.allow(3_000, 1_000));
    }

    #[test]
    fn refill_is_capped_at_the_configured_burst() {
        let mut bucket = rate(1_000, 2_000, 1_000, 10);
        assert!(bucket.allow(1_000, 2_000));
        assert!(
            bucket.allow(100_000, 2_000),
            "idle refill cannot exceed burst"
        );
        assert!(!bucket.allow(100_000, 1));
    }

    #[test]
    fn the_packet_budget_is_independent_of_the_byte_budget() {
        let mut bucket = rate(1_000_000, 1_000_000, 2, 2);
        assert!(bucket.allow(1_000, 1));
        assert!(bucket.allow(1_000, 1));
        assert!(
            !bucket.allow(1_000, 1),
            "small packets must still obey the packet budget"
        );
        assert!(bucket.allow(1_500, 1));
    }

    #[test]
    fn sessions_do_not_share_a_bucket() {
        let mut first = rate(1_000, 1_000, 10, 10);
        let mut second = rate(1_000, 1_000, 10, 10);
        assert!(first.allow(1_000, 1_000));
        assert!(!first.allow(1_000, 1));
        assert!(
            second.allow(1_000, 1_000),
            "a saturated session must not starve another session"
        );
    }

    #[test]
    fn invalid_policies_are_rejected_instead_of_forwarding_nothing() {
        assert!(RelayPolicy {
            rate_bytes_per_sec: 0,
            ..RelayPolicy::default()
        }
        .validate()
        .is_err());
        assert!(RelayPolicy {
            max_sessions: 0,
            ..RelayPolicy::default()
        }
        .validate()
        .is_err());
        assert!(RelayPolicy {
            rate_burst_bytes: 1,
            ..RelayPolicy::default()
        }
        .validate()
        .is_err());
        assert!(RelayPolicy {
            rate_packet_burst: 0,
            ..RelayPolicy::default()
        }
        .validate()
        .is_err());
    }
}
