//! MeshVia P1 WebSocket-over-TLS relay transport.
//!
//! This module is a transport only. It authenticates the relay with standard
//! TLS certificate and hostname verification, then carries the existing
//! controller-signed relay registration and opaque Noise frames as WebSocket
//! binary messages. It never owns device identity state, Noise keys, relay
//! tickets or session authorization; those remain in `connection` and the
//! controller.
//!
//! Security properties:
//! - Only `wss://` URLs are accepted. There is no implicit plaintext fallback.
//! - The URL must not contain userinfo, a query or a fragment, so bearer
//!   material cannot be placed in request logs. Registration travels in the
//!   first binary message body.
//! - TLS uses rustls with system roots by default. A controller/test CA can be
//!   supplied explicitly; certificate or hostname verification failures are
//!   fatal and never retried on an insecure path.
//! - Messages, frames and queues are bounded. A slow relay applies
//!   backpressure instead of growing memory without limit.
//! - Disconnects are retried with bounded exponential backoff. A rejected
//!   ticket, policy close or TLS verification failure is fatal, not retried.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{client_async_with_config, WebSocketStream};
use url::Url;

use meshvia_types::{ErrorCode, MeshError};

use crate::control::RelayTicketBody;
use crate::identity::DeviceIdentity;
use crate::relay::RelayRegistration;
use crate::wire::SignedByController;

pub const RELAY_WSS_PATH: &str = "/meshvia/relay";
pub const RELAY_WSS_SUBPROTOCOL: &str = "meshvia-p1-relay.v1";
/// Registration is at most `MAX_RELAY_REGISTRATION` bytes plus magic. Keeping
/// the WebSocket bound slightly above that rejects oversized frames before
/// they are copied into session state.
pub const MAX_WSS_MESSAGE: usize = crate::relay::MAX_RELAY_REGISTRATION + 8;
pub const DEFAULT_WSS_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_WSS_PING_INTERVAL: Duration = Duration::from_secs(25);
pub const DEFAULT_WSS_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
pub const DEFAULT_WSS_RECONNECT_ATTEMPTS: u32 = 5;

#[derive(Debug, Clone)]
pub struct WssOptions {
    pub url: String,
    /// Explicit PEM trust anchor for isolated tests or a pinned Relay CA.
    /// `None` uses the platform root store.
    pub ca_file: Option<PathBuf>,
    pub endpoint_resolver: Option<Arc<crate::endpoint_resolver::EndpointResolver>>,
    pub connect_timeout: Duration,
    pub ping_interval: Duration,
    pub idle_timeout: Duration,
    pub max_reconnect_attempts: u32,
}

impl WssOptions {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            ca_file: None,
            endpoint_resolver: None,
            connect_timeout: DEFAULT_WSS_CONNECT_TIMEOUT,
            ping_interval: DEFAULT_WSS_PING_INTERVAL,
            idle_timeout: DEFAULT_WSS_IDLE_TIMEOUT,
            max_reconnect_attempts: DEFAULT_WSS_RECONNECT_ATTEMPTS,
        }
    }

    pub fn with_ca_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.ca_file = Some(path.into());
        self
    }
}

/// Builds a fresh relay registration for every connection. The relay's
/// anti-replay cache is keyed by device + nonce, so reusing one registration
/// across reconnects would be rejected; the ticket stays the same while the
/// timestamp, nonce and device signature are regenerated.
#[derive(Clone)]
pub struct WssRegistrationSource {
    ticket: SignedByController<RelayTicketBody>,
    identity: Arc<DeviceIdentity>,
}

impl WssRegistrationSource {
    pub fn new(ticket: SignedByController<RelayTicketBody>, identity: Arc<DeviceIdentity>) -> Self {
        Self { ticket, identity }
    }

    pub fn build(&self) -> Result<Vec<u8>, MeshError> {
        RelayRegistration::build(self.ticket.clone(), &self.identity)?.encode()
    }
}

impl std::fmt::Debug for WssRegistrationSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WssRegistrationSource")
            .field("session_id", &self.ticket.body.session_id)
            .field("slot", &self.ticket.body.slot)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum WssEvent {
    /// One binary message forwarded by the relay. It is either `MVACK1`
    /// control data, an opaque P1 frame, or an explicit protocol rejection.
    Message(Vec<u8>),
    /// The underlying WebSocket was re-established and registration was sent
    /// again. The caller should rekey because frames may have been lost.
    Reconnected { attempt: u32 },
    /// The transport is permanently closed. No further events are delivered.
    Closed { error: MeshError },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WssState {
    Connecting,
    Open,
    Reconnecting,
    Closed,
}

enum WssCommand {
    Binary(Vec<u8>),
    Close,
}

/// A supervised WSS transport. It owns no session state; dropping it closes
/// the socket and bounded queues.
pub struct WssRelayClient {
    url: String,
    outgoing: mpsc::Sender<WssCommand>,
    incoming: mpsc::Receiver<WssEvent>,
    user_closed: Arc<AtomicBool>,
    registration: Arc<RwLock<WssRegistrationSource>>,
    supervisor: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for WssRelayClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WssRelayClient")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

impl WssRelayClient {
    pub async fn connect(
        options: WssOptions,
        registration: WssRegistrationSource,
    ) -> Result<Self, MeshError> {
        let parsed = parse_wss_url(&options.url)?;
        let tls = client_tls_config(options.ca_file.as_deref())?;
        let (stream, negotiated) =
            connect_stream(&parsed, &tls, &options, registration.build()?).await?;
        let (outgoing_tx, outgoing_rx) = mpsc::channel(256);
        let (incoming_tx, incoming_rx) = mpsc::channel(256);
        let user_closed = Arc::new(AtomicBool::new(false));
        let closed = user_closed.clone();
        let supervisor_options = options.clone();
        let registration = Arc::new(RwLock::new(registration));
        let supervisor_registration = registration.clone();
        let supervisor = tokio::spawn(async move {
            supervise(
                stream,
                negotiated,
                parsed,
                tls,
                supervisor_options,
                supervisor_registration,
                outgoing_rx,
                incoming_tx,
                closed,
            )
            .await;
        });
        Ok(Self {
            url: options.url,
            outgoing: outgoing_tx,
            incoming: incoming_rx,
            user_closed,
            registration,
            supervisor,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Sends one already-encoded relay message. The bounded queue applies
    /// backpressure; a full or closed queue is a transport failure, never a
    /// silent drop.
    pub async fn send(&self, bytes: Vec<u8>) -> Result<(), MeshError> {
        if bytes.len() > MAX_WSS_MESSAGE {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        tokio::time::timeout(
            Duration::from_secs(10),
            self.outgoing.send(WssCommand::Binary(bytes)),
        )
        .await
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::RelayUnavailable,
                "WSS send queue remained full; relay is not keeping up",
            )
        })?
        .map_err(|_| MeshError::new(ErrorCode::RelayUnavailable))
    }

    pub async fn recv(&mut self) -> Option<WssEvent> {
        self.incoming.recv().await
    }

    /// Replaces the ticket used by future reconnect registrations. The current
    /// connection keeps its data channel; renewal is sent in-band by the
    /// connection session.
    pub fn update_registration(&self, source: WssRegistrationSource) {
        if let Ok(mut slot) = self.registration.write() {
            *slot = source;
        }
    }

    pub async fn close(mut self) {
        self.user_closed.store(true, Ordering::Relaxed);
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            self.outgoing.send(WssCommand::Close),
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(2), &mut self.supervisor).await;
    }
}

impl Drop for WssRelayClient {
    fn drop(&mut self) {
        self.user_closed.store(true, Ordering::Relaxed);
        self.supervisor.abort();
    }
}

fn parse_wss_url(value: &str) -> Result<Url, MeshError> {
    let parsed = Url::parse(value).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("relay WSS URL is invalid: {error}"),
        )
    })?;
    if parsed.scheme() != "wss" {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "relay WSS URL must use wss://; plaintext ws:// is not accepted",
        ));
    }
    if parsed.host_str().is_none() {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "relay WSS URL has no host",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "relay WSS URL must not contain userinfo",
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "relay WSS URL must not contain a query or fragment",
        ));
    }
    Ok(parsed)
}

fn client_tls_config(ca_file: Option<&Path>) -> Result<Arc<ClientConfig>, MeshError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = RootCertStore::empty();
    match ca_file {
        Some(path) => {
            let bytes = std::fs::read(path).map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("reading relay CA {} failed: {error}", path.display()),
                )
            })?;
            let certs = CertificateDer::pem_slice_iter(&bytes)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        format!("relay CA PEM is invalid: {error}"),
                    )
                })?;
            if certs.is_empty() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "relay CA PEM contains no certificates",
                ));
            }
            for cert in certs {
                roots.add(cert).map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        format!("relay CA certificate is invalid: {error}"),
                    )
                })?;
            }
        }
        None => {
            let native = rustls_native_certs::load_native_certs();
            for cert in native.certs {
                let _ = roots.add(cert);
            }
            if roots.is_empty() {
                return Err(MeshError::with_context(
                    ErrorCode::TlsVerificationFailed,
                    "no platform trust anchors are available for WSS",
                ));
            }
        }
    }
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("TLS protocol configuration failed: {error}"),
            )
        })?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

async fn connect_stream(
    url: &Url,
    tls: &Arc<ClientConfig>,
    options: &WssOptions,
    registration: Vec<u8>,
) -> Result<(WsStream, bool), MeshError> {
    let stream = tls_connect(
        url,
        tls,
        options.connect_timeout,
        options.endpoint_resolver.as_deref(),
    )
    .await?;
    let request = websocket_request(url)?;
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_WSS_MESSAGE);
    config.max_frame_size = Some(MAX_WSS_MESSAGE);
    let handshake = tokio::time::timeout(
        options.connect_timeout,
        client_async_with_config(request, stream, Some(config)),
    )
    .await
    .map_err(|_| {
        MeshError::with_context(ErrorCode::RelayUnavailable, "WebSocket upgrade timed out")
    })?;
    let (mut websocket, response) = handshake.map_err(|error| {
        MeshError::with_context(
            ErrorCode::RelayUnavailable,
            format!("WebSocket upgrade failed: {error}"),
        )
    })?;
    let negotiated = response
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|value| value.to_str().ok())
        .map(|value| value == RELAY_WSS_SUBPROTOCOL)
        .unwrap_or(false);
    if !negotiated {
        let _ = websocket.close(None).await;
        return Err(MeshError::with_context(
            ErrorCode::ProtocolVersionMismatch,
            "relay did not negotiate the MeshVia relay WebSocket subprotocol",
        ));
    }
    websocket
        .send(Message::Binary(registration.into()))
        .await
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::RelayUnavailable,
                format!("sending WSS registration failed: {error}"),
            )
        })?;
    Ok((websocket, negotiated))
}

async fn tls_connect(
    url: &Url,
    tls: &Arc<ClientConfig>,
    timeout: Duration,
    resolver: Option<&crate::endpoint_resolver::EndpointResolver>,
) -> Result<TlsStream, MeshError> {
    let host = url
        .host_str()
        .ok_or_else(|| MeshError::new(ErrorCode::InvalidConfiguration))?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| MeshError::new(ErrorCode::InvalidConfiguration))?;
    let connect = async {
        let addresses = match resolver {
            Some(resolver) => resolver.lookup(host, port).await?,
            None => tokio::net::lookup_host((host, port)).await?.collect(),
        };
        tokio::net::TcpStream::connect(addresses.as_slice()).await
    };
    let tcp = tokio::time::timeout(timeout, connect)
        .await
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::RelayUnavailable,
                format!("TCP connect to {host}:{port} timed out"),
            )
        })?
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::RelayUnavailable,
                format!("TCP connect to {host}:{port} failed: {error}"),
            )
        })?;
    let _ = tcp.set_nodelay(true);
    let server_name = ServerName::try_from(host.to_owned()).map_err(|_| {
        MeshError::with_context(
            ErrorCode::TlsVerificationFailed,
            format!("WSS host {host:?} is not a valid TLS server name"),
        )
    })?;
    let connector = tokio_rustls::TlsConnector::from(tls.clone());
    tokio::time::timeout(timeout, connector.connect(server_name, tcp))
        .await
        .map_err(|_| {
            MeshError::with_context(ErrorCode::RelayUnavailable, "TLS handshake timed out")
        })?
        .map_err(map_tls_error)
}

fn map_tls_error(error: std::io::Error) -> MeshError {
    if let Some(rustls_error) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    {
        if matches!(rustls_error, rustls::Error::InvalidCertificate(_)) {
            return MeshError::with_context(
                ErrorCode::TlsVerificationFailed,
                format!("relay TLS certificate verification failed: {rustls_error}"),
            );
        }
        return MeshError::with_context(
            ErrorCode::RelayUnavailable,
            format!("relay TLS handshake failed: {rustls_error}"),
        );
    }
    MeshError::with_context(
        ErrorCode::RelayUnavailable,
        format!("relay TLS I/O failed: {error}"),
    )
}

fn websocket_request(
    url: &Url,
) -> Result<tokio_tungstenite::tungstenite::handshake::client::Request, MeshError> {
    let mut request = url.as_str().into_client_request().map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("building the WebSocket request failed: {error}"),
        )
    })?;
    request.headers_mut().insert(
        "sec-websocket-protocol",
        RELAY_WSS_SUBPROTOCOL
            .parse()
            .map_err(|_| MeshError::new(ErrorCode::InvalidConfiguration))?,
    );
    Ok(request)
}

type TlsStream = tokio_rustls::client::TlsStream<tokio::net::TcpStream>;
type WsStream = WebSocketStream<TlsStream>;

#[allow(clippy::too_many_arguments)]
async fn supervise(
    mut stream: WsStream,
    _negotiated: bool,
    url: Url,
    tls: Arc<ClientConfig>,
    options: WssOptions,
    registration: Arc<RwLock<WssRegistrationSource>>,
    mut outgoing: mpsc::Receiver<WssCommand>,
    incoming: mpsc::Sender<WssEvent>,
    user_closed: Arc<AtomicBool>,
) {
    let mut reconnect_attempts = 0u32;
    loop {
        let connected_at = tokio::time::Instant::now();
        let mut last_inbound = connected_at;
        let mut next_ping = last_inbound + options.ping_interval;
        let outcome = loop {
            tokio::select! {
                command = outgoing.recv() => {
                    match command {
                        Some(WssCommand::Binary(bytes)) => {
                            if let Err(error) = stream.send(Message::Binary(bytes.into())).await {
                                break TransportOutcome::Retryable(format!("WSS send failed: {error}"));
                            }
                        }
                        Some(WssCommand::Close) | None => {
                            let _ = stream.close(None).await;
                            return;
                        }
                    }
                }
                message = stream.next() => {
                    match message {
                        Some(Ok(Message::Binary(bytes))) => {
                            last_inbound = tokio::time::Instant::now();
                            // Only a connection that stayed healthy for a while
                            // clears the reconnect budget. An immediate
                            // ACK-then-close loop must not retry forever.
                            if connected_at.elapsed() >= Duration::from_secs(30) {
                                reconnect_attempts = 0;
                            }
                            if incoming.send(WssEvent::Message(bytes.to_vec())).await.is_err() {
                                return;
                            }
                        }
                        Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => {
                            last_inbound = tokio::time::Instant::now();
                        }
                        Some(Ok(Message::Close(frame))) => {
                            break classify_close(frame);
                        }
                        Some(Ok(Message::Text(_))) => {
                            break TransportOutcome::Fatal(MeshError::with_context(
                                ErrorCode::InvalidFrame,
                                "relay sent a text frame; MeshVia WSS is binary-only",
                            ));
                        }
                        Some(Ok(Message::Frame(_))) => {}
                        Some(Err(error)) => {
                            break classify_ws_error(error);
                        }
                        None => {
                            break TransportOutcome::Retryable("relay closed the WSS stream".to_owned());
                        }
                    }
                }
                _ = tokio::time::sleep_until(next_ping) => {
                    if last_inbound.elapsed() > options.idle_timeout {
                        break TransportOutcome::Retryable("relay WSS idle timeout".to_owned());
                    }
                    if let Err(error) = stream.send(Message::Ping(Vec::new().into())).await {
                        break TransportOutcome::Retryable(format!("WSS ping failed: {error}"));
                    }
                    next_ping = tokio::time::Instant::now() + options.ping_interval;
                }
            }
        };
        if user_closed.load(Ordering::Relaxed) {
            return;
        }
        let reason = match outcome {
            TransportOutcome::Fatal(error) => {
                if connect_debug() {
                    eprintln!("wss: fatal transport error: {error}");
                }
                let _ = incoming.send(WssEvent::Closed { error }).await;
                return;
            }
            TransportOutcome::Retryable(reason) => {
                reconnect_attempts = reconnect_attempts.saturating_add(1);
                if connect_debug() {
                    eprintln!(
                        "wss: reconnect attempt {} after: {reason}",
                        reconnect_attempts
                    );
                }
                if reconnect_attempts > options.max_reconnect_attempts {
                    let _ = incoming
                        .send(WssEvent::Closed {
                            error: MeshError::with_context(
                                ErrorCode::RelayUnavailable,
                                format!("WSS reconnect budget exhausted: {reason}"),
                            ),
                        })
                        .await;
                    return;
                }
                reason
            }
        };
        // Reconnect with bounded exponential backoff. Each attempt builds a new
        // registration so the relay's nonce replay cache does not reject a
        // legitimate reconnect.
        loop {
            let backoff = Duration::from_millis(250 * (1u64 << reconnect_attempts.min(4)));
            tokio::time::sleep(backoff).await;
            let built = match registration
                .read()
                .map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::InvalidStateTransition,
                        "relay registration state lock is poisoned",
                    )
                })
                .and_then(|source| source.build())
            {
                Ok(bytes) => bytes,
                Err(error) => {
                    let _ = incoming.send(WssEvent::Closed { error }).await;
                    return;
                }
            };
            match connect_stream(&url, &tls, &options, built).await {
                Ok((new_stream, _)) => {
                    if connect_debug() {
                        eprintln!("wss: reconnected after {reconnect_attempts} attempt(s)");
                    }
                    stream = new_stream;
                    if incoming
                        .send(WssEvent::Reconnected {
                            attempt: reconnect_attempts,
                        })
                        .await
                        .is_err()
                    {
                        return;
                    }
                    break;
                }
                Err(error) => {
                    if connect_debug() {
                        eprintln!("wss: reconnect connect failed: {error}");
                    }
                    if error.code == ErrorCode::TlsVerificationFailed
                        || error.code == ErrorCode::ProtocolVersionMismatch
                        || error.code == ErrorCode::InvalidConfiguration
                    {
                        let _ = incoming.send(WssEvent::Closed { error }).await;
                        return;
                    }
                    reconnect_attempts = reconnect_attempts.saturating_add(1);
                    if reconnect_attempts > options.max_reconnect_attempts {
                        let _ = incoming
                            .send(WssEvent::Closed {
                                error: MeshError::with_context(
                                    ErrorCode::RelayUnavailable,
                                    format!("WSS reconnect failed after {reason}: {error}"),
                                ),
                            })
                            .await;
                        return;
                    }
                }
            }
        }
    }
}

fn connect_debug() -> bool {
    std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1")
}

enum TransportOutcome {
    Retryable(String),
    Fatal(MeshError),
}

fn classify_close(frame: Option<CloseFrame>) -> TransportOutcome {
    match frame {
        Some(frame) => match frame.code {
            CloseCode::Policy => TransportOutcome::Fatal(MeshError::with_context(
                ErrorCode::RelayRejected,
                "relay rejected the WSS registration or ticket",
            )),
            CloseCode::Protocol | CloseCode::Unsupported | CloseCode::Invalid => {
                TransportOutcome::Fatal(MeshError::with_context(
                    ErrorCode::InvalidFrame,
                    format!("relay closed the WSS connection with {:?}", frame.code),
                ))
            }
            _ => TransportOutcome::Retryable(format!(
                "relay closed the WSS connection with {:?}",
                frame.code
            )),
        },
        None => TransportOutcome::Retryable("relay closed the WSS connection".to_owned()),
    }
}

fn classify_ws_error(error: tokio_tungstenite::tungstenite::Error) -> TransportOutcome {
    use tokio_tungstenite::tungstenite::error::ProtocolError;
    use tokio_tungstenite::tungstenite::Error as WsError;
    match &error {
        // A TCP reset without a WebSocket close handshake is exactly what a
        // relay/nginx restart looks like. It must be retried, not mistaken for
        // a malicious oversized frame.
        WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake) => {
            TransportOutcome::Retryable(format!("relay WSS connection reset: {error}"))
        }
        WsError::Capacity(_) => TransportOutcome::Fatal(MeshError::with_context(
            ErrorCode::FrameTooLarge,
            format!("relay WebSocket frame rejected: {error}"),
        )),
        WsError::Protocol(_) | WsError::Utf8(_) => {
            TransportOutcome::Fatal(MeshError::with_context(
                ErrorCode::InvalidFrame,
                format!("relay WebSocket protocol violation: {error}"),
            ))
        }
        WsError::ConnectionClosed | WsError::AlreadyClosed | WsError::Io(_) => {
            TransportOutcome::Retryable(format!("relay WSS I/O error: {error}"))
        }
        _ => TransportOutcome::Retryable(format!("relay WSS error: {error}")),
    }
}

/// Server-side helper: build a rustls server config from PEM certificate chain
/// and key. TLS 1.2+ with rustls AEAD suites is the project baseline; TLS 1.3
/// is negotiated by default when the peer supports it.
pub fn server_tls_config(
    certificate_pem: &Path,
    key_pem: &Path,
) -> Result<Arc<rustls::ServerConfig>, MeshError> {
    let certificate_bytes = std::fs::read(certificate_pem).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!(
                "reading TLS certificate {} failed: {error}",
                certificate_pem.display()
            ),
        )
    })?;
    let key_bytes = std::fs::read(key_pem).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("reading TLS key {} failed: {error}", key_pem.display()),
        )
    })?;
    let certificates = CertificateDer::pem_slice_iter(&certificate_bytes)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("TLS certificate PEM is invalid: {error}"),
            )
        })?;
    if certificates.is_empty() {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "TLS certificate PEM contains no certificates",
        ));
    }
    let key = PrivateKeyDer::from_pem_slice(&key_bytes).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!("TLS key PEM is invalid: {error}"),
        )
    })?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("TLS protocol configuration failed: {error}"),
            )
        })?
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("TLS certificate and key do not match: {error}"),
            )
        })?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// Accepts a server-side WebSocket handshake and requires the MeshVia
/// subprotocol. Used by the relay's WS and WSS listeners so both paths share
/// exactly the same application protocol.
#[allow(clippy::result_large_err)] // tungstenite's callback contract uses an inline ErrorResponse.
pub async fn accept_relay_websocket<S>(stream: S) -> Result<WebSocketStream<S>, MeshError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_WSS_MESSAGE);
    config.max_frame_size = Some(MAX_WSS_MESSAGE);
    let callback = |request: &Request, mut response: Response| {
        let path_ok = request.uri().path() == RELAY_WSS_PATH;
        let protocol_ok = request
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(',')
                    .map(str::trim)
                    .any(|value| value == RELAY_WSS_SUBPROTOCOL)
            })
            .unwrap_or(false);
        if !path_ok || !protocol_ok {
            let mut rejection = ErrorResponse::new(Some(
                "MeshVia relay path or subprotocol required".to_owned(),
            ));
            *rejection.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::NOT_FOUND;
            return Err(rejection);
        }
        response.headers_mut().insert(
            "sec-websocket-protocol",
            RELAY_WSS_SUBPROTOCOL
                .parse()
                .expect("static WebSocket subprotocol is a valid header value"),
        );
        Ok(response)
    };
    tokio_tungstenite::accept_hdr_async_with_config(stream, callback, Some(config))
        .await
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::RelayRejected,
                format!("WebSocket handshake rejected: {error}"),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plaintext_and_credential_urls_are_rejected() {
        assert!(parse_wss_url("ws://127.0.0.1:9000/meshvia/relay").is_err());
        assert!(parse_wss_url("wss://user:pass@relay.example/meshvia/relay").is_err());
        assert!(parse_wss_url("wss://relay.example/meshvia/relay?token=secret").is_err());
        assert!(parse_wss_url("wss://relay.example/meshvia/relay").is_ok());
    }

    #[test]
    fn websocket_reset_is_retryable_not_a_frame_error() {
        use tokio_tungstenite::tungstenite::error::ProtocolError;
        use tokio_tungstenite::tungstenite::Error as WsError;
        assert!(matches!(
            classify_ws_error(WsError::Protocol(
                ProtocolError::ResetWithoutClosingHandshake
            )),
            TransportOutcome::Retryable(_)
        ));
        assert!(matches!(
            classify_ws_error(WsError::Protocol(ProtocolError::NonZeroReservedBits)),
            TransportOutcome::Fatal(error) if error.code == ErrorCode::InvalidFrame
        ));
    }

    #[test]
    fn close_policy_is_fatal_but_normal_close_is_retryable() {
        let policy = CloseFrame {
            code: CloseCode::Policy,
            reason: "bad ticket".into(),
        };
        assert!(matches!(
            classify_close(Some(policy)),
            TransportOutcome::Fatal(error) if error.code == ErrorCode::RelayRejected
        ));
        let normal = CloseFrame {
            code: CloseCode::Normal,
            reason: "restart".into(),
        };
        assert!(matches!(
            classify_close(Some(normal)),
            TransportOutcome::Retryable(_)
        ));
    }
}
