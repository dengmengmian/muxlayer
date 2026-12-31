//! Local proxy ingress (Mixed HTTP CONNECT + SOCKS5).
//!
//! P0 binds loopback only. A LAN or Mesh-facing proxy is deliberately not
//! implemented until authentication, ACLs and resource limits exist; binding
//! a non-loopback address fails closed. The ingress never chooses direct
//! egress by itself: it forwards every connection to the configured outbound,
//! whose capabilities were already checked by the registry.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::connections::{
    ConnectionFailure, ConnectionHandle, ConnectionMeta, ConnectionProtocol, ConnectionStatus,
    ConnectionTracker, FailureCategory, IngressTag, OutboundRef, RuleRef,
};
use crate::outbound::OutboundId;
use crate::proxy::{self, NativeProxyConfig, ProxyCredentials, ProxyTarget};

const MAX_HTTP_HEADER: usize = 16 * 1024;
// System-wide proxy usage keeps many browser keep-alive tunnels open at once;
// 64 saturated with a few tabs and made the ingress drop new connections.
const DEFAULT_MAX_CONNECTIONS: usize = 512;
const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// A UDP association lives only as long as its TCP control connection and is
/// additionally bounded by inactivity. It never outlives both.
const DEFAULT_UDP_IDLE: Duration = Duration::from_secs(60);
/// Largest UDP payload the SOCKS5 header can prefix without exceeding the
/// 65507-byte IPv4 UDP limit.
const MAX_UDP_PAYLOAD: usize = 65_507;

/// The ingress only needs a byte stream. Native HTTP/SOCKS5 and Shadowsocks
/// produce different concrete stream types, so erasing the type here keeps
/// every outbound under one capability-checked path instead of teaching the
/// ingress each protocol.
pub trait ProxyStreamIo: AsyncRead + AsyncWrite + Send {}
impl<T: AsyncRead + AsyncWrite + Send + ?Sized> ProxyStreamIo for T {}
pub type ProxyStream = Pin<Box<dyn ProxyStreamIo>>;

#[async_trait]
pub trait InboundOutbound: Send + Sync {
    /// Health checks must never initiate interactive credential requests.
    fn ready_for_background_probe(&self) -> bool {
        true
    }
    fn outbound_id(&self) -> &OutboundId;
    async fn connect(&self, target: &ProxyTarget) -> Result<ProxyStream, MeshError>;

    /// Whether this outbound has a real UDP data plane. A declaration is not a
    /// success; `udp_associate` must still open the transport.
    fn udp_supported(&self) -> bool {
        false
    }

    /// Create a per-association UDP transport. Sharing one socket across
    /// associations would let one client receive another client's responses,
    /// so every association gets its own transport.
    async fn udp_associate(&self) -> Result<Arc<dyn OutboundUdp>, MeshError> {
        Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "the selected outbound does not implement UDP relay",
        ))
    }
}

/// A UDP data plane owned by one SOCKS5 association. Implementations must not
/// fall back to a different egress when a datagram cannot be sent.
#[async_trait]
pub trait OutboundUdp: Send + Sync {
    async fn send_to(&self, target: &ProxyTarget, payload: &[u8]) -> Result<usize, MeshError>;
    async fn recv_from(&self, buffer: &mut [u8]) -> Result<(usize, ProxyTarget), MeshError>;
}

/// A resolved route for one connection. The connector is pinned when the
/// connection is routed, so an existing tunnel keeps its outbound even after
/// the user saves a new rule or switches the default exit.
#[derive(Clone)]
pub struct RouteDecision {
    pub rule: RuleRef,
    pub outbound: OutboundRef,
    pub connector: Arc<dyn InboundOutbound>,
    pub resolved_ips: Vec<IpAddr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteFailureKind {
    RuleRejected,
    DnsFailure,
    OutboundUnavailable,
    Unsupported,
}

#[derive(Debug, Clone)]
pub struct RouteFailure {
    pub kind: RouteFailureKind,
    pub rule: Option<RuleRef>,
    pub outbound: Option<OutboundRef>,
    pub error: MeshError,
}

pub struct DiagnosticRoutes {
    pub default: Result<RouteDecision, RouteFailure>,
    pub rules: Arc<dyn IngressRouter>,
}

#[async_trait]
pub trait IngressRouter: Send + Sync {
    fn recovery(&self) -> Option<Arc<crate::runtime::recovery::Recovery>> {
        None
    }
    /// A read-only selection for one diagnostic run using the live routing policy.
    fn diagnostic_routes(&self) -> Option<DiagnosticRoutes> {
        None
    }
    async fn route(&self, target: &ProxyTarget) -> Result<RouteDecision, RouteFailure>;

    /// Route with the local socket peer identity available for PROCESS-NAME
    /// rules. Routers that do not inspect process names inherit `route`.
    async fn route_for(
        &self,
        target: &ProxyTarget,
        _source: std::net::SocketAddr,
    ) -> Result<RouteDecision, RouteFailure> {
        self.route(target).await
    }

    /// Route for a flow whose source process identity was supplied by the
    /// platform ingress instead of being looked up from a socket address.
    /// Routers that do not support explicit identity inherit `route`.
    async fn route_with_identity(
        &self,
        target: &ProxyTarget,
        _process_names: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        self.route(target).await
    }

    /// Route with both process names and executable paths (PROCESS-PATH).
    /// Routers implementing only names inherit `route_with_identity`.
    async fn route_with_process(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
        _process_paths: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        self.route_with_identity(target, process_names).await
    }

    /// Classify a domain for the DNS ingress without resolving IP-CIDR rules
    /// that lack `no-resolve`; this avoids recursive DNS during DNS handling.
    async fn route_for_dns(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        self.route_with_process(target, process_names, process_paths)
            .await
    }

    /// Whether any route this router can produce has a UDP data plane. The
    /// ingress uses this to refuse an association up front when every possible
    /// exit is TCP-only; per-target failures are still recorded after that.
    fn udp_capable(&self) -> bool {
        true
    }

    /// True when this router belongs to an application policy that rejects
    /// every flow (used by the DNS ingress before per-query classification).
    fn rejects_all(&self) -> bool {
        false
    }

    /// A direct route for unmanaged LAN/local/tailnet destinations that must
    /// bypass proxy-capable global rules, matching TUN coexistence bypass
    /// semantics. Routers without a stable direct connector return None.
    fn private_direct_route(
        &self,
        _target: &ProxyTarget,
        _process_names: &[String],
        _process_paths: &[String],
    ) -> Option<RouteDecision> {
        None
    }
}

/// A hot-swappable router. New connections read the current snapshot at
/// handshake time; active connections keep the Arc they already routed to.
pub struct RouterSlot {
    current: std::sync::RwLock<Arc<dyn IngressRouter>>,
}

impl RouterSlot {
    pub fn new(router: Arc<dyn IngressRouter>) -> Arc<Self> {
        Arc::new(Self {
            current: std::sync::RwLock::new(router),
        })
    }

    pub fn current(&self) -> Arc<dyn IngressRouter> {
        self.current
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn replace(&self, router: Arc<dyn IngressRouter>) {
        *self
            .current
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = router;
    }
}

/// Router used by the low-level ingress tests and by callers that deliberately
/// pin one outbound.
pub struct StaticRouter {
    outbound: Arc<dyn InboundOutbound>,
    label: String,
    kind: String,
}

impl StaticRouter {
    pub fn new(outbound: Arc<dyn InboundOutbound>) -> Arc<Self> {
        let id = outbound.outbound_id().as_str().to_owned();
        Arc::new(Self {
            outbound,
            label: id.clone(),
            kind: "static".to_owned(),
        })
    }
}

#[async_trait]
impl IngressRouter for StaticRouter {
    async fn route(&self, _target: &ProxyTarget) -> Result<RouteDecision, RouteFailure> {
        Ok(RouteDecision {
            rule: RuleRef {
                id: "static".to_owned(),
                label: "静态出口".to_owned(),
            },
            outbound: OutboundRef {
                id: self.outbound.outbound_id().as_str().to_owned(),
                label: self.label.clone(),
                kind: self.kind.clone(),
            },
            connector: self.outbound.clone(),
            resolved_ips: Vec::new(),
        })
    }

    fn udp_capable(&self) -> bool {
        self.outbound.udp_supported()
    }
}

pub fn classify_connect_failure(
    error: &MeshError,
    outbound_kind: &str,
) -> (FailureCategory, Option<String>, Option<String>) {
    let category = match error.code {
        ErrorCode::PermissionDenied => FailureCategory::ProxyAuthentication,
        ErrorCode::PlatformTimeout | ErrorCode::ConnectionTimeout => {
            FailureCategory::UpstreamTimeout
        }
        ErrorCode::PlatformUnsupported => FailureCategory::Unsupported,
        ErrorCode::DnsResolutionFailed => FailureCategory::DnsFailure,
        ErrorCode::HandshakeFailed | ErrorCode::ProtocolVersionMismatch => {
            FailureCategory::HandshakeFailed
        }
        ErrorCode::PlatformIo | ErrorCode::PlatformClosed => {
            if outbound_kind == "direct" {
                FailureCategory::TargetUnreachable
            } else {
                FailureCategory::ProxyUnreachable
            }
        }
        _ => FailureCategory::Internal,
    };
    (
        category,
        Some(error.code.name().to_owned()),
        error.context.clone(),
    )
}

pub(crate) fn route_failure_record(failure: &RouteFailure) -> ConnectionFailure {
    let category = match failure.kind {
        RouteFailureKind::RuleRejected => FailureCategory::RuleRejected,
        RouteFailureKind::DnsFailure => FailureCategory::DnsFailure,
        RouteFailureKind::OutboundUnavailable => FailureCategory::OutboundUnavailable,
        RouteFailureKind::Unsupported => FailureCategory::Unsupported,
    };
    ConnectionFailure::new(
        category,
        Some(failure.error.code.name().to_owned()),
        failure.error.context.clone(),
    )
}

/// Wraps a native HTTP/SOCKS5 proxy configuration as an ingress outbound.
pub struct NativeProxyOutbound {
    id: OutboundId,
    config: NativeProxyConfig,
    credentials: Option<ProxyCredentials>,
    timeout: Duration,
}

impl NativeProxyOutbound {
    pub fn new(
        id: OutboundId,
        config: NativeProxyConfig,
        timeout: Duration,
    ) -> Result<Self, MeshError> {
        Self::new_with_credentials(id, config, None, timeout)
    }

    pub fn new_with_credentials(
        id: OutboundId,
        config: NativeProxyConfig,
        credentials: Option<ProxyCredentials>,
        timeout: Duration,
    ) -> Result<Self, MeshError> {
        if matches!(config.protocol, proxy::ProxyProtocol::Shadowsocks) {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "native Shadowsocks ingress is disabled until the core-selection ADR is accepted",
            ));
        }
        Ok(Self {
            id,
            config,
            credentials,
            timeout,
        })
    }
}

#[async_trait]
impl InboundOutbound for NativeProxyOutbound {
    fn outbound_id(&self) -> &OutboundId {
        &self.id
    }

    async fn connect(&self, target: &ProxyTarget) -> Result<ProxyStream, MeshError> {
        proxy::connect_tunnel_with_credentials(
            &self.config,
            self.credentials.as_ref(),
            None,
            target,
            self.timeout,
        )
        .await
    }

    fn udp_supported(&self) -> bool {
        self.config.protocol == proxy::ProxyProtocol::Socks5
    }

    async fn udp_associate(&self) -> Result<Arc<dyn OutboundUdp>, MeshError> {
        if self.config.protocol != proxy::ProxyProtocol::Socks5 {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "HTTP CONNECT has no UDP association",
            ));
        }
        let client = proxy::Socks5UdpClient::connect_with_credentials(
            &self.config.endpoint,
            self.credentials.as_ref(),
            self.timeout,
        )
        .await?;
        Ok(Arc::new(client))
    }
}

/// Trojan outbound. TCP over TLS with SHA-224 password authentication; UDP is
/// not supported by this protocol in M1 and is reported as unsupported.
pub struct TrojanOutbound {
    id: OutboundId,
    config: proxy::NativeProxyConfig,
    password: zeroize::Zeroizing<String>,
    timeout: Duration,
}

impl TrojanOutbound {
    pub fn new(
        id: OutboundId,
        config: proxy::NativeProxyConfig,
        password: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, MeshError> {
        let password = zeroize::Zeroizing::new(password.into());
        if password.is_empty() || password.len() > 1024 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "Trojan password must be 1..=1024 bytes",
            ));
        }
        Ok(Self {
            id,
            config,
            password,
            timeout,
        })
    }
}

#[async_trait]
impl InboundOutbound for TrojanOutbound {
    fn outbound_id(&self) -> &OutboundId {
        &self.id
    }

    async fn connect(&self, target: &ProxyTarget) -> Result<ProxyStream, MeshError> {
        proxy::connect_tunnel_with_credentials(
            &self.config,
            None,
            Some(&self.password),
            target,
            self.timeout,
        )
        .await
    }

    fn udp_supported(&self) -> bool {
        false
    }
}

/// AnyTLS outbound. TCP over TLS with password authentication and multiplexed
/// streams; sessions are reused across connections. UDP is unsupported.
pub struct AnyTlsOutbound {
    id: OutboundId,
    client: Arc<crate::anytls::AnyTlsClient>,
}

impl AnyTlsOutbound {
    pub fn new(
        id: OutboundId,
        config: proxy::NativeProxyConfig,
        password: &str,
        timeout: Duration,
    ) -> Result<Self, MeshError> {
        let client = crate::anytls::AnyTlsClient::new(&config, password, timeout)?;
        Ok(Self { id, client })
    }
}

#[async_trait]
impl InboundOutbound for AnyTlsOutbound {
    fn outbound_id(&self) -> &OutboundId {
        &self.id
    }

    async fn connect(&self, target: &ProxyTarget) -> Result<ProxyStream, MeshError> {
        let stream = self.client.connect(target).await?;
        Ok(Box::pin(stream))
    }

    fn udp_supported(&self) -> bool {
        false
    }
}

/// Hostname resolution contract used by the policy engine and direct egress.
/// The network service injects a DNS runtime that implements split DNS,
/// cache and DoH/DoT; the default implementation uses the OS resolver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsRecordResult {
    pub rcode: u8,
    pub addresses: Vec<IpAddr>,
    pub cname_chain: Vec<String>,
    pub ttl_seconds: u32,
    pub cached: bool,
}

#[async_trait]
pub trait HostResolver: Send + Sync {
    async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, MeshError>;

    /// Resolve one record type with rcode/CNAME/TTL for the DNS ingress.
    async fn resolve_dns(
        &self,
        _host: &str,
        _qtype: u16,
        _upstream_hint: Option<SocketAddr>,
        _prefer_tcp: bool,
    ) -> Result<DnsRecordResult, MeshError> {
        Err(MeshError::with_context(
            ErrorCode::DnsResolutionFailed,
            "resolver does not implement structured DNS resolution",
        ))
    }

    /// Forward an arbitrary DNS query and validate its response.
    async fn forward_dns(
        &self,
        _query: &[u8],
        _host: &str,
        _upstream_hint: Option<SocketAddr>,
        _prefer_tcp: bool,
    ) -> Result<Vec<u8>, MeshError> {
        Err(MeshError::with_context(
            ErrorCode::DnsResolutionFailed,
            "resolver does not implement raw DNS forwarding",
        ))
    }

    /// Hosts overrides, split-DNS suffixes and `.local` stay on the local
    /// resolution path even when their route would select a proxy.
    fn is_local_domain(&self, _host: &str) -> bool {
        false
    }
}

pub struct SystemHostResolver;

#[async_trait]
impl HostResolver for SystemHostResolver {
    async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, MeshError> {
        let addresses = tokio::time::timeout(
            DEFAULT_HANDSHAKE_TIMEOUT,
            tokio::net::lookup_host((host, 0u16)),
        )
        .await
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::PlatformTimeout,
                format!("resolving {host} timed out"),
            )
        })?
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::DnsResolutionFailed,
                format!("resolving {host} failed: {error}"),
            )
        })?;
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        for address in addresses {
            if seen.insert(address.ip()) {
                out.push(address.ip());
            }
        }
        if out.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::DnsResolutionFailed,
                format!("{host} did not resolve to any address"),
            ));
        }
        Ok(out)
    }
}

/// Direct egress. It exists for explicit Direct policy and tests; an inbound
/// server using it must have been selected by policy, never as a fallback.
pub struct DirectOutbound {
    id: OutboundId,
    resolver: Option<Arc<dyn HostResolver>>,
}

impl DirectOutbound {
    pub fn new(id: OutboundId) -> Self {
        Self { id, resolver: None }
    }

    pub fn with_resolver(id: OutboundId, resolver: Arc<dyn HostResolver>) -> Self {
        Self {
            id,
            resolver: Some(resolver),
        }
    }
}

#[async_trait]
impl InboundOutbound for DirectOutbound {
    fn outbound_id(&self) -> &OutboundId {
        &self.id
    }

    fn udp_supported(&self) -> bool {
        true
    }

    async fn udp_associate(&self) -> Result<Arc<dyn OutboundUdp>, MeshError> {
        let (v4, v6) = bind_direct_udp_sockets().await?;
        Ok(Arc::new(DirectUdp {
            v4,
            v6,
            timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            resolver: self.resolver.clone(),
            buffers: tokio::sync::Mutex::new(DirectUdpBuffers {
                v4: Vec::new(),
                v6: Vec::new(),
            }),
        }))
    }

    async fn connect(&self, target: &ProxyTarget) -> Result<ProxyStream, MeshError> {
        if let Ok(ip) = target.host.parse::<IpAddr>() {
            if crate::domain::FakeIpPool::is_fake_ip(ip) {
                return Err(MeshError::with_context(
                    ErrorCode::DnsResolutionFailed,
                    format!("refusing to dial unmapped fake IP {}", target.authority()),
                ));
            }
        }
        let addresses: Vec<SocketAddr> = if let Some(resolver) = &self.resolver {
            let ips = resolver.resolve(&target.host).await?;
            if ips.is_empty() {
                return Err(MeshError::with_context(
                    ErrorCode::DnsResolutionFailed,
                    format!("{} did not resolve to any address", target.authority()),
                ));
            }
            ips.into_iter()
                .map(|ip| SocketAddr::new(ip, target.port))
                .collect()
        } else {
            tokio::time::timeout(
                DEFAULT_HANDSHAKE_TIMEOUT,
                tokio::net::lookup_host((target.host.as_str(), target.port)),
            )
            .await
            .map_err(|_| {
                MeshError::with_context(
                    ErrorCode::PlatformTimeout,
                    format!("resolving {} timed out", target.authority()),
                )
            })?
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::DnsResolutionFailed,
                    format!("resolving {} failed: {error}", target.authority()),
                )
            })?
            .collect()
        };
        if addresses.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::DnsResolutionFailed,
                format!("{} did not resolve to any address", target.authority()),
            ));
        }
        let mut last_error = None;
        for address in addresses {
            match tokio::time::timeout(
                DEFAULT_HANDSHAKE_TIMEOUT,
                meshvia_connect::platform::connect_tcp_addr(address),
            )
            .await
            {
                Ok(Ok(stream)) => return Ok(Box::pin(stream)),
                Ok(Err(error)) => last_error = Some(error.to_string()),
                Err(_) => last_error = Some("connection timed out".to_owned()),
            }
        }
        Err(MeshError::with_context(
            ErrorCode::PlatformIo,
            format!(
                "direct connect to {} failed: {}",
                target.authority(),
                last_error.unwrap_or_else(|| "no address".to_owned())
            ),
        ))
    }
}

/// Direct UDP egress must bind wildcard addresses: a socket bound to
/// 127.0.0.1 cannot send to LAN/remote targets (EINVAL / Can't assign
/// requested address). Each association still gets its own ephemeral port.
async fn bind_direct_udp_sockets() -> Result<(UdpSocket, Option<UdpSocket>), MeshError> {
    let v4 = meshvia_connect::platform::bind_udp(std::net::SocketAddr::from(([0, 0, 0, 0], 0)))
        .await
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("binding a direct IPv4 UDP association failed: {error}"),
            )
        })?;
    // IPv6 may be unavailable on a reduced host; that disables IPv6 targets
    // for this association but must not disable IPv4.
    let v6 = meshvia_connect::platform::bind_udp(std::net::SocketAddr::from(([0u16; 8], 0)))
        .await
        .ok();
    Ok((v4, v6))
}

struct DirectUdp {
    v4: UdpSocket,
    v6: Option<UdpSocket>,
    timeout: Duration,
    resolver: Option<Arc<dyn HostResolver>>,
    buffers: tokio::sync::Mutex<DirectUdpBuffers>,
}

struct DirectUdpBuffers {
    v4: Vec<u8>,
    v6: Vec<u8>,
}

#[async_trait]
impl OutboundUdp for DirectUdp {
    async fn send_to(&self, target: &ProxyTarget, payload: &[u8]) -> Result<usize, MeshError> {
        if payload.len() > MAX_UDP_PAYLOAD {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                "direct UDP payload exceeds the datagram limit",
            ));
        }
        let addresses: Vec<SocketAddr> = if let Ok(ip) = target.host.parse::<IpAddr>() {
            if crate::domain::FakeIpPool::is_fake_ip(ip) {
                return Err(MeshError::with_context(
                    ErrorCode::DnsResolutionFailed,
                    format!("refusing to dial unmapped fake IP {}", target.authority()),
                ));
            }
            vec![SocketAddr::new(ip, target.port)]
        } else if let Some(resolver) = &self.resolver {
            resolver
                .resolve(&target.host)
                .await?
                .into_iter()
                .map(|ip| SocketAddr::new(ip, target.port))
                .collect()
        } else {
            tokio::time::timeout(
                self.timeout,
                tokio::net::lookup_host((target.host.as_str(), target.port)),
            )
            .await
            .map_err(|_| {
                MeshError::with_context(
                    ErrorCode::PlatformTimeout,
                    format!("resolving {} for UDP timed out", target.authority()),
                )
            })?
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("resolving {} for UDP failed: {error}", target.authority()),
                )
            })?
            .collect()
        };
        let mut last_error = None;
        for address in addresses {
            let socket = match address {
                SocketAddr::V4(_) => &self.v4,
                SocketAddr::V6(_) => match self.v6.as_ref() {
                    Some(socket) => socket,
                    None => {
                        last_error = Some("IPv6 UDP is unavailable".to_owned());
                        continue;
                    }
                },
            };
            match tokio::time::timeout(self.timeout, socket.send_to(payload, address)).await {
                Ok(Ok(written)) => return Ok(written),
                Ok(Err(error)) => last_error = Some(error.to_string()),
                Err(_) => last_error = Some("send timed out".to_owned()),
            }
        }
        Err(MeshError::with_context(
            ErrorCode::PlatformIo,
            format!(
                "direct UDP send to {} failed: {}",
                target.authority(),
                last_error.unwrap_or_else(|| "no resolved address".to_owned())
            ),
        ))
    }

    async fn recv_from(&self, buffer: &mut [u8]) -> Result<(usize, ProxyTarget), MeshError> {
        let mut buffers = self.buffers.lock().await;
        let size = buffer.len().clamp(1, 65_535);
        buffers.v4.resize(size, 0);
        buffers.v6.resize(size, 0);
        let DirectUdpBuffers { v4, v6 } = &mut *buffers;
        let (read, source, ipv6) = tokio::select! {
            received = self.v4.recv_from(&mut v4[..size]) => match received {
                Ok((read, source)) => (read, source, false),
                Err(error) => {
                    return Err(MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("direct IPv4 UDP receive failed: {error}"),
                    ))
                }
            },
            received = async {
                match self.v6.as_ref() {
                    Some(socket) => socket.recv_from(&mut v6[..size]).await,
                    None => std::future::pending().await,
                }
            } => match received {
                Ok((read, source)) => (read, source, true),
                Err(error) => {
                    return Err(MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("direct IPv6 UDP receive failed: {error}"),
                    ))
                }
            },
        };
        if read > buffer.len() {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                "direct UDP datagram exceeds the caller buffer",
            ));
        }
        let source_buffer: &[u8] = if ipv6 { &v6[..read] } else { &v4[..read] };
        buffer[..read].copy_from_slice(source_buffer);
        Ok((
            read,
            ProxyTarget::new(source.ip().to_string(), source.port())?,
        ))
    }
}

#[async_trait]
impl OutboundUdp for proxy::Socks5UdpClient {
    async fn send_to(&self, target: &ProxyTarget, payload: &[u8]) -> Result<usize, MeshError> {
        proxy::Socks5UdpClient::send_to(self, target, payload).await
    }

    async fn recv_from(&self, buffer: &mut [u8]) -> Result<(usize, ProxyTarget), MeshError> {
        proxy::Socks5UdpClient::recv_from(self, buffer).await
    }
}

/// Token-bucket traffic shaper shared by every connection of one ingress.
/// Limits are in bytes per second; `None` disables that direction.
pub struct RateController {
    upload_bps: Option<u64>,
    download_bps: Option<u64>,
    upload: StdMutex<Bucket>,
    download: StdMutex<Bucket>,
}

struct Bucket {
    tokens: f64,
    last: Instant,
}

impl Bucket {
    fn new() -> Self {
        Self {
            // Small initial burst so a single chunk can pass immediately; the
            // sustained rate is still enforced by the refill.
            tokens: 16.0 * 1024.0,
            last: Instant::now(),
        }
    }

    fn capacity(bps: f64) -> f64 {
        bps.max(128.0 * 1024.0)
    }

    fn refill(&mut self, bps: f64) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        let capacity = Self::capacity(bps);
        self.tokens = (self.tokens + elapsed * bps).min(capacity);
    }
}

impl RateController {
    pub fn new(upload_bps: Option<u64>, download_bps: Option<u64>) -> Arc<Self> {
        Arc::new(Self {
            upload_bps: upload_bps.filter(|value| *value > 0),
            download_bps: download_bps.filter(|value| *value > 0),
            upload: StdMutex::new(Bucket::new()),
            download: StdMutex::new(Bucket::new()),
        })
    }

    pub fn limits(&self) -> (Option<u64>, Option<u64>) {
        (self.upload_bps, self.download_bps)
    }

    /// Wait until `bytes` may be sent in the requested direction.
    pub async fn acquire(&self, upload: bool, bytes: usize) {
        let bps = if upload {
            self.upload_bps
        } else {
            self.download_bps
        };
        let Some(bps) = bps else {
            return;
        };
        if bytes == 0 {
            return;
        }
        let bps = bps as f64;
        let mut remaining = bytes as u64;
        let bucket = if upload { &self.upload } else { &self.download };
        while remaining > 0 {
            let chunk = remaining.min(64 * 1024) as f64;
            loop {
                let wait = {
                    let mut guard = bucket
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard.refill(bps);
                    let capacity = Bucket::capacity(bps);
                    if guard.tokens >= chunk.min(capacity) {
                        guard.tokens -= chunk.min(capacity);
                        None
                    } else {
                        let deficit = chunk.min(capacity) - guard.tokens;
                        Some(Duration::from_secs_f64((deficit / bps).min(0.05)))
                    }
                };
                match wait {
                    None => break,
                    Some(delay) => tokio::time::sleep(delay).await,
                }
            }
            remaining -= chunk as u64;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboundLimits {
    pub allow_port_fallback: bool,
    pub max_connections: usize,
    pub handshake_timeout: Duration,
    pub udp_idle: Duration,
}

impl Default for InboundLimits {
    fn default() -> Self {
        Self {
            allow_port_fallback: false,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
            udp_idle: DEFAULT_UDP_IDLE,
        }
    }
}

#[derive(Debug, Default)]
pub struct InboundCounters {
    accepted: AtomicU64,
    rejected: AtomicU64,
    active: AtomicU64,
    http_tunnels: AtomicU64,
    socks5_tunnels: AtomicU64,
    udp_associations: AtomicU64,
    udp_active: AtomicU64,
    udp_datagrams: AtomicU64,
    udp_rejected: AtomicU64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboundStatus {
    pub listen: SocketAddr,
    pub accepted: u64,
    pub rejected: u64,
    pub active: u64,
    pub http_tunnels: u64,
    pub socks5_tunnels: u64,
    pub udp_associations: u64,
    pub udp_active: u64,
    pub udp_datagrams: u64,
    pub udp_rejected: u64,
}

impl InboundCounters {
    pub fn snapshot(&self, listen: SocketAddr) -> InboundStatus {
        InboundStatus {
            listen,
            accepted: self.accepted.load(Ordering::Relaxed),
            rejected: self.rejected.load(Ordering::Relaxed),
            active: self.active.load(Ordering::Relaxed),
            http_tunnels: self.http_tunnels.load(Ordering::Relaxed),
            socks5_tunnels: self.socks5_tunnels.load(Ordering::Relaxed),
            udp_associations: self.udp_associations.load(Ordering::Relaxed),
            udp_active: self.udp_active.load(Ordering::Relaxed),
            udp_datagrams: self.udp_datagrams.load(Ordering::Relaxed),
            udp_rejected: self.udp_rejected.load(Ordering::Relaxed),
        }
    }
}

/// Decrements the active connection counter even when the task is aborted
/// during listener shutdown; ordinary returns and cancellation both drop it.
struct ActiveConnectionGuard {
    counters: Arc<InboundCounters>,
}

impl Drop for ActiveConnectionGuard {
    fn drop(&mut self) {
        self.counters.active.fetch_sub(1, Ordering::Relaxed);
    }
}

pub struct InboundServer {
    pub(crate) mixed_runtime: Option<std::sync::Weak<crate::runtime::Inner>>,
    listener: TcpListener,
    router: Arc<RouterSlot>,
    limits: InboundLimits,
    counters: Arc<InboundCounters>,
    tracker: Arc<ConnectionTracker>,
    https_debug: Option<Arc<crate::https_intercept::HttpsDebugRuntime>>,
    ingress: IngressTag,
    rate: Option<Arc<RateController>>,
}

/// Bind a loopback ingress listener once with `SO_REUSEADDR` so a
/// deterministic app ingress port can be re-bound after a restart even while
/// recently closed connections still sit in `TIME_WAIT`.
async fn bind_ingress_listener_once(bind: SocketAddr) -> std::io::Result<TcpListener> {
    let socket = if bind.is_ipv4() {
        tokio::net::TcpSocket::new_v4()?
    } else {
        tokio::net::TcpSocket::new_v6()?
    };
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(bind)?;
    socket.listen(1024)
}

/// Production ingress bind: keep retrying briefly on `EADDRINUSE`.
///
/// `SO_REUSEADDR` covers `TIME_WAIT`, but on macOS a socket the previous
/// process just actively closed can still be in `FIN_WAIT_1/CLOSING` for a
/// few milliseconds while the loopback ACK is processed. A bounded retry
/// (<= 45ms) lets an immediate deterministic-port restart succeed; a port
/// genuinely held by another live listener still fails closed.
async fn bind_ingress_listener(bind: SocketAddr) -> std::io::Result<TcpListener> {
    let mut attempt = 0;
    loop {
        match bind_ingress_listener_once(bind).await {
            Ok(listener) => return Ok(listener),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse && attempt < 9 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(error) => return Err(error),
        }
    }
}

impl InboundServer {
    pub async fn bind(
        bind: SocketAddr,
        outbound: Arc<dyn InboundOutbound>,
        limits: InboundLimits,
    ) -> Result<Self, MeshError> {
        let tracker = ConnectionTracker::new(Arc::new(crate::connections::NoProcessLookup));
        Self::bind_routed(
            bind,
            RouterSlot::new(StaticRouter::new(outbound)),
            limits,
            tracker,
        )
        .await
    }

    pub async fn bind_routed(
        bind: SocketAddr,
        router: Arc<RouterSlot>,
        limits: InboundLimits,
        tracker: Arc<ConnectionTracker>,
    ) -> Result<Self, MeshError> {
        Self::bind_routed_with_debug(bind, router, limits, tracker, None).await
    }

    /// Same as [`Self::bind_routed`], plus the opt-in HTTPS debugging runtime.
    /// `None` keeps the previous behaviour exactly: a blind CONNECT tunnel.
    pub async fn bind_routed_with_debug(
        bind: SocketAddr,
        router: Arc<RouterSlot>,
        limits: InboundLimits,
        tracker: Arc<ConnectionTracker>,
        https_debug: Option<Arc<crate::https_intercept::HttpsDebugRuntime>>,
    ) -> Result<Self, MeshError> {
        Self::bind_routed_with_ingress(
            bind,
            router,
            limits,
            tracker,
            https_debug,
            IngressTag::mixed(),
            None,
        )
        .await
    }

    /// Bind an ingress with an explicit connection tag and shared traffic
    /// shaper. Application-scoped listeners use this entry point.
    pub async fn bind_routed_with_ingress(
        bind: SocketAddr,
        router: Arc<RouterSlot>,
        limits: InboundLimits,
        tracker: Arc<ConnectionTracker>,
        https_debug: Option<Arc<crate::https_intercept::HttpsDebugRuntime>>,
        ingress: IngressTag,
        rate: Option<Arc<RateController>>,
    ) -> Result<Self, MeshError> {
        if !bind.ip().is_loopback() {
            return Err(MeshError::with_context(
                ErrorCode::PermissionDenied,
                "P0 proxy ingress may only listen on loopback; LAN/Mesh sharing requires authentication and is not implemented",
            ));
        }
        if limits.max_connections == 0 || limits.max_connections > 1024 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "max_connections must be 1..=1024",
            ));
        }
        let listener = match bind_ingress_listener(bind).await {
            Err(error)
                if limits.allow_port_fallback
                    && bind.port() != 0
                    && error.kind() == std::io::ErrorKind::AddrInUse =>
            {
                bind_ingress_listener(SocketAddr::new(bind.ip(), 0)).await
            }
            result => result,
        }
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("binding proxy ingress {bind} failed: {error}"),
            )
        })?;
        Ok(Self {
            mixed_runtime: None,
            listener,
            router,
            limits,
            counters: Arc::new(InboundCounters::default()),
            tracker,
            https_debug,
            ingress,
            rate,
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, MeshError> {
        self.listener.local_addr().map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading proxy ingress address failed: {error}"),
            )
        })
    }

    pub fn counters(&self) -> Arc<InboundCounters> {
        self.counters.clone()
    }

    pub async fn run(self, cancel: CancellationToken) -> Result<(), MeshError> {
        let semaphore = Arc::new(Semaphore::new(self.limits.max_connections));
        // Accepted-connection sockets are owned by these tasks. On stop the
        // accept loop exits immediately, but returning while a detached task
        // still holds 127.0.0.1:<port> lets an immediate reconnect/restart of
        // the same deterministic app ingress port fail with EADDRINUSE. Keep
        // every connection in the JoinSet and drain/abort it before run()
        // reports the listener released.
        let mut connections: tokio::task::JoinSet<()> = tokio::task::JoinSet::new();
        let udp_tasks = TaskTracker::new();
        let result = loop {
            let accepted = tokio::select! {
                _ = cancel.cancelled() => break Ok(()),
                accepted = self.listener.accept() => accepted,
            };
            let (stream, peer) = match accepted {
                Ok(value) => value,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    break Err(MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("proxy ingress accept failed: {error}"),
                    ))
                }
            };
            let permit = match semaphore.clone().try_acquire_owned() {
                Ok(permit) => permit,
                Err(_) => {
                    self.counters.rejected.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            };
            self.counters.accepted.fetch_add(1, Ordering::Relaxed);
            self.counters.active.fetch_add(1, Ordering::Relaxed);
            let context = IngressContext {
                mixed_runtime: self.mixed_runtime.clone(),
                udp_tasks: udp_tasks.clone(),
                router: self.router.clone(),
                tracker: self.tracker.clone(),
                counters: self.counters.clone(),
                handshake_timeout: self.limits.handshake_timeout,
                udp_idle: self.limits.udp_idle,
                https_debug: self.https_debug.clone(),
                ingress: self.ingress.clone(),
                rate: self.rate.clone(),
            };
            let counters = self.counters.clone();
            let connection_cancel = cancel.clone();
            let active_guard = ActiveConnectionGuard {
                counters: counters.clone(),
            };
            connections.spawn(async move {
                let _permit = permit;
                let _active_guard = active_guard;
                // Dropping the handler future on cancellation closes both
                // sockets. ConnectionGuard inside the handler still records a
                // truthful closed state.
                let result = tokio::select! {
                    _ = connection_cancel.cancelled() => Ok(()),
                    result = handle_connection(stream, peer, context) => result,
                };
                if result.is_err() {
                    counters.rejected.fetch_add(1, Ordering::Relaxed);
                }
            });
            // Reap finished tasks so a long-lived ingress does not retain
            // completed JoinHandles without bound.
            while connections.try_join_next().is_some() {}
        };
        connections.shutdown().await;
        // A dropped association aborts its JoinSet, but its children may still
        // own sockets and connection records until their futures are dropped.
        udp_tasks.close();
        udp_tasks.wait().await;
        result
    }
}

/// Everything one accepted connection needs from the server. Bundling it keeps
/// the handler signature readable as the feature set grows.
struct IngressContext {
    mixed_runtime: Option<std::sync::Weak<crate::runtime::Inner>>,
    udp_tasks: TaskTracker,
    router: Arc<RouterSlot>,
    tracker: Arc<ConnectionTracker>,
    counters: Arc<InboundCounters>,
    handshake_timeout: Duration,
    udp_idle: Duration,
    https_debug: Option<Arc<crate::https_intercept::HttpsDebugRuntime>>,
    ingress: IngressTag,
    rate: Option<Arc<RateController>>,
}

async fn handle_connection(
    stream: TcpStream,
    source: SocketAddr,
    context: IngressContext,
) -> Result<(), MeshError> {
    let IngressContext {
        mixed_runtime,
        udp_tasks,
        mut router,
        tracker,
        counters,
        handshake_timeout,
        udp_idle,
        https_debug,
        mut ingress,
        mut rate,
    } = context;
    let mut first = [0u8; 1];
    if stream.peek(&mut first).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("peeking proxy ingress failed: {error}"),
        )
    })? == 0
    {
        counters.rejected.fetch_add(1, Ordering::Relaxed);
        return Ok(());
    }
    let _app_permit;
    if let Some(runtime) = mixed_runtime.and_then(|weak| weak.upgrade()) {
        if let Some(app) = runtime.mixed_route(source).await {
            let limit = u64::from(app.limit.unwrap_or(512));
            if app
                .counters
                .active
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                    (n < limit).then_some(n + 1)
                })
                .is_err()
            {
                app.counters.rejected.fetch_add(1, Ordering::Relaxed);
                counters.rejected.fetch_add(1, Ordering::Relaxed);
                return Ok(());
            }
            app.counters.accepted.fetch_add(1, Ordering::Relaxed);
            _app_permit = ActiveConnectionGuard {
                counters: app.counters,
            };
            ingress = app.tag;
            router = app.router;
            rate = app.rate;
        }
    }
    let router = router.current();
    if first[0] == 0x05 {
        counters.socks5_tunnels.fetch_add(1, Ordering::Relaxed);
        handle_socks5(
            stream,
            source,
            router,
            tracker,
            counters,
            handshake_timeout,
            udp_idle,
            udp_tasks,
            ingress,
            rate,
        )
        .await
    } else {
        counters.http_tunnels.fetch_add(1, Ordering::Relaxed);
        handle_http(
            stream,
            source,
            router,
            tracker,
            handshake_timeout,
            https_debug,
            ingress,
            rate,
        )
        .await
    }
}

/// Ensures a connection record is closed even when the handler future is
/// dropped by the ingress's bounded shutdown.
struct ConnectionGuard {
    handle: ConnectionHandle,
}

impl ConnectionGuard {
    fn new(handle: ConnectionHandle) -> Self {
        Self { handle }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        let detail = if self.handle.cancelled_by_user() {
            "已由用户断开"
        } else {
            "连接已结束"
        };
        self.handle.finish_closed(Some(detail.to_owned()));
    }
}

async fn route_with_cancel(
    router: &Arc<dyn IngressRouter>,
    target: &ProxyTarget,
    handle: &ConnectionHandle,
    source: std::net::SocketAddr,
) -> Option<Result<RouteDecision, RouteFailure>> {
    let cancel = handle.cancel_token();
    tokio::select! {
        _ = cancel.cancelled() => None,
        decision = router.route_for(target, source) => Some(decision),
    }
}

async fn connect_with_cancel(
    decision: &RouteDecision,
    target: &ProxyTarget,
    handle: &ConnectionHandle,
    handshake_timeout: Duration,
) -> Option<Result<ProxyStream, MeshError>> {
    let cancel = handle.cancel_token();
    let connect = tokio::time::timeout(handshake_timeout, decision.connector.connect(target));
    tokio::select! {
        _ = cancel.cancelled() => None,
        result = connect => Some(match result {
            Ok(result) => result,
            Err(_) => Err(MeshError::with_context(
                ErrorCode::PlatformTimeout,
                format!("connecting to {} through {} timed out", target.authority(), decision.outbound.label),
            )),
        }),
    }
}

pub(crate) fn record_connect_failure(
    handle: &ConnectionHandle,
    decision: &RouteDecision,
    error: &MeshError,
) {
    let (category, code, message) = classify_connect_failure(error, &decision.outbound.kind);
    handle.finish_failed(
        ConnectionStatus::Failed,
        ConnectionFailure::new(category, code, message),
    );
}

pub(crate) fn record_route_failure(
    handle: &ConnectionHandle,
    failure: &RouteFailure,
    status: ConnectionStatus,
) {
    if let Some(rule) = failure.rule.clone() {
        let outbound = failure.outbound.clone().unwrap_or_else(|| OutboundRef {
            id: "reject".to_owned(),
            label: "REJECT".to_owned(),
            kind: "reject".to_owned(),
        });
        handle.set_route(rule, outbound);
    }
    handle.finish_failed(status, route_failure_record(failure));
}

#[allow(clippy::too_many_arguments)]
async fn handle_http(
    mut client: TcpStream,
    source: SocketAddr,
    router: Arc<dyn IngressRouter>,
    tracker: Arc<ConnectionTracker>,
    handshake_timeout: Duration,
    https_debug: Option<Arc<crate::https_intercept::HttpsDebugRuntime>>,
    ingress: IngressTag,
    rate: Option<Arc<RateController>>,
) -> Result<(), MeshError> {
    let headers = tokio::time::timeout(handshake_timeout, read_http_headers(&mut client))
        .await
        .map_err(|_| {
            MeshError::with_context(ErrorCode::PlatformTimeout, "HTTP proxy handshake timed out")
        })??;
    let text = String::from_utf8_lossy(&headers).into_owned();
    let mut lines = text.split("\r\n");
    let Some(request_line) = lines.next() else {
        return write_http_error(&mut client, 400, "Bad Request").await;
    };
    let mut parts = request_line.split_whitespace();
    let Some(method) = parts.next() else {
        return write_http_error(&mut client, 400, "Bad Request").await;
    };
    let Some(raw_target) = parts.next() else {
        return write_http_error(&mut client, 400, "Bad Request").await;
    };
    let Some(version) = parts.next() else {
        return write_http_error(&mut client, 400, "Bad Request").await;
    };
    if !version.starts_with("HTTP/1.") {
        return write_http_error(&mut client, 505, "HTTP Version Not Supported").await;
    }

    if method.eq_ignore_ascii_case("CONNECT") {
        let Some((host, port)) = split_authority(raw_target) else {
            return write_http_error(&mut client, 400, "Bad CONNECT target").await;
        };
        let target = match ProxyTarget::new(host, port) {
            Ok(target) => target,
            Err(_) => return write_http_error(&mut client, 400, "Bad CONNECT target").await,
        };
        let handle = tracker.begin_with_ingress(
            ConnectionMeta {
                protocol: ConnectionProtocol::HttpConnect,
                target: target.clone(),
                source,
            },
            ingress.clone(),
        );
        let _guard = ConnectionGuard::new(handle.clone());
        let decision = match route_with_cancel(&router, &target, &handle, source).await {
            None => {
                handle.finish_closed(Some("已由用户断开".to_owned()));
                return Ok(());
            }
            Some(Err(failure)) => {
                let status = if failure.kind == RouteFailureKind::RuleRejected {
                    403
                } else {
                    502
                };
                let message = failure
                    .rule
                    .as_ref()
                    .map(|rule| format!("blocked by rule: {}", rule.label))
                    .unwrap_or_else(|| {
                        failure
                            .error
                            .context
                            .clone()
                            .unwrap_or_else(|| failure.error.code.name().to_owned())
                    });
                record_route_failure(
                    &handle,
                    &failure,
                    if failure.kind == RouteFailureKind::RuleRejected {
                        ConnectionStatus::Rejected
                    } else {
                        ConnectionStatus::Failed
                    },
                );
                return write_http_error(&mut client, status, &message).await;
            }
            Some(Ok(decision)) => decision,
        };
        handle.set_route(decision.rule.clone(), decision.outbound.clone());
        handle.set_resolved(&decision.resolved_ips);

        // Opt-in HTTPS debugging: only an exact authorized host is decrypted.
        // Everything else keeps the original blind tunnel below, so a module or
        // a setting can never widen interception by itself.
        if let Some(debug) = https_debug.as_ref() {
            if debug.should_intercept(&target.host) {
                client
                    .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                    .await
                    .map_err(|error| {
                        MeshError::with_context(
                            ErrorCode::PlatformIo,
                            format!("writing CONNECT response failed: {error}"),
                        )
                    })?;
                handle.mark_active();
                let route = crate::https_intercept::InterceptRoute {
                    rule: decision.rule.clone(),
                    outbound: decision.outbound.clone(),
                };
                return crate::https_intercept::intercept_tunnel(
                    client,
                    target,
                    route,
                    decision.connector.clone(),
                    handle.clone(),
                    debug.clone(),
                )
                .await;
            }
        }

        let mut upstream =
            match connect_with_cancel(&decision, &target, &handle, handshake_timeout).await {
                None => {
                    handle.finish_closed(Some("已由用户断开".to_owned()));
                    return Ok(());
                }
                Some(Ok(stream)) => stream,
                Some(Err(error)) => {
                    record_connect_failure(&handle, &decision, &error);
                    return write_http_error(
                        &mut client,
                        502,
                        &error
                            .context
                            .clone()
                            .unwrap_or_else(|| error.code.name().to_owned()),
                    )
                    .await;
                }
            };
        handle.mark_active();
        client
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .await
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("writing CONNECT response failed: {error}"),
                )
            })?;
        let outcome = relay_counted(&mut client, &mut upstream, &handle, rate.as_deref()).await;
        finish_relay(&handle, outcome);
        return Ok(());
    }

    // Absolute-form request (plain HTTP through a proxy).
    let Some((scheme, host, port, path)) = parse_absolute_uri(raw_target) else {
        return write_http_error(&mut client, 400, "Proxy requires an absolute URI").await;
    };
    if scheme != "http" {
        return write_http_error(&mut client, 501, "Only http:// absolute URIs are supported")
            .await;
    }
    let target = match ProxyTarget::new(host, port) {
        Ok(target) => target,
        Err(_) => return write_http_error(&mut client, 400, "Bad target host").await,
    };
    let handle = tracker.begin_with_ingress(
        ConnectionMeta {
            protocol: ConnectionProtocol::Http,
            target: target.clone(),
            source,
        },
        ingress.clone(),
    );
    let _guard = ConnectionGuard::new(handle.clone());
    let decision = match route_with_cancel(&router, &target, &handle, source).await {
        None => {
            handle.finish_closed(Some("已由用户断开".to_owned()));
            return Ok(());
        }
        Some(Err(failure)) => {
            let status = if failure.kind == RouteFailureKind::RuleRejected {
                403
            } else {
                502
            };
            let message = failure
                .rule
                .as_ref()
                .map(|rule| format!("blocked by rule: {}", rule.label))
                .unwrap_or_else(|| {
                    failure
                        .error
                        .context
                        .clone()
                        .unwrap_or_else(|| failure.error.code.name().to_owned())
                });
            record_route_failure(
                &handle,
                &failure,
                if failure.kind == RouteFailureKind::RuleRejected {
                    ConnectionStatus::Rejected
                } else {
                    ConnectionStatus::Failed
                },
            );
            return write_http_error(&mut client, status, &message).await;
        }
        Some(Ok(decision)) => decision,
    };
    handle.set_route(decision.rule.clone(), decision.outbound.clone());
    handle.set_resolved(&decision.resolved_ips);
    let mut upstream =
        match connect_with_cancel(&decision, &target, &handle, handshake_timeout).await {
            None => {
                handle.finish_closed(Some("已由用户断开".to_owned()));
                return Ok(());
            }
            Some(Ok(stream)) => stream,
            Some(Err(error)) => {
                record_connect_failure(&handle, &decision, &error);
                return write_http_error(
                    &mut client,
                    502,
                    &error
                        .context
                        .clone()
                        .unwrap_or_else(|| error.code.name().to_owned()),
                )
                .await;
            }
        };
    let mut forward = format!("{method} {path} {version}\r\n");
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let lowered = line.to_ascii_lowercase();
        if lowered.starts_with("proxy-connection:") || lowered.starts_with("proxy-authorization:") {
            continue;
        }
        forward.push_str(line);
        forward.push_str("\r\n");
    }
    forward.push_str("\r\n");
    if let Some(rate) = rate.as_deref() {
        rate.acquire(true, forward.len()).await;
    }
    upstream
        .write_all(forward.as_bytes())
        .await
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("forwarding HTTP request failed: {error}"),
            )
        })?;
    handle.add_upload(forward.len() as u64);
    handle.mark_active();
    let outcome = relay_counted(&mut client, &mut upstream, &handle, rate.as_deref()).await;
    finish_relay(&handle, outcome);
    Ok(())
}

pub(crate) fn finish_relay(handle: &ConnectionHandle, outcome: Result<(), MeshError>) {
    match outcome {
        Ok(()) => {
            let detail = if handle.cancelled_by_user() {
                "已由用户断开"
            } else {
                "连接已结束"
            };
            handle.finish_closed(Some(detail.to_owned()));
        }
        Err(error) if is_client_disconnect(&error) => {
            // A browser or app closing its keep-alive tunnel with RST / broken
            // pipe is the normal end of a proxied connection, not a gateway
            // failure. Keep the socket error visible as detail only.
            handle.finish_closed(error.context);
        }
        Err(error) => {
            handle.finish_failed(
                ConnectionStatus::Failed,
                ConnectionFailure::new(
                    FailureCategory::IoError,
                    Some(error.code.name().to_owned()),
                    error.context.clone(),
                ),
            );
        }
    }
}

pub(crate) fn is_client_disconnect(error: &MeshError) -> bool {
    error.context.as_deref().is_some_and(|context| {
        context.starts_with("reading from the client failed")
            || context.starts_with("writing to the client failed")
    })
}

pub(crate) async fn relay_counted<S, U>(
    client: &mut S,
    upstream: &mut U,
    handle: &ConnectionHandle,
    rate: Option<&RateController>,
) -> Result<(), MeshError>
where
    S: AsyncRead + AsyncWrite + Unpin + ?Sized,
    U: AsyncRead + AsyncWrite + Unpin + ?Sized,
{
    let (mut client_read, mut client_write) = tokio::io::split(client);
    let (mut upstream_read, mut upstream_write) = tokio::io::split(upstream);
    let mut client_buffer = vec![0u8; 16 * 1024];
    let mut upstream_buffer = vec![0u8; 16 * 1024];
    let mut client_eof = false;
    let mut upstream_eof = false;
    let cancel = handle.cancel_token();
    while !client_eof || !upstream_eof {
        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            read = client_read.read(&mut client_buffer), if !client_eof => {
                let read = read.map_err(|error| {
                    MeshError::with_context(ErrorCode::PlatformIo, format!("reading from the client failed: {error}"))
                })?;
                if read == 0 {
                    client_eof = true;
                    let _ = upstream_write.shutdown().await;
                } else {
                    if let Some(rate) = rate {
                        rate.acquire(true, read).await;
                    }
                    upstream_write.write_all(&client_buffer[..read]).await.map_err(|error| {
                        MeshError::with_context(ErrorCode::PlatformIo, format!("writing to the upstream failed: {error}"))
                    })?;
                    handle.add_upload(read as u64);
                }
            }
            read = upstream_read.read(&mut upstream_buffer), if !upstream_eof => {
                let read = read.map_err(|error| {
                    MeshError::with_context(ErrorCode::PlatformIo, format!("reading from the upstream failed: {error}"))
                })?;
                if read == 0 {
                    upstream_eof = true;
                    let _ = client_write.shutdown().await;
                } else {
                    if let Some(rate) = rate {
                        rate.acquire(false, read).await;
                    }
                    client_write.write_all(&upstream_buffer[..read]).await.map_err(|error| {
                        MeshError::with_context(ErrorCode::PlatformIo, format!("writing to the client failed: {error}"))
                    })?;
                    handle.add_download(read as u64);
                }
            }
        }
    }
    Ok(())
}

async fn read_http_headers(stream: &mut TcpStream) -> Result<Vec<u8>, MeshError> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];
    while buffer.len() < MAX_HTTP_HEADER {
        stream.read_exact(&mut byte).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading proxy request failed: {error}"),
            )
        })?;
        buffer.push(byte[0]);
        if buffer.ends_with(b"\r\n\r\n") {
            return Ok(buffer);
        }
    }
    Err(MeshError::with_context(
        ErrorCode::FrameTooLarge,
        "proxy HTTP headers exceeded the ingress limit",
    ))
}

async fn write_http_error(
    stream: &mut TcpStream,
    status: u16,
    message: &str,
) -> Result<(), MeshError> {
    let reason = match status {
        400 => "Bad Request",
        403 => "Forbidden",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        505 => "HTTP Version Not Supported",
        _ => "Proxy Error",
    };
    let body = format!("{status} {reason}: {message}\n");
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    Ok(())
}

fn split_authority(value: &str) -> Option<(String, u16)> {
    if let Some(rest) = value.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = tail.strip_prefix(':')?.parse().ok()?;
        return Some((host.to_owned(), port));
    }
    let (host, port) = value.rsplit_once(':')?;
    let port = port.parse().ok()?;
    if host.is_empty() || port == 0 {
        return None;
    }
    Some((host.to_owned(), port))
}

fn parse_absolute_uri(value: &str) -> Option<(&str, String, u16, String)> {
    let (scheme, rest) = value.split_once("://")?;
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    let (host, port) = authority_with_default(
        authority,
        if scheme.eq_ignore_ascii_case("http") {
            80
        } else {
            443
        },
    )?;
    Some((scheme, host, port, path.to_owned()))
}

fn authority_with_default(authority: &str, default_port: u16) -> Option<(String, u16)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(port) => port.parse().ok()?,
            None => default_port,
        };
        return (!host.is_empty() && port != 0).then(|| (host.to_owned(), port));
    }
    if let Some((host, port)) = authority.rsplit_once(':') {
        if let Ok(port) = port.parse::<u16>() {
            if !host.is_empty() && port != 0 {
                return Some((host.to_owned(), port));
            }
        }
    }
    (!authority.is_empty()).then(|| (authority.to_owned(), default_port))
}

#[allow(clippy::too_many_arguments)]
async fn handle_socks5(
    mut client: TcpStream,
    source: SocketAddr,
    router: Arc<dyn IngressRouter>,
    tracker: Arc<ConnectionTracker>,
    counters: Arc<InboundCounters>,
    handshake_timeout: Duration,
    udp_idle: Duration,
    udp_tasks: TaskTracker,
    ingress: IngressTag,
    rate: Option<Arc<RateController>>,
) -> Result<(), MeshError> {
    let (command, address) = tokio::time::timeout(handshake_timeout, async {
        let mut greeting = [0u8; 2];
        client.read_exact(&mut greeting).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading SOCKS5 greeting failed: {error}"),
            )
        })?;
        if greeting[0] != 5 {
            return Err(MeshError::with_context(
                ErrorCode::ProtocolVersionMismatch,
                "SOCKS5 greeting used another protocol version",
            ));
        }
        let mut methods = vec![0u8; usize::from(greeting[1])];
        client.read_exact(&mut methods).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading SOCKS5 methods failed: {error}"),
            )
        })?;
        if !methods.contains(&0x00) {
            let _ = client.write_all(&[5, 0xff]).await;
            return Err(MeshError::with_context(
                ErrorCode::PermissionDenied,
                "SOCKS5 client offered no supported authentication method",
            ));
        }
        client.write_all(&[5, 0x00]).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("writing SOCKS5 method failed: {error}"),
            )
        })?;
        let mut request = [0u8; 4];
        client.read_exact(&mut request).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading SOCKS5 request failed: {error}"),
            )
        })?;
        if request[0] != 5 || request[2] != 0 {
            let _ = write_socks5_reply(&mut client, 0x01, None).await;
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "SOCKS5 request header is invalid",
            ));
        }
        let address = read_socks5_address(&mut client, request[3]).await?;
        Ok((request[1], address))
    })
    .await
    .map_err(|_| {
        MeshError::with_context(ErrorCode::PlatformTimeout, "SOCKS5 handshake timed out")
    })??;

    match command {
        0x01 => {
            let target = match ProxyTarget::new(address.host, address.port) {
                Ok(target) => target,
                Err(_) => {
                    let _ = write_socks5_reply(&mut client, 0x01, None).await;
                    return Ok(());
                }
            };
            let handle = tracker.begin_with_ingress(
                ConnectionMeta {
                    protocol: ConnectionProtocol::Socks5,
                    target: target.clone(),
                    source,
                },
                ingress.clone(),
            );
            let _guard = ConnectionGuard::new(handle.clone());
            let decision = match route_with_cancel(&router, &target, &handle, source).await {
                None => {
                    handle.finish_closed(Some("已由用户断开".to_owned()));
                    return Ok(());
                }
                Some(Err(failure)) => {
                    record_route_failure(
                        &handle,
                        &failure,
                        if failure.kind == RouteFailureKind::RuleRejected {
                            ConnectionStatus::Rejected
                        } else {
                            ConnectionStatus::Failed
                        },
                    );
                    let _ = write_socks5_reply(&mut client, socks5_reply_for_route(&failure), None)
                        .await;
                    return Ok(());
                }
                Some(Ok(decision)) => decision,
            };
            handle.set_route(decision.rule.clone(), decision.outbound.clone());
            handle.set_resolved(&decision.resolved_ips);
            let mut upstream =
                match connect_with_cancel(&decision, &target, &handle, handshake_timeout).await {
                    None => {
                        handle.finish_closed(Some("已由用户断开".to_owned()));
                        return Ok(());
                    }
                    Some(Ok(stream)) => stream,
                    Some(Err(error)) => {
                        record_connect_failure(&handle, &decision, &error);
                        let _ =
                            write_socks5_reply(&mut client, socks5_reply_for_error(&error), None)
                                .await;
                        return Ok(());
                    }
                };
            handle.mark_active();
            write_socks5_reply(&mut client, 0x00, None)
                .await
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("writing SOCKS5 success failed: {error}"),
                    )
                })?;
            let outcome = relay_counted(&mut client, &mut upstream, &handle, rate.as_deref()).await;
            finish_relay(&handle, outcome);
            Ok(())
        }
        0x03 => {
            if !router.udp_capable() {
                let _ = write_socks5_reply(&mut client, 0x07, None).await;
                return Ok(());
            }
            let client_ip = match address.host.parse::<std::net::IpAddr>() {
                Ok(ip) if ip.is_loopback() || ip.is_unspecified() => ip,
                _ => {
                    let _ = write_socks5_reply(&mut client, 0x01, None).await;
                    return Ok(());
                }
            };
            let policy = UdpClientPolicy {
                required_ip: (!client_ip.is_unspecified()).then_some(client_ip),
                required_port: (address.port != 0).then_some(address.port),
            };
            let relay = match UdpSocket::bind("127.0.0.1:0").await {
                Ok(socket) => socket,
                Err(_) => {
                    let _ = write_socks5_reply(&mut client, 0x01, None).await;
                    return Ok(());
                }
            };
            let local = match relay.local_addr() {
                Ok(local) => local,
                Err(_) => {
                    let _ = write_socks5_reply(&mut client, 0x01, None).await;
                    return Ok(());
                }
            };
            write_socks5_reply(&mut client, 0x00, Some(local))
                .await
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("writing SOCKS5 UDP reply failed: {error}"),
                    )
                })?;
            counters.udp_associations.fetch_add(1, Ordering::Relaxed);
            counters.udp_active.fetch_add(1, Ordering::Relaxed);
            let _active = ActiveUdpGuard(counters.clone());
            run_udp_association(
                client,
                relay,
                UdpAssociationContext {
                    udp_tasks,
                    router,
                    tracker,
                    policy,
                    handshake_timeout,
                    idle: udp_idle,
                    counters,
                    ingress: ingress.clone(),
                    rate: rate.clone(),
                },
            )
            .await;
            Ok(())
        }
        _ => {
            let _ = write_socks5_reply(&mut client, 0x07, None).await;
            Ok(())
        }
    }
}

fn socks5_reply_for_route(failure: &RouteFailure) -> u8 {
    match failure.kind {
        RouteFailureKind::RuleRejected => 0x02,
        RouteFailureKind::DnsFailure => 0x04,
        RouteFailureKind::Unsupported => 0x07,
        RouteFailureKind::OutboundUnavailable => 0x01,
    }
}

fn socks5_reply_for_error(error: &MeshError) -> u8 {
    match error.code {
        ErrorCode::PermissionDenied => 0x02,
        ErrorCode::PlatformUnsupported => 0x07,
        ErrorCode::DnsResolutionFailed | ErrorCode::PlatformTimeout => 0x04,
        _ => 0x01,
    }
}

async fn read_socks5_address(
    client: &mut TcpStream,
    address_type: u8,
) -> Result<Socks5Address, MeshError> {
    let host = match address_type {
        0x01 => {
            let mut address = [0u8; 4];
            client.read_exact(&mut address).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading SOCKS5 IPv4 address failed: {error}"),
                )
            })?;
            std::net::Ipv4Addr::from(address).to_string()
        }
        0x04 => {
            let mut address = [0u8; 16];
            client.read_exact(&mut address).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading SOCKS5 IPv6 address failed: {error}"),
                )
            })?;
            std::net::Ipv6Addr::from(address).to_string()
        }
        0x03 => {
            let mut length = [0u8; 1];
            client.read_exact(&mut length).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading SOCKS5 hostname length failed: {error}"),
                )
            })?;
            let mut host = vec![0u8; usize::from(length[0])];
            client.read_exact(&mut host).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading SOCKS5 hostname failed: {error}"),
                )
            })?;
            String::from_utf8(host).map_err(|_| MeshError::new(ErrorCode::InvalidConfiguration))?
        }
        _ => {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "SOCKS5 address type is not supported",
            ))
        }
    };
    let mut port = [0u8; 2];
    client.read_exact(&mut port).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("reading SOCKS5 port failed: {error}"),
        )
    })?;
    Ok(Socks5Address {
        host,
        port: u16::from_be_bytes(port),
    })
}

struct Socks5Address {
    host: String,
    port: u16,
}

async fn write_socks5_reply(
    client: &mut TcpStream,
    code: u8,
    bound: Option<SocketAddr>,
) -> std::io::Result<()> {
    let bound = bound.unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], 0)));
    match bound.ip() {
        std::net::IpAddr::V4(address) => {
            let mut reply = vec![5, code, 0, 1];
            reply.extend_from_slice(&address.octets());
            reply.extend_from_slice(&bound.port().to_be_bytes());
            client.write_all(&reply).await
        }
        std::net::IpAddr::V6(address) => {
            let mut reply = vec![5, code, 0, 4];
            reply.extend_from_slice(&address.octets());
            reply.extend_from_slice(&bound.port().to_be_bytes());
            client.write_all(&reply).await
        }
    }
}

/// The client address declared in UDP ASSOCIATE is not trusted as an
/// authorization. It is a source filter: unspecified fields are filled from
/// the first datagram, then the association is locked to that exact source.
struct UdpClientPolicy {
    required_ip: Option<std::net::IpAddr>,
    required_port: Option<u16>,
}

struct UdpFlow {
    outbound_id: String,
    outbound_kind: String,
    handle: ConnectionHandle,
    failed: bool,
}

impl Drop for UdpFlow {
    fn drop(&mut self) {
        let detail = if self.handle.cancelled_by_user() {
            "已由用户断开"
        } else {
            "UDP 关联已结束"
        };
        self.handle.finish_closed(Some(detail.to_owned()));
    }
}

struct ActiveUdpGuard(Arc<InboundCounters>);

impl Drop for ActiveUdpGuard {
    fn drop(&mut self) {
        self.0.udp_active.fetch_sub(1, Ordering::Relaxed);
    }
}

struct UdpAssociationContext {
    udp_tasks: TaskTracker,
    router: Arc<dyn IngressRouter>,
    tracker: Arc<ConnectionTracker>,
    policy: UdpClientPolicy,
    handshake_timeout: Duration,
    idle: Duration,
    counters: Arc<InboundCounters>,
    ingress: IngressTag,
    rate: Option<Arc<RateController>>,
}

struct UdpReceiverContext {
    outbound_id: String,
    relay: Arc<UdpSocket>,
    rate: Option<Arc<RateController>>,
    flows: Arc<StdMutex<BTreeMap<String, UdpFlow>>>,
    locked: Arc<StdMutex<Option<SocketAddr>>>,
    cancel: CancellationToken,
    counters: Arc<InboundCounters>,
    last_activity: Arc<AtomicU64>,
}

async fn run_udp_association(
    mut control: TcpStream,
    relay: UdpSocket,
    context: UdpAssociationContext,
) {
    let UdpAssociationContext {
        udp_tasks,
        router,
        tracker,
        policy,
        handshake_timeout,
        idle,
        counters,
        ingress,
        rate,
    } = context;
    let cancel = CancellationToken::new();
    let relay = Arc::new(relay);
    let locked = Arc::new(StdMutex::new(None::<SocketAddr>));
    let last_activity = Arc::new(AtomicU64::new(now_ms()));
    let flows: Arc<StdMutex<BTreeMap<String, UdpFlow>>> = Arc::new(StdMutex::new(BTreeMap::new()));
    let mut transports: BTreeMap<String, Arc<dyn OutboundUdp>> = BTreeMap::new();
    let mut tasks = tokio::task::JoinSet::new();

    {
        let cancel = cancel.clone();
        tasks.spawn(udp_tasks.track_future(async move {
            let mut scratch = [0u8; 1];
            loop {
                let read = tokio::select! {
                    _ = cancel.cancelled() => return,
                    read = control.read(&mut scratch) => read,
                };
                match read {
                    Ok(0) | Err(_) => {
                        cancel.cancel();
                        return;
                    }
                    Ok(_) => {}
                }
            }
        }));
    }

    {
        let cancel = cancel.clone();
        let last_activity = last_activity.clone();
        let flows = flows.clone();
        let tick = idle
            .min(Duration::from_secs(1))
            .max(Duration::from_millis(50));
        tasks.spawn(udp_tasks.track_future(async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tokio::time::sleep(tick) => {
                        if now_ms().saturating_sub(last_activity.load(Ordering::Relaxed))
                            >= idle.as_millis() as u64
                        {
                            cancel.cancel();
                            return;
                        }
                        let mut flows = flows
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        for flow in flows.values_mut() {
                            if !flow.failed && flow.handle.cancel_token().is_cancelled() {
                                flow.failed = true;
                                flow.handle
                                    .finish_closed(Some("已由用户断开".to_owned()));
                            }
                        }
                    }
                }
            }
        }));
    }

    let mut buffer = vec![0u8; 65_535];
    loop {
        let received = tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            received = relay.recv_from(&mut buffer) => received,
        };
        let Ok((read, client_source)) = received else {
            break;
        };
        if !accept_udp_source(&policy, &locked, client_source, &counters) {
            continue;
        }
        let Ok((target, payload)) = parse_socks5_udp(&buffer[..read]) else {
            counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        let key = flow_key(&target);
        let existing = {
            let flows = flows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            flows.get(&key).map(|flow| {
                (
                    flow.outbound_id.clone(),
                    flow.outbound_kind.clone(),
                    flow.handle.clone(),
                    flow.failed,
                )
            })
        };
        if let Some((outbound_id, outbound_kind, handle, failed)) = existing {
            if failed || handle.cancel_token().is_cancelled() {
                continue;
            }
            let Some(transport) = transports.get(&outbound_id).cloned() else {
                continue;
            };
            let sent = tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                sent = async {
                    if let Some(rate) = rate.as_deref() {
                        rate.acquire(true, payload.len()).await;
                    }
                    send_udp_datagram(&transport, &target, payload).await
                } => sent,
            };
            match sent {
                Ok(written) => {
                    handle.add_upload(written as u64);
                    counters.udp_datagrams.fetch_add(1, Ordering::Relaxed);
                    touch(&last_activity);
                }
                Err(error) => {
                    let (category, code, message) =
                        classify_connect_failure(&error, &outbound_kind);
                    handle.finish_failed(
                        ConnectionStatus::Failed,
                        ConnectionFailure::new(category, code, message),
                    );
                    if let Some(flow) = flows
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .get_mut(&key)
                    {
                        flow.failed = true;
                    }
                    counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
                }
            }
            continue;
        }

        // A new UDP target is a new connection record. It gets its own rule,
        // outbound and byte counters, matching the connections page model.
        let handle = tracker.begin_with_ingress(
            ConnectionMeta {
                protocol: ConnectionProtocol::Socks5Udp,
                target: target.clone(),
                source: client_source,
            },
            ingress.clone(),
        );
        // Own the record even if shutdown interrupts the initial route or handshake.
        let mut flow = UdpFlow {
            outbound_id: String::new(),
            outbound_kind: String::new(),
            handle: handle.clone(),
            failed: true,
        };
        let decision = tokio::select! {
            _ = cancel.cancelled() => break,
            decision = router.route_for(&target, client_source) => decision,
        };
        let decision = match decision {
            Err(failure) => {
                record_route_failure(
                    &handle,
                    &failure,
                    if failure.kind == RouteFailureKind::RuleRejected {
                        ConnectionStatus::Rejected
                    } else {
                        ConnectionStatus::Failed
                    },
                );
                flows
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(key, flow);
                counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            Ok(decision) => decision,
        };
        handle.set_route(decision.rule.clone(), decision.outbound.clone());
        handle.set_resolved(&decision.resolved_ips);
        flow.outbound_id = decision.outbound.id.clone();
        flow.outbound_kind = decision.outbound.kind.clone();
        if !decision.connector.udp_supported() {
            handle.finish_failed(
                ConnectionStatus::Failed,
                ConnectionFailure::new(
                    FailureCategory::Unsupported,
                    Some(ErrorCode::PlatformUnsupported.name().to_owned()),
                    Some(format!(
                        "出口 {} 不支持 UDP（HTTP CONNECT 没有 UDP 关联）",
                        decision.outbound.label
                    )),
                ),
            );
            flows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(key, flow);
            counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let (transport, start_receiver) = if let Some(transport) =
            transports.get(&decision.outbound.id).cloned()
        {
            (transport, false)
        } else {
            let associated = tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                result = tokio::time::timeout(handshake_timeout, decision.connector.udp_associate()) => result,
            };
            match associated {
                Ok(Ok(transport)) => {
                    let transport: Arc<dyn OutboundUdp> = transport;
                    transports.insert(decision.outbound.id.clone(), transport.clone());
                    (transport, true)
                }
                Ok(Err(error)) => {
                    let (category, code, message) =
                        classify_connect_failure(&error, &decision.outbound.kind);
                    handle.finish_failed(
                        ConnectionStatus::Failed,
                        ConnectionFailure::new(category, code, message),
                    );
                    flows
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .insert(key, flow);
                    counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                Err(_) => {
                    handle.finish_failed(
                        ConnectionStatus::Failed,
                        ConnectionFailure::new(
                            FailureCategory::UpstreamTimeout,
                            Some(ErrorCode::PlatformTimeout.name().to_owned()),
                            Some("UDP ASSOCIATE 握手超时".to_owned()),
                        ),
                    );
                    flows
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .insert(key, flow);
                    counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            }
        };
        // A fast reply may arrive before the first send future returns.
        flow.failed = false;
        flows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key.clone(), flow);
        if start_receiver {
            tasks.spawn(udp_tasks.track_future(run_udp_receiver(
                transport.clone(),
                UdpReceiverContext {
                    outbound_id: decision.outbound.id.clone(),
                    relay: relay.clone(),
                    rate: rate.clone(),
                    flows: flows.clone(),
                    locked: locked.clone(),
                    cancel: cancel.clone(),
                    counters: counters.clone(),
                    last_activity: last_activity.clone(),
                },
            )));
        }
        let sent = tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            result = send_udp_datagram(&transport, &target, payload) => result,
        };
        match sent {
            Ok(written) => {
                handle.add_upload(written as u64);
                counters.udp_datagrams.fetch_add(1, Ordering::Relaxed);
                touch(&last_activity);
            }
            Err(error) => {
                let (category, code, message) =
                    classify_connect_failure(&error, &decision.outbound.kind);
                handle.finish_failed(
                    ConnectionStatus::Failed,
                    ConnectionFailure::new(category, code, message),
                );
                if let Some(flow) = flows
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get_mut(&key)
                {
                    flow.failed = true;
                }
                counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    cancel.cancel();
    tasks.shutdown().await;
}

async fn run_udp_receiver(transport: Arc<dyn OutboundUdp>, context: UdpReceiverContext) {
    let UdpReceiverContext {
        outbound_id,
        relay,
        rate,
        flows,
        locked,
        cancel,
        counters,
        last_activity,
    } = context;
    let mut buffer = vec![0u8; MAX_UDP_PAYLOAD];
    loop {
        let received = tokio::select! {
            biased;
            _ = cancel.cancelled() => return,
            received = transport.recv_from(&mut buffer) => received,
        };
        let (read, source) = match received {
            Ok(datagram) => datagram,
            Err(error) => {
                // The association cannot reuse a transport with no receiver.
                let mut flows = flows
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                for flow in flows
                    .values_mut()
                    .filter(|flow| flow.outbound_id == outbound_id && !flow.failed)
                {
                    if flow.handle.cancel_token().is_cancelled() {
                        continue;
                    }
                    flow.failed = true;
                    let (category, code, message) =
                        classify_connect_failure(&error, &flow.outbound_kind);
                    flow.handle.finish_failed(
                        ConnectionStatus::Failed,
                        ConnectionFailure::new(category, code, message),
                    );
                }
                counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
                cancel.cancel();
                return;
            }
        };
        let client = *locked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(client) = client else {
            continue;
        };
        {
            let mut flows = flows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let exact = flow_key(&source);
            if let Some(key) = matching_udp_flow(&flows, &outbound_id, &exact) {
                if let Some(flow) = flows.get_mut(&key) {
                    // Local UDP sends and a single candidate do not prove a reply.
                    if key == exact && !flow.handle.cancel_token().is_cancelled() {
                        flow.handle.mark_active();
                    }
                    flow.handle.add_download(read as u64);
                }
            }
        }
        let Ok(datagram) = encode_socks5_udp(&source, &buffer[..read]) else {
            counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        if let Some(rate) = rate.as_deref() {
            rate.acquire(false, datagram.len()).await;
        }
        match relay.send_to(&datagram, client).await {
            Ok(_) => {
                counters.udp_datagrams.fetch_add(1, Ordering::Relaxed);
                touch(&last_activity);
            }
            Err(_) => {
                counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

fn matching_udp_flow(
    flows: &BTreeMap<String, UdpFlow>,
    outbound_id: &str,
    exact: &str,
) -> Option<String> {
    if flows
        .get(exact)
        .is_some_and(|flow| flow.outbound_id == outbound_id && !flow.failed)
    {
        return Some(exact.to_owned());
    }
    let mut same_outbound = flows
        .iter()
        .filter(|(_, flow)| flow.outbound_id == outbound_id && !flow.failed)
        .map(|(key, _)| key.clone());
    let first = same_outbound.next()?;
    // A single active flow on this outbound is the common DNS case. With more
    // than one, the response is still forwarded, but byte attribution stays
    // unknown rather than being guessed onto the wrong target.
    if same_outbound.next().is_none() {
        Some(first)
    } else {
        None
    }
}

async fn send_udp_datagram(
    transport: &Arc<dyn OutboundUdp>,
    target: &ProxyTarget,
    payload: &[u8],
) -> Result<usize, MeshError> {
    tokio::time::timeout(Duration::from_secs(10), transport.send_to(target, payload))
        .await
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::PlatformTimeout,
                format!("UDP send to {} timed out", target.authority()),
            )
        })?
        // Transports may report wire bytes including their own framing.
        .map(|_| payload.len())
}

fn flow_key(target: &ProxyTarget) -> String {
    format!(
        "{}|{}",
        target.host.trim_end_matches('.').to_ascii_lowercase(),
        target.port
    )
}

fn accept_udp_source(
    policy: &UdpClientPolicy,
    locked: &std::sync::Mutex<Option<SocketAddr>>,
    source: SocketAddr,
    counters: &InboundCounters,
) -> bool {
    if !source.ip().is_loopback()
        || policy.required_ip.is_some_and(|ip| ip != source.ip())
        || policy
            .required_port
            .is_some_and(|port| port != source.port())
    {
        counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let mut locked = locked
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match *locked {
        Some(expected) if expected != source => {
            counters.udp_rejected.fetch_add(1, Ordering::Relaxed);
            false
        }
        Some(_) => true,
        None => {
            *locked = Some(source);
            true
        }
    }
}

fn parse_socks5_udp(datagram: &[u8]) -> Result<(ProxyTarget, &[u8]), MeshError> {
    if datagram.len() < 4 || datagram[0] != 0 || datagram[1] != 0 {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "SOCKS5 UDP datagram header is invalid",
        ));
    }
    if datagram[2] != 0 {
        // FRAG is not implemented. Dropping is explicit; never forward the
        // fragment as if it were a complete datagram.
        return Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "SOCKS5 UDP fragmentation is not supported",
        ));
    }
    let (host, header_len) = parse_socks5_atyp(datagram, 3)?;
    let port_offset = header_len;
    if datagram.len() < port_offset + 2 {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "SOCKS5 UDP datagram is truncated",
        ));
    }
    let port = u16::from_be_bytes([datagram[port_offset], datagram[port_offset + 1]]);
    let target = ProxyTarget::new(host, port)?;
    Ok((target, &datagram[port_offset + 2..]))
}

fn parse_socks5_atyp(datagram: &[u8], offset: usize) -> Result<(String, usize), MeshError> {
    let Some(address_type) = datagram.get(offset) else {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "SOCKS5 address is missing",
        ));
    };
    match address_type {
        0x01 => {
            if datagram.len() < offset + 5 {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "SOCKS5 IPv4 address is truncated",
                ));
            }
            let address = std::net::Ipv4Addr::new(
                datagram[offset + 1],
                datagram[offset + 2],
                datagram[offset + 3],
                datagram[offset + 4],
            );
            Ok((address.to_string(), offset + 5))
        }
        0x04 => {
            if datagram.len() < offset + 17 {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "SOCKS5 IPv6 address is truncated",
                ));
            }
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&datagram[offset + 1..offset + 17]);
            Ok((std::net::Ipv6Addr::from(octets).to_string(), offset + 17))
        }
        0x03 => {
            let Some(length) = datagram.get(offset + 1).copied() else {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "SOCKS5 hostname length is missing",
                ));
            };
            let end = offset + 2 + usize::from(length);
            if datagram.len() < end {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "SOCKS5 hostname is truncated",
                ));
            }
            let host = std::str::from_utf8(&datagram[offset + 2..end])
                .map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "SOCKS5 hostname is not UTF-8",
                    )
                })?
                .to_owned();
            Ok((host, end))
        }
        _ => Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "SOCKS5 address type is not supported",
        )),
    }
}

fn encode_socks5_udp(target: &ProxyTarget, payload: &[u8]) -> Result<Vec<u8>, MeshError> {
    let mut datagram = vec![0u8, 0, 0];
    if let Ok(address) = target.host.parse::<std::net::Ipv4Addr>() {
        datagram.push(0x01);
        datagram.extend_from_slice(&address.octets());
    } else if let Ok(address) = target.host.parse::<std::net::Ipv6Addr>() {
        datagram.push(0x04);
        datagram.extend_from_slice(&address.octets());
    } else {
        if target.host.len() > 255 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "SOCKS5 UDP target hostname is too long",
            ));
        }
        datagram.push(0x03);
        datagram.push(target.host.len() as u8);
        datagram.extend_from_slice(target.host.as_bytes());
    }
    datagram.extend_from_slice(&target.port.to_be_bytes());
    if datagram.len() + payload.len() > 65_507 {
        return Err(MeshError::with_context(
            ErrorCode::FrameTooLarge,
            "SOCKS5 UDP response exceeds the datagram limit",
        ));
    }
    datagram.extend_from_slice(payload);
    Ok(datagram)
}

fn touch(last_activity: &AtomicU64) {
    last_activity.store(now_ms(), Ordering::Relaxed);
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    async fn spawn_echo() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buffer = [0u8; 1024];
                    loop {
                        let Ok(read) = stream.read(&mut buffer).await else {
                            return;
                        };
                        if read == 0 {
                            return;
                        }
                        if stream.write_all(&buffer[..read]).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        address
    }

    async fn start_server(outbound: Arc<dyn InboundOutbound>) -> (SocketAddr, CancellationToken) {
        let server = InboundServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            outbound,
            InboundLimits::default(),
        )
        .await
        .unwrap();
        let address = server.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            server.run(token).await.unwrap();
        });
        (address, cancel)
    }

    #[tokio::test]
    async fn socks5_ingress_forwards_to_the_selected_outbound() {
        let echo = spawn_echo().await;
        let outbound = Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct").unwrap()));
        let (address, cancel) = start_server(outbound).await;
        let mut client = TcpStream::connect(address).await.unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0u8; 2];
        client.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 0]);
        let mut request = vec![5, 1, 0, 1];
        request.extend_from_slice(&[127, 0, 0, 1]);
        request.extend_from_slice(&echo.port().to_be_bytes());
        client.write_all(&request).await.unwrap();
        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], 0);
        client.write_all(b"hello").await.unwrap();
        let mut echo_back = [0u8; 5];
        client.read_exact(&mut echo_back).await.unwrap();
        assert_eq!(&echo_back, b"hello");
        cancel.cancel();
    }

    #[tokio::test]
    async fn http_connect_ingress_forwards_to_the_selected_outbound() {
        let echo = spawn_echo().await;
        let outbound = Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct").unwrap()));
        let (address, cancel) = start_server(outbound).await;
        let mut client = TcpStream::connect(address).await.unwrap();
        let request = format!(
            "CONNECT 127.0.0.1:{} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            echo.port()
        );
        client.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        let mut byte = [0u8; 1];
        while !response.ends_with(b"\r\n\r\n") {
            client.read_exact(&mut byte).await.unwrap();
            response.push(byte[0]);
            assert!(response.len() < 4096);
        }
        assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 200"));
        client.write_all(b"hello").await.unwrap();
        let mut echo_back = [0u8; 5];
        client.read_exact(&mut echo_back).await.unwrap();
        assert_eq!(&echo_back, b"hello");
        cancel.cancel();
    }

    #[tokio::test]
    async fn tcp_tunnel_outlives_the_handshake_timeout() {
        let echo = spawn_echo().await;
        let outbound = Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct").unwrap()));
        let server = InboundServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            outbound,
            InboundLimits {
                max_connections: 4,
                handshake_timeout: Duration::from_millis(200),
                ..InboundLimits::default()
            },
        )
        .await
        .unwrap();
        let address = server.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            server.run(token).await.unwrap();
        });
        let mut client = TcpStream::connect(address).await.unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0u8; 2];
        client.read_exact(&mut greeting).await.unwrap();
        let mut request = vec![5, 1, 0, 1];
        request.extend_from_slice(&[127, 0, 0, 1]);
        request.extend_from_slice(&echo.port().to_be_bytes());
        client.write_all(&request).await.unwrap();
        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], 0);
        // The handshake budget has already expired. A healthy long-lived
        // tunnel must still carry data; the timeout is for the handshake, not
        // for the lifetime of the connection.
        tokio::time::sleep(Duration::from_millis(600)).await;
        client.write_all(b"still-alive").await.unwrap();
        let mut echo_back = [0u8; 11];
        tokio::time::timeout(Duration::from_secs(2), client.read_exact(&mut echo_back))
            .await
            .expect("a tunnel must not be killed by the handshake timeout")
            .unwrap();
        assert_eq!(&echo_back, b"still-alive");
        cancel.cancel();
    }

    #[tokio::test]
    async fn non_loopback_ingress_is_rejected() {
        let outbound = Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct").unwrap()));
        let error = match InboundServer::bind(
            "0.0.0.0:0".parse().unwrap(),
            outbound,
            InboundLimits::default(),
        )
        .await
        {
            Ok(_) => panic!("non-loopback ingress must be rejected"),
            Err(error) => error,
        };
        assert_eq!(error.code, ErrorCode::PermissionDenied);
    }

    async fn spawn_udp_echo() -> SocketAddr {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buffer = vec![0u8; 65_535];
            loop {
                let Ok((read, peer)) = socket.recv_from(&mut buffer).await else {
                    return;
                };
                if socket.send_to(&buffer[..read], peer).await.is_err() {
                    return;
                }
            }
        });
        address
    }

    async fn spawn_udp_echo_v6() -> SocketAddr {
        let socket = UdpSocket::bind("[::1]:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buffer = vec![0u8; 65_535];
            loop {
                let Ok((read, peer)) = socket.recv_from(&mut buffer).await else {
                    return;
                };
                if socket.send_to(&buffer[..read], peer).await.is_err() {
                    return;
                }
            }
        });
        address
    }

    /// Open a SOCKS5 UDP ASSOCIATE. The declared address is what the client
    /// tells the proxy it will send from; many clients declare 0.0.0.0:0.
    async fn open_udp_association(
        proxy: SocketAddr,
        declared: SocketAddr,
    ) -> (TcpStream, SocketAddr) {
        let mut client = TcpStream::connect(proxy).await.unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0u8; 2];
        client.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 0]);
        let mut request = vec![5, 3, 0];
        match declared.ip() {
            std::net::IpAddr::V4(address) => {
                request.push(1);
                request.extend_from_slice(&address.octets());
            }
            std::net::IpAddr::V6(address) => {
                request.push(4);
                request.extend_from_slice(&address.octets());
            }
        }
        request.extend_from_slice(&declared.port().to_be_bytes());
        client.write_all(&request).await.unwrap();
        let reply = read_socks5_reply(&mut client).await;
        (client, reply)
    }

    async fn read_socks5_reply(client: &mut TcpStream) -> SocketAddr {
        let mut header = [0u8; 4];
        client.read_exact(&mut header).await.unwrap();
        assert_eq!(header[0], 5);
        let address = match header[3] {
            1 => {
                let mut octets = [0u8; 4];
                client.read_exact(&mut octets).await.unwrap();
                std::net::IpAddr::V4(std::net::Ipv4Addr::from(octets))
            }
            4 => {
                let mut octets = [0u8; 16];
                client.read_exact(&mut octets).await.unwrap();
                std::net::IpAddr::V6(std::net::Ipv6Addr::from(octets))
            }
            other => panic!("unexpected reply address type {other}"),
        };
        let mut port = [0u8; 2];
        client.read_exact(&mut port).await.unwrap();
        SocketAddr::new(address, u16::from_be_bytes(port))
    }

    fn udp_request(target: SocketAddr, payload: &[u8]) -> Vec<u8> {
        let mut datagram = vec![0u8, 0, 0];
        match target.ip() {
            std::net::IpAddr::V4(address) => {
                datagram.push(1);
                datagram.extend_from_slice(&address.octets());
            }
            std::net::IpAddr::V6(address) => {
                datagram.push(4);
                datagram.extend_from_slice(&address.octets());
            }
        }
        datagram.extend_from_slice(&target.port().to_be_bytes());
        datagram.extend_from_slice(payload);
        datagram
    }

    fn parse_udp_response(datagram: &[u8]) -> (SocketAddr, Vec<u8>) {
        assert_eq!(&datagram[..3], &[0, 0, 0]);
        let (ip, offset) = match datagram[3] {
            1 => (
                std::net::IpAddr::V4(std::net::Ipv4Addr::new(
                    datagram[4],
                    datagram[5],
                    datagram[6],
                    datagram[7],
                )),
                8,
            ),
            4 => {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&datagram[4..20]);
                (std::net::IpAddr::V6(std::net::Ipv6Addr::from(octets)), 20)
            }
            other => panic!("unexpected response address type {other}"),
        };
        let port = u16::from_be_bytes([datagram[offset], datagram[offset + 1]]);
        (SocketAddr::new(ip, port), datagram[offset + 2..].to_vec())
    }

    #[tokio::test]
    async fn socks5_udp_associate_is_refused_for_a_tcp_only_outbound() {
        let config = NativeProxyConfig {
            protocol: proxy::ProxyProtocol::HttpConnect,
            endpoint: crate::snapshot::ProxyEndpoint {
                host: "127.0.0.1".to_owned(),
                port: 9,
            },
            secret_reference: None,
            server_name: None,
            tls_insecure: false,
        };
        let outbound = Arc::new(
            NativeProxyOutbound::new(
                OutboundId::parse("ob_http").unwrap(),
                config,
                Duration::from_millis(200),
            )
            .unwrap(),
        );
        let (address, cancel) = start_server(outbound).await;
        let mut client = TcpStream::connect(address).await.unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0u8; 2];
        client.read_exact(&mut greeting).await.unwrap();
        client
            .write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0])
            .await
            .unwrap();
        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], 0x07);
        cancel.cancel();
    }

    #[tokio::test]
    async fn socks5_udp_associate_carries_real_datagrams_to_the_direct_outbound() {
        let echo = spawn_udp_echo().await;
        let outbound = Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct").unwrap()));
        let (address, cancel) = start_server(outbound).await;
        let (_control, relay) = open_udp_association(address, "0.0.0.0:0".parse().unwrap()).await;
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client
            .send_to(&udp_request(echo, b"udp-echo"), relay)
            .await
            .unwrap();
        let mut buffer = [0u8; 4096];
        let (read, _) = tokio::time::timeout(Duration::from_secs(2), client.recv_from(&mut buffer))
            .await
            .expect("UDP relay must return the echo")
            .unwrap();
        let (source, payload) = parse_udp_response(&buffer[..read]);
        assert_eq!(payload, b"udp-echo");
        assert_eq!(source, echo);
        cancel.cancel();
    }

    /// A UDP echo reachable through both `localhost` resolutions, so a domain
    /// target test does not depend on which family the resolver returns first.
    async fn spawn_udp_echo_pair() -> u16 {
        async fn serve(socket: UdpSocket) {
            let mut buffer = vec![0u8; 65_535];
            loop {
                let Ok((read, peer)) = socket.recv_from(&mut buffer).await else {
                    return;
                };
                if socket.send_to(&buffer[..read], peer).await.is_err() {
                    return;
                }
            }
        }
        let v6 = UdpSocket::bind("[::1]:0").await.unwrap();
        let port = v6.local_addr().unwrap().port();
        let v4 = UdpSocket::bind(("127.0.0.1", port)).await.unwrap();
        tokio::spawn(serve(v6));
        tokio::spawn(serve(v4));
        port
    }

    #[tokio::test]
    async fn socks5_udp_supports_ipv6_and_domain_targets() {
        let echo_v6 = spawn_udp_echo_v6().await;
        let domain_port = spawn_udp_echo_pair().await;
        let outbound = Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct").unwrap()));
        let (address, cancel) = start_server(outbound).await;
        let (_control, relay) = open_udp_association(address, "0.0.0.0:0".parse().unwrap()).await;
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut buffer = [0u8; 4096];

        client
            .send_to(&udp_request(echo_v6, b"ipv6"), relay)
            .await
            .unwrap();
        let (read, _) = tokio::time::timeout(Duration::from_secs(2), client.recv_from(&mut buffer))
            .await
            .expect("IPv6 UDP target must receive a response")
            .unwrap();
        let (source, payload) = parse_udp_response(&buffer[..read]);
        assert_eq!(payload, b"ipv6");
        assert_eq!(source, echo_v6);

        // A domain target is resolved by the outbound, not guessed locally.
        let mut domain_request = vec![0u8, 0, 0, 3, 9];
        domain_request.extend_from_slice(b"localhost");
        domain_request.extend_from_slice(&domain_port.to_be_bytes());
        domain_request.extend_from_slice(b"domain");
        client.send_to(&domain_request, relay).await.unwrap();
        let (read, _) = tokio::time::timeout(Duration::from_secs(2), client.recv_from(&mut buffer))
            .await
            .expect("domain UDP target must receive a response")
            .unwrap();
        let (_, payload) = parse_udp_response(&buffer[..read]);
        assert_eq!(payload, b"domain");
        cancel.cancel();
    }

    #[tokio::test]
    async fn socks5_udp_rejects_a_foreign_source_and_fragments() {
        let echo = spawn_udp_echo().await;
        let outbound = Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct").unwrap()));
        let server = InboundServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            outbound,
            InboundLimits::default(),
        )
        .await
        .unwrap();
        let address = server.local_addr().unwrap();
        let counters = server.counters();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            server.run(token).await.unwrap();
        });
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let declared = client.local_addr().unwrap();
        let (_control, relay) = open_udp_association(address, declared).await;

        let attacker = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        attacker
            .send_to(&udp_request(echo, b"attacker"), relay)
            .await
            .unwrap();
        let mut buffer = [0u8; 4096];
        assert!(
            tokio::time::timeout(Duration::from_millis(300), attacker.recv_from(&mut buffer))
                .await
                .is_err(),
            "a datagram from a source other than the declared client must be dropped"
        );

        let mut fragmented = udp_request(echo, b"fragment");
        fragmented[2] = 1;
        client.send_to(&fragmented, relay).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(300), client.recv_from(&mut buffer))
                .await
                .is_err(),
            "a fragmented datagram must not be forwarded as a complete one"
        );

        client
            .send_to(&udp_request(echo, b"legit"), relay)
            .await
            .unwrap();
        let (read, _) = tokio::time::timeout(Duration::from_secs(2), client.recv_from(&mut buffer))
            .await
            .expect("the legitimate client must still work")
            .unwrap();
        let (_, payload) = parse_udp_response(&buffer[..read]);
        assert_eq!(payload, b"legit");
        assert!(counters.snapshot(address).udp_rejected >= 2);
        cancel.cancel();
    }

    #[tokio::test]
    async fn socks5_udp_handles_concurrent_datagrams_without_cross_talk() {
        let echo = spawn_udp_echo().await;
        let outbound = Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct").unwrap()));
        let (address, cancel) = start_server(outbound).await;
        let (_control, relay) = open_udp_association(address, "0.0.0.0:0".parse().unwrap()).await;
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        for index in 0..16u8 {
            let payload = format!("datagram-{index}");
            client
                .send_to(&udp_request(echo, payload.as_bytes()), relay)
                .await
                .unwrap();
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut buffer = [0u8; 4096];
        for _ in 0..16 {
            let (read, _) =
                tokio::time::timeout(Duration::from_secs(2), client.recv_from(&mut buffer))
                    .await
                    .expect("every concurrent datagram must be answered")
                    .unwrap();
            let (_, payload) = parse_udp_response(&buffer[..read]);
            seen.insert(String::from_utf8(payload).unwrap());
        }
        assert_eq!(seen.len(), 16);
        cancel.cancel();
    }

    #[tokio::test]
    async fn socks5_udp_receiver_failure_fails_live_flows_and_ends_association() {
        struct FailedReceiver;
        #[async_trait]
        impl OutboundUdp for FailedReceiver {
            async fn send_to(&self, _: &ProxyTarget, _: &[u8]) -> Result<usize, MeshError> {
                unreachable!()
            }
            async fn recv_from(&self, _: &mut [u8]) -> Result<(usize, ProxyTarget), MeshError> {
                Err(MeshError::with_context(
                    ErrorCode::PlatformIo,
                    "receiver closed",
                ))
            }
        }

        let tracker = ConnectionTracker::new(Arc::new(crate::connections::NoProcessLookup));
        let mut map = BTreeMap::new();
        for port in [1234, 1235] {
            let target = ProxyTarget::new("127.0.0.1", port).unwrap();
            let handle = tracker.begin(ConnectionMeta {
                protocol: ConnectionProtocol::Socks5Udp,
                source: "127.0.0.1:5000".parse().unwrap(),
                target: target.clone(),
            });
            handle.mark_active();
            map.insert(
                flow_key(&target),
                UdpFlow {
                    outbound_id: "test".to_owned(),
                    outbound_kind: "direct".to_owned(),
                    handle,
                    failed: false,
                },
            );
        }
        let cancel = CancellationToken::new();
        let flows = Arc::new(StdMutex::new(map));
        run_udp_receiver(
            Arc::new(FailedReceiver),
            UdpReceiverContext {
                outbound_id: "test".to_owned(),
                relay: Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap()),
                rate: None,
                flows: flows.clone(),
                locked: Arc::new(StdMutex::new(None)),
                cancel: cancel.clone(),
                counters: Arc::new(InboundCounters::default()),
                last_activity: Arc::new(AtomicU64::new(now_ms())),
            },
        )
        .await;
        let snapshot = tracker.snapshot();
        assert_eq!((snapshot.stats.active, cancel.is_cancelled()), (0, true));
        assert!(snapshot
            .connections
            .iter()
            .all(|flow| flow.status == ConnectionStatus::Failed));
    }

    #[tokio::test]
    async fn socks5_udp_stop_closes_flow_during_initial_route() {
        struct PendingRoute(tokio::sync::Notify);
        #[async_trait]
        impl IngressRouter for PendingRoute {
            async fn route(&self, _: &ProxyTarget) -> Result<RouteDecision, RouteFailure> {
                self.0.notify_one();
                std::future::pending().await
            }
        }
        let router = Arc::new(PendingRoute(tokio::sync::Notify::new()));
        let tracker = ConnectionTracker::new(Arc::new(crate::connections::NoProcessLookup));
        let server = InboundServer::bind_routed(
            "127.0.0.1:0".parse().unwrap(),
            RouterSlot::new(router.clone()),
            InboundLimits::default(),
            tracker.clone(),
        )
        .await
        .unwrap();
        let address = server.local_addr().unwrap();
        let counters = server.counters();
        let cancel = CancellationToken::new();
        let task = tokio::spawn(server.run(cancel.clone()));
        let (_control, relay) = open_udp_association(address, "0.0.0.0:0".parse().unwrap()).await;
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client
            .send_to(&udp_request(address, b"pending"), relay)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), router.0.notified())
            .await
            .unwrap();
        assert_eq!(tracker.snapshot().stats.active, 1);
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                tracker.snapshot().stats.active,
                counters.snapshot(address).udp_active
            ),
            (0, 0)
        );
    }

    #[tokio::test]
    async fn socks5_udp_association_ends_with_the_control_connection() {
        let echo = spawn_udp_echo().await;
        let outbound = Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct").unwrap()));
        let server = InboundServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            outbound,
            InboundLimits::default(),
        )
        .await
        .unwrap();
        let address = server.local_addr().unwrap();
        let counters = server.counters();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            server.run(token).await.unwrap();
        });
        let (control, relay) = open_udp_association(address, "0.0.0.0:0".parse().unwrap()).await;
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client
            .send_to(&udp_request(echo, b"alive"), relay)
            .await
            .unwrap();
        let mut buffer = [0u8; 4096];
        let _ = tokio::time::timeout(Duration::from_secs(2), client.recv_from(&mut buffer)).await;
        assert_eq!(counters.snapshot(address).udp_active, 1);

        drop(control);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while counters.snapshot(address).udp_active != 0 && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            counters.snapshot(address).udp_active,
            0,
            "closing the TCP control connection must release the association"
        );
        cancel.cancel();
    }

    #[tokio::test]
    async fn socks5_udp_association_is_bounded_and_times_out_when_idle() {
        let outbound = Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct").unwrap()));
        let server = InboundServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            outbound,
            InboundLimits {
                max_connections: 1,
                udp_idle: Duration::from_millis(200),
                ..InboundLimits::default()
            },
        )
        .await
        .unwrap();
        let address = server.local_addr().unwrap();
        let counters = server.counters();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            server.run(token).await.unwrap();
        });
        let (control, _relay) = open_udp_association(address, "0.0.0.0:0".parse().unwrap()).await;
        assert_eq!(counters.snapshot(address).udp_active, 1);

        // The single connection permit is held by the association; a second
        // client is rejected instead of growing unbounded state.
        let mut second = TcpStream::connect(address).await.unwrap();
        let mut greeting = [0u8; 2];
        let rejected =
            tokio::time::timeout(Duration::from_millis(500), second.read_exact(&mut greeting))
                .await;
        assert!(
            rejected.is_err() || rejected.unwrap().is_err(),
            "a second association must be rejected while the limit is reached"
        );

        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            counters.snapshot(address).udp_active,
            0,
            "an idle association must be released by the bound"
        );
        drop(control);
        cancel.cancel();
    }

    #[tokio::test]
    async fn stopping_the_ingress_closes_an_active_tunnel() {
        let echo = spawn_echo().await;
        let outbound = Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct").unwrap()));
        let (address, cancel) = start_server(outbound).await;
        let mut client = TcpStream::connect(address).await.unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0u8; 2];
        client.read_exact(&mut greeting).await.unwrap();
        let mut request = vec![5, 1, 0, 1];
        request.extend_from_slice(&[127, 0, 0, 1]);
        request.extend_from_slice(&echo.port().to_be_bytes());
        client.write_all(&request).await.unwrap();
        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], 0);
        client.write_all(b"before-stop").await.unwrap();
        let mut echo_back = [0u8; 11];
        client.read_exact(&mut echo_back).await.unwrap();
        assert_eq!(&echo_back, b"before-stop");

        cancel.cancel();
        let mut byte = [0u8; 1];
        let closed = tokio::time::timeout(Duration::from_secs(2), client.read(&mut byte)).await;
        match closed {
            Ok(Ok(0)) | Ok(Err(_)) => {}
            Ok(Ok(_)) => panic!("the tunnel delivered data after cancellation"),
            Err(_) => panic!("stopping the ingress must close active tunnels"),
        }
    }

    struct SelfLoopOutbound {
        id: OutboundId,
        port: std::sync::atomic::AtomicU16,
    }

    #[async_trait]
    impl InboundOutbound for SelfLoopOutbound {
        fn outbound_id(&self) -> &OutboundId {
            &self.id
        }

        async fn connect(&self, target: &ProxyTarget) -> Result<ProxyStream, MeshError> {
            let port = self.port.load(Ordering::Relaxed);
            let mut stream = TcpStream::connect(("127.0.0.1", port))
                .await
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("self-loop connect failed: {error}"),
                    )
                })?;
            stream.write_all(&[5, 1, 0]).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("self-loop greeting failed: {error}"),
                )
            })?;
            let mut greeting = [0u8; 2];
            stream.read_exact(&mut greeting).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("self-loop greeting reply failed: {error}"),
                )
            })?;
            if greeting != [5, 0] {
                return Err(MeshError::with_context(
                    ErrorCode::HandshakeFailed,
                    "self-loop ingress did not accept the method",
                ));
            }
            let mut request = vec![5, 1, 0];
            if let Ok(address) = target.host.parse::<std::net::Ipv4Addr>() {
                request.push(1);
                request.extend_from_slice(&address.octets());
            } else {
                if target.host.len() > 255 {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "self-loop target hostname is too long",
                    ));
                }
                request.push(3);
                request.push(target.host.len() as u8);
                request.extend_from_slice(target.host.as_bytes());
            }
            request.extend_from_slice(&target.port.to_be_bytes());
            stream.write_all(&request).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("self-loop request failed: {error}"),
                )
            })?;
            Ok(Box::pin(stream))
        }
    }

    #[tokio::test]
    async fn a_recursive_proxy_path_is_bounded_by_the_connection_limit() {
        let echo = spawn_echo().await;
        let outbound = Arc::new(SelfLoopOutbound {
            id: OutboundId::parse("ob_loop").unwrap(),
            port: std::sync::atomic::AtomicU16::new(0),
        });
        let server = InboundServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            outbound.clone(),
            InboundLimits {
                max_connections: 4,
                handshake_timeout: Duration::from_millis(300),
                ..InboundLimits::default()
            },
        )
        .await
        .unwrap();
        let address = server.local_addr().unwrap();
        outbound.port.store(address.port(), Ordering::Relaxed);
        let counters = server.counters();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            server.run(token).await.unwrap();
        });
        let mut client = TcpStream::connect(address).await.unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0u8; 2];
        client.read_exact(&mut greeting).await.unwrap();
        let mut request = vec![5, 1, 0, 1];
        request.extend_from_slice(&[127, 0, 0, 1]);
        request.extend_from_slice(&echo.port().to_be_bytes());
        client.write_all(&request).await.unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            let snapshot = counters.snapshot(address);
            if snapshot.rejected > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let snapshot = counters.snapshot(address);
        assert!(
            snapshot.accepted <= 4,
            "recursive connections exceeded the limit: {snapshot:?}"
        );
        assert!(
            snapshot.rejected > 0,
            "the connection limit never rejected a recursive hop: {snapshot:?}"
        );
        cancel.cancel();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while counters.snapshot(address).active != 0 && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(counters.snapshot(address).active, 0);
    }

    #[tokio::test]
    async fn native_proxy_outbound_can_back_the_ingress() {
        let echo = spawn_echo().await;
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_address = proxy_listener.local_addr().unwrap();
        // Minimal HTTP CONNECT proxy in the test.
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = proxy_listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut headers = Vec::new();
                    let mut byte = [0u8; 1];
                    while !headers.ends_with(b"\r\n\r\n") {
                        if stream.read_exact(&mut byte).await.is_err() {
                            return;
                        }
                        headers.push(byte[0]);
                    }
                    let text = String::from_utf8_lossy(&headers).into_owned();
                    let Some(target) = text
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .and_then(|value| value.parse::<SocketAddr>().ok())
                    else {
                        return;
                    };
                    let Ok(mut upstream) = TcpStream::connect(target).await else {
                        return;
                    };
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                        .await;
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
                });
            }
        });
        let config = NativeProxyConfig {
            protocol: proxy::ProxyProtocol::HttpConnect,
            endpoint: crate::proxy::parse_proxy_endpoint(proxy_address),
            secret_reference: None,
            server_name: None,
            tls_insecure: false,
        };
        let outbound = Arc::new(
            NativeProxyOutbound::new(
                OutboundId::parse("ob_native").unwrap(),
                config,
                Duration::from_secs(2),
            )
            .unwrap(),
        );
        let (address, cancel) = start_server(outbound).await;
        let mut client = TcpStream::connect(address).await.unwrap();
        let request = format!(
            "CONNECT 127.0.0.1:{} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            echo.port()
        );
        client.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        let mut byte = [0u8; 1];
        while !response.ends_with(b"\r\n\r\n") {
            client.read_exact(&mut byte).await.unwrap();
            response.push(byte[0]);
        }
        assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 200"));
        client.write_all(b"native").await.unwrap();
        let mut echo_back = [0u8; 6];
        client.read_exact(&mut echo_back).await.unwrap();
        assert_eq!(&echo_back, b"native");
        cancel.cancel();
    }

    #[tokio::test]
    async fn client_disconnect_during_relay_is_closed_not_failed() {
        let tracker = ConnectionTracker::new(Arc::new(crate::connections::NoProcessLookup));
        let target = ProxyTarget::new("example.com", 443).unwrap();
        let reset = tracker.begin(ConnectionMeta {
            protocol: ConnectionProtocol::HttpConnect,
            target: target.clone(),
            source: "127.0.0.1:45678".parse().unwrap(),
        });
        finish_relay(
            &reset,
            Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                "reading from the client failed: Connection reset by peer (os error 54)",
            )),
        );
        let upstream = tracker.begin(ConnectionMeta {
            protocol: ConnectionProtocol::HttpConnect,
            target,
            source: "127.0.0.1:45679".parse().unwrap(),
        });
        finish_relay(
            &upstream,
            Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                "reading from the upstream failed: Connection reset by peer (os error 54)",
            )),
        );
        let snapshot = tracker.snapshot();
        let by_id = |id: u64| {
            snapshot
                .connections
                .iter()
                .find(|connection| connection.id == id)
                .unwrap()
                .clone()
        };
        assert_eq!(by_id(reset.id()).status, ConnectionStatus::Closed);
        assert!(by_id(reset.id()).failure.is_none());
        assert_eq!(by_id(upstream.id()).status, ConnectionStatus::Failed);
        assert_eq!(snapshot.failures.len(), 1);
        assert_eq!(snapshot.failures[0].id, upstream.id());
    }
}

#[cfg(test)]
mod direct_udp_bind_tests {
    use super::*;

    #[tokio::test]
    async fn direct_udp_association_binds_wildcard_for_non_loopback_targets() {
        let (v4, v6) = bind_direct_udp_sockets()
            .await
            .expect("bind direct UDP sockets");
        let v4_addr = v4.local_addr().expect("ipv4 local address");
        assert!(
            v4_addr.ip().is_unspecified(),
            "direct IPv4 UDP must bind wildcard, got {v4_addr}"
        );
        if let Some(v6) = v6 {
            let v6_addr = v6.local_addr().expect("ipv6 local address");
            assert!(
                v6_addr.ip().is_unspecified(),
                "direct IPv6 UDP must bind wildcard, got {v6_addr}"
            );
        }
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    /// Regression for the service_flow restart race: a listener must not
    /// report stopped while an accepted connection task still owns a socket
    /// bound to the same loopback port, otherwise an immediate reconnect of
    /// the deterministic app ingress can fail with EADDRINUSE.
    #[tokio::test]
    async fn stop_drains_accepted_connections_before_listener_port_is_reusable() {
        // Choose a port outside both the OS ephemeral range (so the kernel
        // cannot hand it to a parallel test between iterations) and the
        // app-ingress stable-port range 20000..=28999 used by concurrent
        // workspace/Tauri suites. The per-call counter also prevents two
        // instances of this test in the same process from probing the same
        // starting port.
        static LIFECYCLE_PORT_OFFSET: std::sync::atomic::AtomicU32 =
            std::sync::atomic::AtomicU32::new(0);
        let mut address = None;
        let slot = LIFECYCLE_PORT_OFFSET.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let start = 30_000
            + ((std::process::id()
                .wrapping_mul(31)
                .wrapping_add(slot.wrapping_mul(137))
                % 2_600) as u16);
        for offset in 0..500u16 {
            let port = 30_000 + ((start - 30_000 + offset) % 2_700);
            let candidate: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
            if let Ok(probe) = bind_ingress_listener_once(candidate).await {
                drop(probe);
                address = Some(candidate);
                break;
            }
        }
        let address = address.expect("a free non-ephemeral loopback port for the lifecycle test");
        let outbound: Arc<dyn InboundOutbound> = Arc::new(DirectOutbound::new(
            OutboundId::parse("ob_lifecycle").unwrap(),
        ));
        for iteration in 0..50 {
            let server = InboundServer::bind(address, outbound.clone(), InboundLimits::default())
                .await
                .unwrap_or_else(|error| panic!("iteration {iteration} bind: {error}"));
            let counters = server.counters();
            let cancel = CancellationToken::new();
            let token = cancel.clone();
            let task = tokio::spawn(async move { server.run(token).await });
            // Connect but send no handshake bytes: the handler stays active
            // in peek() until cancellation reaches its task.
            let client = tokio::net::TcpStream::connect(address).await.unwrap();
            let active_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            while counters.active.load(Ordering::Relaxed) == 0 {
                assert!(
                    tokio::time::Instant::now() < active_deadline,
                    "iteration {iteration}: accepted connection was not tracked"
                );
                tokio::task::yield_now().await;
            }
            cancel.cancel();
            let joined = tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .unwrap_or_else(|_| panic!("iteration {iteration}: stop timed out"))
                .expect("ingress task join");
            joined.expect("ingress run result");
            assert_eq!(
                counters.active.load(Ordering::Relaxed),
                0,
                "iteration {iteration}: stop returned before accepted connection closed"
            );
            drop(client);
            let rebound = bind_ingress_listener(address)
                .await
                .unwrap_or_else(|error| {
                    panic!("iteration {iteration}: port not reusable: {error}")
                });
            drop(rebound);
        }
    }
}
