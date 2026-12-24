//! Native proxy client and protocol verification.
//!
//! P0 implements the two protocols MeshVia can prove end-to-end without
//! inventing cryptography: HTTP CONNECT and SOCKS5. Shadowsocks/Outline
//! access-key support is gated on the core-selection ADR; the typed adapter
//! reports `unsupported` instead of silently using direct egress.
//!
//! Verification always performs a real handshake. A listening port is never
//! reported as an available proxy.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha224};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::task::JoinSet;
use zeroize::Zeroizing;

use crate::snapshot::ProxyEndpoint;

const MAX_HANDSHAKE_RESPONSE: usize = 16 * 1024;
const MAX_DISCOVERY_CANDIDATES: usize = 32;
const MAX_PROXY_USERNAME: usize = 255;
const MAX_PROXY_PASSWORD: usize = 1024;
const PROXY_SECRET_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyProtocol {
    HttpConnect,
    /// HTTP CONNECT delivered over a TLS connection to the proxy endpoint.
    HttpsProxy,
    Socks5,
    Shadowsocks,
    /// Trojan over TLS (TCP only; UDP is not supported in M1).
    Trojan,
    /// AnyTLS over TLS with multiplexed streams (TCP only; UDP is not
    /// supported in M1).
    AnyTls,
}

/// Upstream proxy credentials. They are only built from the platform secure
/// store, never serialized into the gateway configuration and never printed.
#[derive(Clone)]
pub struct ProxyCredentials {
    pub username: String,
    password: Zeroizing<String>,
}

impl std::fmt::Debug for ProxyCredentials {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProxyCredentials")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .finish()
    }
}

impl ProxyCredentials {
    pub fn new(
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Result<Self, MeshError> {
        let username = username.into();
        let password = Zeroizing::new(password.into());
        validate_credentials(&username, &password)?;
        Ok(Self { username, password })
    }

    pub fn password(&self) -> &str {
        &self.password
    }

    /// Store both fields in one bounded JSON secret so the configuration only
    /// ever contains a reference.
    pub fn to_secret(&self) -> Zeroizing<String> {
        #[derive(Serialize)]
        struct Stored<'a> {
            version: u32,
            username: &'a str,
            password: &'a str,
        }
        let serialized = serde_json::to_string(&Stored {
            version: PROXY_SECRET_VERSION,
            username: &self.username,
            password: &self.password,
        })
        .expect("proxy credentials serialize");
        Zeroizing::new(serialized)
    }

    pub fn from_secret(secret: &str) -> Result<Self, MeshError> {
        #[derive(Deserialize)]
        struct Stored {
            version: u32,
            username: String,
            password: String,
        }
        if secret.len() > 4096 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "stored proxy credentials are too large",
            ));
        }
        let stored: Stored = serde_json::from_str(secret).map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "stored proxy credentials are invalid",
            )
        })?;
        if stored.version != PROXY_SECRET_VERSION {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "stored proxy credentials use an unsupported version",
            ));
        }
        let password = Zeroizing::new(stored.password);
        validate_credentials(&stored.username, &password)?;
        Ok(Self {
            username: stored.username,
            password,
        })
    }

    fn http_authorization(&self) -> String {
        let encoded = base64::engine::general_purpose::STANDARD.encode(format!(
            "{}:{}",
            self.username,
            self.password.as_str()
        ));
        format!("Proxy-Authorization: Basic {encoded}\r\n")
    }
}

fn validate_credentials(username: &str, password: &str) -> Result<(), MeshError> {
    if username.is_empty()
        || username.len() > MAX_PROXY_USERNAME
        || username.chars().any(char::is_control)
        || username.contains(':')
    {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "proxy username must be 1..=255 characters without ':' or control characters",
        ));
    }
    if password.len() > MAX_PROXY_PASSWORD || password.chars().any(char::is_control) {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "proxy password must be at most 1024 characters without control characters",
        ));
    }
    Ok(())
}

impl ProxyProtocol {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HttpConnect => "http_connect",
            Self::HttpsProxy => "https_proxy",
            Self::Socks5 => "socks5",
            Self::Shadowsocks => "shadowsocks",
            Self::Trojan => "trojan",
            Self::AnyTls => "anytls",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyTarget {
    pub host: String,
    pub port: u16,
}

impl ProxyTarget {
    pub fn new(host: impl Into<String>, port: u16) -> Result<Self, MeshError> {
        let host = host.into();
        if host.is_empty()
            || host.len() > 253
            || host.chars().any(char::is_control)
            || host.chars().any(char::is_whitespace)
            || port == 0
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "proxy target must be HOST:PORT",
            ));
        }
        Ok(Self { host, port })
    }

    pub fn authority(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyHandshake {
    Available,
    AuthenticationRequired,
    AuthenticationFailed,
    Unsupported,
    Rejected,
    Timeout,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyProbe {
    pub protocol: ProxyProtocol,
    pub endpoint: ProxyEndpoint,
    pub target: ProxyTarget,
    pub handshake: ProxyHandshake,
    pub tcp_reachable: bool,
    pub tcp_connect_supported: bool,
    /// `None` means the protocol was not probed (for example HTTP has no UDP
    /// association, and Shadowsocks is not implemented yet).
    pub udp_supported: Option<bool>,
    pub latency_ms: Option<u64>,
    pub detail: String,
    pub observed_at_ms: u64,
}

impl ProxyProbe {
    pub fn is_available(&self) -> bool {
        self.handshake == ProxyHandshake::Available && self.tcp_connect_supported
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeProxyConfig {
    pub protocol: ProxyProtocol,
    pub endpoint: ProxyEndpoint,
    /// Reference into the platform secure store. The secret itself is never
    /// carried in this struct or written to logs.
    pub secret_reference: Option<String>,
    /// Optional TLS SNI override for TLS-based proxy protocols.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    /// Disable upstream certificate verification for nodes imported from
    /// configs that explicitly set `skip-cert-verify: true`. Off by default.
    #[serde(default)]
    pub tls_insecure: bool,
}

impl NativeProxyConfig {
    pub fn label(&self) -> String {
        format!("{}://{}", self.protocol.as_str(), self.endpoint.label())
    }
}

pub async fn probe(
    protocol: ProxyProtocol,
    endpoint: &ProxyEndpoint,
    target: &ProxyTarget,
    timeout: Duration,
) -> ProxyProbe {
    probe_with_credentials(protocol, endpoint, None, target, timeout).await
}

pub async fn probe_with_credentials(
    protocol: ProxyProtocol,
    endpoint: &ProxyEndpoint,
    credentials: Option<&ProxyCredentials>,
    target: &ProxyTarget,
    timeout: Duration,
) -> ProxyProbe {
    let started = Instant::now();
    let mut probe = match protocol {
        ProxyProtocol::HttpConnect => probe_http(endpoint, credentials, target, timeout).await,
        ProxyProtocol::Socks5 => probe_socks5(endpoint, credentials, target, timeout).await,
        ProxyProtocol::HttpsProxy => {
            probe_https_proxy(endpoint, None, false, credentials, target, timeout).await
        }
        ProxyProtocol::Shadowsocks => ProxyProbe {
            protocol,
            endpoint: endpoint.clone(),
            target: target.clone(),
            handshake: ProxyHandshake::Unsupported,
            tcp_reachable: false,
            tcp_connect_supported: false,
            udp_supported: None,
            latency_ms: None,
            detail: "native Shadowsocks adapter is awaiting the core-selection ADR".to_owned(),
            observed_at_ms: now_ms(),
        },
        ProxyProtocol::Trojan => ProxyProbe {
            protocol,
            endpoint: endpoint.clone(),
            target: target.clone(),
            handshake: ProxyHandshake::Unsupported,
            tcp_reachable: false,
            tcp_connect_supported: false,
            udp_supported: None,
            latency_ms: None,
            detail: "Trojan probe requires a stored password; use probe_trojan".to_owned(),
            observed_at_ms: now_ms(),
        },
        ProxyProtocol::AnyTls => ProxyProbe {
            protocol,
            endpoint: endpoint.clone(),
            target: target.clone(),
            handshake: ProxyHandshake::Unsupported,
            tcp_reachable: false,
            tcp_connect_supported: false,
            udp_supported: Some(false),
            latency_ms: None,
            detail: "AnyTLS probe requires a stored password; use anytls::probe".to_owned(),
            observed_at_ms: now_ms(),
        },
    };
    if probe.latency_ms.is_none() {
        probe.latency_ms = Some(started.elapsed().as_millis() as u64);
    }
    probe
}

/// Probe every loopback listener from a snapshot, bounded in count and time.
/// A probe failure is evidence about that listener, never a reason to fall
/// back to direct egress.
pub async fn verify_local_candidates(
    listeners: &[crate::snapshot::ProxyListener],
    target: &ProxyTarget,
    timeout: Duration,
) -> Vec<ProxyProbe> {
    let endpoints: Vec<ProxyEndpoint> = listeners
        .iter()
        .filter(|listener| listener.loopback)
        .map(|listener| ProxyEndpoint {
            host: listener.address.ip().to_string(),
            port: listener.address.port(),
        })
        .collect();
    verify_endpoints(&endpoints, target, timeout).await
}

/// Probe a bounded set of explicit endpoints with real HTTP CONNECT and SOCKS5
/// handshakes. Discovery never treats a listening port as an available proxy.
pub async fn verify_endpoints(
    endpoints: &[ProxyEndpoint],
    target: &ProxyTarget,
    timeout: Duration,
) -> Vec<ProxyProbe> {
    let mut seen = std::collections::BTreeSet::new();
    let candidates: Vec<ProxyEndpoint> = endpoints
        .iter()
        .filter_map(|endpoint| {
            if endpoint.port == 0 {
                return None;
            }
            seen.insert(endpoint.label()).then_some(endpoint.clone())
        })
        .take(MAX_DISCOVERY_CANDIDATES)
        .collect();
    let mut tasks = JoinSet::new();
    for endpoint in candidates {
        for protocol in [ProxyProtocol::HttpConnect, ProxyProtocol::Socks5] {
            let endpoint = endpoint.clone();
            let target = target.clone();
            tasks.spawn(async move { probe(protocol, &endpoint, &target, timeout).await });
        }
    }
    let mut results = Vec::new();
    while let Some(result) = tasks.join_next().await {
        if let Ok(probe) = result {
            results.push(probe);
        }
    }
    results.sort_by(|left, right| {
        left.endpoint
            .label()
            .cmp(&right.endpoint.label())
            .then_with(|| left.protocol.as_str().cmp(right.protocol.as_str()))
    });
    results
}

pub(crate) async fn connect_proxy(
    endpoint: &ProxyEndpoint,
    timeout: Duration,
) -> Result<TcpStream, MeshError> {
    match tokio::time::timeout(
        timeout,
        meshvia_connect::platform::connect_tcp(&endpoint.host, endpoint.port),
    )
    .await
    {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(error)) => Err(MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("proxy {} is unreachable: {error}", endpoint.label()),
        )),
        Err(_) => Err(MeshError::with_context(
            ErrorCode::PlatformTimeout,
            format!("proxy {} connect timed out", endpoint.label()),
        )),
    }
}

async fn probe_http(
    endpoint: &ProxyEndpoint,
    credentials: Option<&ProxyCredentials>,
    target: &ProxyTarget,
    timeout: Duration,
) -> ProxyProbe {
    let mut probe = ProxyProbe {
        protocol: ProxyProtocol::HttpConnect,
        endpoint: endpoint.clone(),
        target: target.clone(),
        handshake: ProxyHandshake::Unreachable,
        tcp_reachable: false,
        tcp_connect_supported: false,
        udp_supported: Some(false),
        latency_ms: None,
        detail: String::new(),
        observed_at_ms: now_ms(),
    };
    let started = Instant::now();
    let mut stream = match connect_proxy(endpoint, timeout).await {
        Ok(stream) => stream,
        Err(error) => {
            probe.detail = error
                .context
                .unwrap_or_else(|| error.code.name().to_owned());
            return probe;
        }
    };
    probe.tcp_reachable = true;
    let authorization = credentials
        .map(ProxyCredentials::http_authorization)
        .unwrap_or_default();
    let request = format!(
        "CONNECT {} HTTP/1.1\r\nHost: {}\r\nProxy-Connection: keep-alive\r\n{authorization}\r\n",
        target.authority(),
        target.authority()
    );
    if tokio::time::timeout(timeout, stream.write_all(request.as_bytes()))
        .await
        .map(|result| result.is_err())
        .unwrap_or(true)
    {
        probe.handshake = ProxyHandshake::Timeout;
        probe.detail = "writing the CONNECT request timed out".to_owned();
        return probe;
    }
    let response = match read_http_headers(&mut stream, timeout).await {
        Ok(response) => response,
        Err(error) => {
            probe.handshake = if error.code == ErrorCode::PlatformTimeout {
                ProxyHandshake::Timeout
            } else {
                ProxyHandshake::Rejected
            };
            probe.detail = error
                .context
                .unwrap_or_else(|| error.code.name().to_owned());
            return probe;
        }
    };
    probe.latency_ms = Some(started.elapsed().as_millis() as u64);
    let Some(status) = parse_status_code(&response) else {
        probe.handshake = ProxyHandshake::Rejected;
        probe.detail = "proxy did not return a valid HTTP status line".to_owned();
        return probe;
    };
    match status {
        200..=299 => {
            probe.handshake = ProxyHandshake::Available;
            probe.tcp_connect_supported = true;
            probe.detail = format!("HTTP CONNECT accepted (status {status})");
        }
        407 if credentials.is_some() => {
            probe.handshake = ProxyHandshake::AuthenticationFailed;
            probe.detail = "HTTP proxy rejected the supplied credentials".to_owned();
        }
        407 => {
            probe.handshake = ProxyHandshake::AuthenticationRequired;
            probe.detail = "HTTP proxy requires authentication".to_owned();
        }
        405 | 501 => {
            probe.handshake = ProxyHandshake::Unsupported;
            probe.detail = format!("HTTP CONNECT is not supported (status {status})");
        }
        other => {
            probe.handshake = ProxyHandshake::Rejected;
            probe.detail = format!("HTTP proxy rejected CONNECT (status {other})");
        }
    }
    probe
}

async fn probe_socks5(
    endpoint: &ProxyEndpoint,
    credentials: Option<&ProxyCredentials>,
    target: &ProxyTarget,
    timeout: Duration,
) -> ProxyProbe {
    let mut probe = ProxyProbe {
        protocol: ProxyProtocol::Socks5,
        endpoint: endpoint.clone(),
        target: target.clone(),
        handshake: ProxyHandshake::Unreachable,
        tcp_reachable: false,
        tcp_connect_supported: false,
        udp_supported: None,
        latency_ms: None,
        detail: String::new(),
        observed_at_ms: now_ms(),
    };
    let started = Instant::now();
    let mut stream = match connect_proxy(endpoint, timeout).await {
        Ok(stream) => stream,
        Err(error) => {
            probe.detail = error
                .context
                .unwrap_or_else(|| error.code.name().to_owned());
            return probe;
        }
    };
    probe.tcp_reachable = true;
    match tokio::time::timeout(timeout, socks5_greet(&mut stream, credentials)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            probe.handshake = if error.code == ErrorCode::PermissionDenied {
                if credentials.is_some() {
                    ProxyHandshake::AuthenticationFailed
                } else {
                    ProxyHandshake::AuthenticationRequired
                }
            } else {
                ProxyHandshake::Rejected
            };
            probe.detail = error
                .context
                .unwrap_or_else(|| error.code.name().to_owned());
            return probe;
        }
        Err(_) => {
            probe.handshake = ProxyHandshake::Timeout;
            probe.detail = "SOCKS5 greeting timed out".to_owned();
            return probe;
        }
    }
    // A separate connection is used for the UDP ASSOCIATE probe so a failed
    // TCP CONNECT does not mask UDP capability.
    probe.udp_supported = probe_socks5_udp(endpoint, credentials, timeout).await;
    match tokio::time::timeout(timeout, socks5_connect(&mut stream, target)).await {
        Ok(Ok(())) => {
            probe.handshake = ProxyHandshake::Available;
            probe.tcp_connect_supported = true;
            probe.latency_ms = Some(started.elapsed().as_millis() as u64);
            probe.detail = "SOCKS5 CONNECT accepted".to_owned();
        }
        Ok(Err(error)) => {
            probe.handshake = match error.code {
                ErrorCode::PermissionDenied => {
                    if credentials.is_some() {
                        ProxyHandshake::AuthenticationFailed
                    } else {
                        ProxyHandshake::AuthenticationRequired
                    }
                }
                ErrorCode::PlatformUnsupported => ProxyHandshake::Unsupported,
                _ => ProxyHandshake::Rejected,
            };
            probe.detail = error
                .context
                .unwrap_or_else(|| error.code.name().to_owned());
        }
        Err(_) => {
            probe.handshake = ProxyHandshake::Timeout;
            probe.detail = "SOCKS5 CONNECT timed out".to_owned();
        }
    }
    probe
}

async fn probe_socks5_udp(
    endpoint: &ProxyEndpoint,
    credentials: Option<&ProxyCredentials>,
    timeout: Duration,
) -> Option<bool> {
    let mut stream = connect_proxy(endpoint, timeout).await.ok()?;
    tokio::time::timeout(timeout, socks5_greet(&mut stream, credentials))
        .await
        .ok()?
        .ok()?;
    let associated = tokio::time::timeout(timeout, socks5_request(&mut stream, 0x03, None))
        .await
        .ok()?
        .is_ok();
    if associated {
        // The handshake only proves the proxy accepted UDP ASSOCIATE. The data
        // plane is not exercised here, so `None` keeps the UI honest instead
        // of presenting a handshake as a verified UDP path.
        None
    } else {
        Some(false)
    }
}

async fn read_http_headers<S: AsyncRead + Unpin>(
    stream: &mut S,
    timeout: Duration,
) -> Result<String, MeshError> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];
    tokio::time::timeout(timeout, async {
        while buffer.len() < MAX_HANDSHAKE_RESPONSE {
            stream.read_exact(&mut byte).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading proxy response failed: {error}"),
                )
            })?;
            buffer.push(byte[0]);
            if buffer.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        Ok::<(), MeshError>(())
    })
    .await
    .map_err(|_| {
        MeshError::with_context(ErrorCode::PlatformTimeout, "proxy response timed out")
    })??;
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

fn parse_status_code(response: &str) -> Option<u16> {
    let line = response.lines().next()?;
    let mut parts = line.split_whitespace();
    let version = parts.next()?;
    if !version.starts_with("HTTP/") {
        return None;
    }
    parts.next()?.parse::<u16>().ok()
}

async fn socks5_greet(
    stream: &mut TcpStream,
    credentials: Option<&ProxyCredentials>,
) -> Result<(), MeshError> {
    // Offer no-auth and username/password. Offering the latter without
    // credentials is how the client learns that authentication is actually
    // required, instead of misreporting a normal auth proxy as unsupported.
    stream
        .write_all(&[5, 2, 0x00, 0x02])
        .await
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("writing SOCKS5 greeting failed: {error}"),
            )
        })?;
    let mut response = [0u8; 2];
    stream.read_exact(&mut response).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("reading SOCKS5 greeting failed: {error}"),
        )
    })?;
    if response[0] != 5 {
        return Err(MeshError::with_context(
            ErrorCode::ProtocolVersionMismatch,
            "SOCKS5 proxy returned another protocol version",
        ));
    }
    match response[1] {
        0x00 => Ok(()),
        0x02 => {
            let Some(credentials) = credentials else {
                return Err(MeshError::with_context(
                    ErrorCode::PermissionDenied,
                    "SOCKS5 proxy requires username/password authentication",
                ));
            };
            socks5_authenticate(stream, credentials).await
        }
        0xff => Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "SOCKS5 proxy rejected all offered authentication methods",
        )),
        other => Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            format!("SOCKS5 proxy selected unsupported auth method {other:#04x}"),
        )),
    }
}

async fn socks5_authenticate(
    stream: &mut TcpStream,
    credentials: &ProxyCredentials,
) -> Result<(), MeshError> {
    let username = credentials.username.as_bytes();
    let password = credentials.password.as_bytes();
    if username.len() > 255 || password.len() > 255 {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "SOCKS5 credentials exceed the protocol length limit",
        ));
    }
    let mut request = vec![1, username.len() as u8];
    request.extend_from_slice(username);
    request.push(password.len() as u8);
    request.extend_from_slice(password);
    stream.write_all(&request).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("writing SOCKS5 authentication failed: {error}"),
        )
    })?;
    let mut response = [0u8; 2];
    stream.read_exact(&mut response).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("reading SOCKS5 authentication failed: {error}"),
        )
    })?;
    if response[0] != 1 {
        return Err(MeshError::with_context(
            ErrorCode::ProtocolVersionMismatch,
            "SOCKS5 proxy returned another authentication version",
        ));
    }
    if response[1] != 0 {
        return Err(MeshError::with_context(
            ErrorCode::PermissionDenied,
            "SOCKS5 proxy rejected the supplied credentials",
        ));
    }
    Ok(())
}

async fn socks5_connect(stream: &mut TcpStream, target: &ProxyTarget) -> Result<(), MeshError> {
    socks5_request(stream, 0x01, Some(target)).await
}

async fn socks5_request(
    stream: &mut TcpStream,
    command: u8,
    target: Option<&ProxyTarget>,
) -> Result<(), MeshError> {
    socks5_request_bound(stream, command, target)
        .await
        .map(|_| ())
}

/// Send a SOCKS5 request and return the BND.ADDR/BND.PORT from the reply.
/// UDP ASSOCIATE needs the bound endpoint; CONNECT ignores it.
async fn socks5_request_bound(
    stream: &mut TcpStream,
    command: u8,
    target: Option<&ProxyTarget>,
) -> Result<(String, u16), MeshError> {
    let (host, port) = match target {
        Some(target) => (target.host.as_str(), target.port),
        None => ("0.0.0.0", 0),
    };
    let mut request = vec![5, command, 0];
    if let Ok(address) = host.parse::<std::net::Ipv4Addr>() {
        request.push(1);
        request.extend_from_slice(&address.octets());
    } else if let Ok(address) = host.parse::<std::net::Ipv6Addr>() {
        request.push(4);
        request.extend_from_slice(&address.octets());
    } else {
        if host.len() > 255 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "SOCKS5 target hostname is too long",
            ));
        }
        request.push(3);
        request.push(host.len() as u8);
        request.extend_from_slice(host.as_bytes());
    }
    request.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&request).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("writing SOCKS5 request failed: {error}"),
        )
    })?;
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("reading SOCKS5 reply failed: {error}"),
        )
    })?;
    if header[0] != 5 {
        return Err(MeshError::with_context(
            ErrorCode::ProtocolVersionMismatch,
            "SOCKS5 proxy returned another protocol version",
        ));
    }
    if header[1] != 0 {
        return Err(MeshError::with_context(
            if header[1] == 0x07 {
                ErrorCode::PlatformUnsupported
            } else {
                ErrorCode::PlatformIo
            },
            format!("SOCKS5 proxy rejected request with code {:#04x}", header[1]),
        ));
    }
    let host = match header[3] {
        0x01 => {
            let mut octets = [0u8; 4];
            stream.read_exact(&mut octets).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading SOCKS5 bound IPv4 address failed: {error}"),
                )
            })?;
            std::net::Ipv4Addr::from(octets).to_string()
        }
        0x04 => {
            let mut octets = [0u8; 16];
            stream.read_exact(&mut octets).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading SOCKS5 bound IPv6 address failed: {error}"),
                )
            })?;
            std::net::Ipv6Addr::from(octets).to_string()
        }
        0x03 => {
            let mut length = [0u8; 1];
            stream.read_exact(&mut length).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading SOCKS5 address length failed: {error}"),
                )
            })?;
            let mut host = vec![0u8; usize::from(length[0])];
            stream.read_exact(&mut host).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading SOCKS5 bound hostname failed: {error}"),
                )
            })?;
            String::from_utf8(host).map_err(|_| {
                MeshError::with_context(
                    ErrorCode::ProtocolVersionMismatch,
                    "SOCKS5 bound hostname is not UTF-8",
                )
            })?
        }
        other => {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                format!("SOCKS5 proxy returned address type {other:#04x}"),
            ))
        }
    };
    let mut port = [0u8; 2];
    stream.read_exact(&mut port).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("reading SOCKS5 bound port failed: {error}"),
        )
    })?;
    Ok((host, u16::from_be_bytes(port)))
}

/// Establish a TCP stream to `target` through the selected native proxy.
pub async fn connect(
    config: &NativeProxyConfig,
    target: &ProxyTarget,
    timeout: Duration,
) -> Result<TcpStream, MeshError> {
    connect_with_credentials(config, None, target, timeout).await
}

pub async fn connect_with_credentials(
    config: &NativeProxyConfig,
    credentials: Option<&ProxyCredentials>,
    target: &ProxyTarget,
    timeout: Duration,
) -> Result<TcpStream, MeshError> {
    match config.protocol {
        ProxyProtocol::HttpConnect => {
            let mut stream = connect_proxy(&config.endpoint, timeout).await?;
            http_connect_over(&mut stream, credentials, target, timeout).await?;
            Ok(stream)
        }
        ProxyProtocol::Socks5 => {
            let mut stream = connect_proxy(&config.endpoint, timeout).await?;
            socks5_greet(&mut stream, credentials).await?;
            socks5_connect(&mut stream, target).await?;
            Ok(stream)
        }
        ProxyProtocol::HttpsProxy | ProxyProtocol::Trojan | ProxyProtocol::AnyTls => {
            Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "TLS proxy protocols need connect_tunnel_with_credentials",
            ))
        }
        ProxyProtocol::Shadowsocks => Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "native Shadowsocks is not implemented; select an evaluated core before enabling it",
        )),
    }
}

/// Byte stream returned by a proxy tunnel (plain TCP or TLS).
pub type ProxyTunnelStream = crate::inbound::ProxyStream;

fn http_connect_request(target: &ProxyTarget, credentials: Option<&ProxyCredentials>) -> String {
    let authorization = credentials
        .map(ProxyCredentials::http_authorization)
        .unwrap_or_default();
    format!(
        "CONNECT {} HTTP/1.1\r\nHost: {}\r\nProxy-Connection: keep-alive\r\n{authorization}\r\n",
        target.authority(),
        target.authority()
    )
}

async fn http_connect_over<S>(
    stream: &mut S,
    credentials: Option<&ProxyCredentials>,
    target: &ProxyTarget,
    timeout: Duration,
) -> Result<(), MeshError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let request = http_connect_request(target, credentials);
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("writing CONNECT failed: {error}"),
            )
        })?;
    let response = read_http_headers(stream, timeout).await?;
    match parse_status_code(&response) {
        Some(200..=299) => Ok(()),
        Some(407) if credentials.is_some() => Err(MeshError::with_context(
            ErrorCode::PermissionDenied,
            "HTTP proxy rejected the supplied credentials",
        )),
        Some(407) => Err(MeshError::with_context(
            ErrorCode::PermissionDenied,
            "HTTP proxy requires authentication",
        )),
        Some(403) => Err(MeshError::with_context(
            ErrorCode::PermissionDenied,
            "HTTP proxy refused CONNECT with status 403",
        )),
        Some(status) => Err(MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("HTTP proxy rejected CONNECT with status {status}"),
        )),
        None => Err(MeshError::with_context(
            ErrorCode::ProtocolVersionMismatch,
            "HTTP proxy did not return a valid status line",
        )),
    }
}

/// TLS client configuration for proxy protocols. Uses the system trust store
/// (honouring `SSL_CERT_FILE` on Unix); certificate verification is never
/// disabled unless the node explicitly set `tls_insecure` from an imported
/// `skip-cert-verify: true` field.
fn proxy_tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            let native = rustls_native_certs::load_native_certs();
            for certificate in native.certs {
                let _ = roots.add(certificate);
            }
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let mut config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("tls protocol versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            Arc::new(config)
        })
        .clone()
}

/// Verifier used only when an imported node explicitly opted out of upstream
/// certificate verification. Signature checks still run; only chain and name
/// verification are skipped, matching Clash's `skip-cert-verify` behaviour.
#[derive(Debug)]
struct SkipCertificateVerification(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for SkipCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn proxy_tls_config_insecure() -> Arc<rustls::ClientConfig> {
    static CONFIG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let mut config = rustls::ClientConfig::builder_with_provider(provider.clone())
                .with_safe_default_protocol_versions()
                .expect("tls protocol versions")
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(SkipCertificateVerification(provider)))
                .with_no_client_auth();
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            Arc::new(config)
        })
        .clone()
}

fn tls_server_name(config: &NativeProxyConfig) -> String {
    config
        .server_name
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| config.endpoint.host.clone())
}

pub(crate) async fn tls_connect_mode(
    stream: TcpStream,
    server_name: &str,
    insecure: bool,
    timeout: Duration,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, MeshError> {
    let name = rustls::pki_types::ServerName::try_from(server_name.to_owned()).map_err(|_| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "TLS server name is invalid",
        )
    })?;
    let tls_config = if insecure {
        proxy_tls_config_insecure()
    } else {
        proxy_tls_config()
    };
    let connector = tokio_rustls::TlsConnector::from(tls_config);
    match tokio::time::timeout(timeout, connector.connect(name, stream)).await {
        Ok(Ok(tls)) => Ok(tls),
        Ok(Err(error)) => Err(MeshError::with_context(
            ErrorCode::HandshakeFailed,
            format!("TLS handshake with the proxy failed: {error}"),
        )),
        Err(_) => Err(MeshError::with_context(
            ErrorCode::PlatformTimeout,
            "TLS handshake with the proxy timed out",
        )),
    }
}

/// SHA-224 hex digest of the Trojan password (56 lowercase hex characters).
pub fn trojan_password_hex(password: &str) -> String {
    hex::encode(Sha224::digest(password.as_bytes()))
}

/// Trojan request header: `hex(sha224(password))\r\n` + SOCKS5-style target
/// address + `\r\n`. The server does not reply to the header separately.
pub fn trojan_request_header(password: &str, target: &ProxyTarget) -> Result<Vec<u8>, MeshError> {
    if password.is_empty() || password.len() > MAX_PROXY_PASSWORD {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "Trojan password must be 1..=1024 bytes",
        ));
    }
    let mut header = trojan_password_hex(password).into_bytes();
    header.extend_from_slice(b"\r\n");
    if let Ok(address) = target.host.parse::<std::net::Ipv4Addr>() {
        header.push(0x01);
        header.extend_from_slice(&address.octets());
    } else if let Ok(address) = target.host.parse::<std::net::Ipv6Addr>() {
        header.push(0x04);
        header.extend_from_slice(&address.octets());
    } else {
        if target.host.len() > 255 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "Trojan target hostname is too long",
            ));
        }
        header.push(0x03);
        header.push(target.host.len() as u8);
        header.extend_from_slice(target.host.as_bytes());
    }
    header.extend_from_slice(&target.port.to_be_bytes());
    header.extend_from_slice(b"\r\n");
    Ok(header)
}

async fn connect_trojan_inner(
    config: &NativeProxyConfig,
    password: &str,
    target: &ProxyTarget,
    timeout: Duration,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, MeshError> {
    let header = trojan_request_header(password, target)?;
    let stream = connect_proxy(&config.endpoint, timeout).await?;
    let mut tls = tls_connect_mode(
        stream,
        &tls_server_name(config),
        config.tls_insecure,
        timeout,
    )
    .await?;
    tls.write_all(&header).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("writing the Trojan request failed: {error}"),
        )
    })?;
    Ok(tls)
}

/// Connect a tunnel through any supported proxy protocol. Trojan needs its
/// plaintext password from the secret store; HTTP/SOCKS credentials are the
/// usual stored pair.
pub async fn connect_tunnel_with_credentials(
    config: &NativeProxyConfig,
    credentials: Option<&ProxyCredentials>,
    trojan_password: Option<&str>,
    target: &ProxyTarget,
    timeout: Duration,
) -> Result<ProxyTunnelStream, MeshError> {
    match config.protocol {
        ProxyProtocol::HttpConnect => {
            let mut stream = connect_proxy(&config.endpoint, timeout).await?;
            http_connect_over(&mut stream, credentials, target, timeout).await?;
            Ok(Box::pin(stream))
        }
        ProxyProtocol::HttpsProxy => {
            let stream = connect_proxy(&config.endpoint, timeout).await?;
            let mut tls = tls_connect_mode(
                stream,
                &tls_server_name(config),
                config.tls_insecure,
                timeout,
            )
            .await?;
            http_connect_over(&mut tls, credentials, target, timeout).await?;
            Ok(Box::pin(tls))
        }
        ProxyProtocol::Socks5 => {
            let mut stream = connect_proxy(&config.endpoint, timeout).await?;
            socks5_greet(&mut stream, credentials).await?;
            socks5_connect(&mut stream, target).await?;
            Ok(Box::pin(stream))
        }
        ProxyProtocol::Trojan => {
            let password = trojan_password.ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "a Trojan outbound needs a password",
                )
            })?;
            let tls = connect_trojan_inner(config, password, target, timeout).await?;
            Ok(Box::pin(tls))
        }
        ProxyProtocol::AnyTls => Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "AnyTLS needs its session-aware outbound",
        )),
        ProxyProtocol::Shadowsocks => Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "native Shadowsocks is not implemented; select an evaluated core before enabling it",
        )),
    }
}

/// Connect a Trojan tunnel and return the concrete TLS stream.
pub async fn connect_trojan(
    config: &NativeProxyConfig,
    password: &str,
    target: &ProxyTarget,
    timeout: Duration,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, MeshError> {
    connect_trojan_inner(config, password, target, timeout).await
}

fn classify_http_connect_failure(
    error: &MeshError,
    credentials: Option<&ProxyCredentials>,
) -> ProxyHandshake {
    match error.code {
        ErrorCode::PermissionDenied => {
            let context = error.context.as_deref().unwrap_or("");
            if context.contains("requires authentication") {
                ProxyHandshake::AuthenticationRequired
            } else if credentials.is_some() {
                ProxyHandshake::AuthenticationFailed
            } else {
                ProxyHandshake::Rejected
            }
        }
        ErrorCode::PlatformTimeout => ProxyHandshake::Timeout,
        ErrorCode::ProtocolVersionMismatch => ProxyHandshake::Rejected,
        ErrorCode::PlatformIo
            if error
                .context
                .as_deref()
                .unwrap_or("")
                .contains("rejected CONNECT") =>
        {
            ProxyHandshake::Rejected
        }
        _ => ProxyHandshake::Rejected,
    }
}

pub async fn probe_https_proxy(
    endpoint: &ProxyEndpoint,
    server_name: Option<&str>,
    tls_insecure: bool,
    credentials: Option<&ProxyCredentials>,
    target: &ProxyTarget,
    timeout: Duration,
) -> ProxyProbe {
    let mut probe = ProxyProbe {
        protocol: ProxyProtocol::HttpsProxy,
        endpoint: endpoint.clone(),
        target: target.clone(),
        handshake: ProxyHandshake::Unreachable,
        tcp_reachable: false,
        tcp_connect_supported: false,
        udp_supported: Some(false),
        latency_ms: None,
        detail: String::new(),
        observed_at_ms: now_ms(),
    };
    let started = Instant::now();
    let stream = match connect_proxy(endpoint, timeout).await {
        Ok(stream) => {
            probe.tcp_reachable = true;
            stream
        }
        Err(error) => {
            probe.detail = error
                .context
                .unwrap_or_else(|| error.code.name().to_owned());
            return probe;
        }
    };
    let name = server_name
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(endpoint.host.as_str());
    let mut tls = match tls_connect_mode(stream, name, tls_insecure, timeout).await {
        Ok(tls) => tls,
        Err(error) => {
            probe.handshake = if error.code == ErrorCode::PlatformTimeout {
                ProxyHandshake::Timeout
            } else {
                ProxyHandshake::Rejected
            };
            probe.detail = error
                .context
                .unwrap_or_else(|| error.code.name().to_owned());
            probe.latency_ms = Some(started.elapsed().as_millis() as u64);
            return probe;
        }
    };
    match http_connect_over(&mut tls, credentials, target, timeout).await {
        Ok(()) => {
            probe.handshake = ProxyHandshake::Available;
            probe.tcp_connect_supported = true;
            probe.detail = "HTTPS proxy CONNECT accepted".to_owned();
        }
        Err(error) => {
            probe.handshake = classify_http_connect_failure(&error, credentials);
            probe.detail = error
                .context
                .unwrap_or_else(|| error.code.name().to_owned());
        }
    }
    probe.latency_ms = Some(started.elapsed().as_millis() as u64);
    probe
}

/// Probe Trojan by performing a real TLS handshake, sending a request header
/// and a minimal HTTP request, and waiting for any byte from the target. A
/// silently closed connection is reported as authentication failure/rejection.
pub async fn probe_trojan(
    endpoint: &ProxyEndpoint,
    server_name: Option<&str>,
    tls_insecure: bool,
    password: &str,
    target: &ProxyTarget,
    timeout: Duration,
) -> ProxyProbe {
    let mut probe = ProxyProbe {
        protocol: ProxyProtocol::Trojan,
        endpoint: endpoint.clone(),
        target: target.clone(),
        handshake: ProxyHandshake::Unreachable,
        tcp_reachable: false,
        tcp_connect_supported: false,
        udp_supported: Some(false),
        latency_ms: None,
        detail: String::new(),
        observed_at_ms: now_ms(),
    };
    let started = Instant::now();
    let config = NativeProxyConfig {
        protocol: ProxyProtocol::Trojan,
        endpoint: endpoint.clone(),
        secret_reference: None,
        server_name: server_name.map(str::to_owned),
        tls_insecure,
    };
    let mut tls = match connect_trojan_inner(&config, password, target, timeout).await {
        Ok(tls) => {
            probe.tcp_reachable = true;
            tls
        }
        Err(error) => {
            probe.handshake = if error.code == ErrorCode::PlatformTimeout {
                ProxyHandshake::Timeout
            } else if error.code == ErrorCode::InvalidConfiguration {
                ProxyHandshake::Unsupported
            } else if probe.tcp_reachable {
                ProxyHandshake::Rejected
            } else {
                ProxyHandshake::Unreachable
            };
            if matches!(
                error.code,
                ErrorCode::HandshakeFailed | ErrorCode::PlatformTimeout
            ) {
                probe.tcp_reachable = true;
            }
            probe.detail = error
                .context
                .unwrap_or_else(|| error.code.name().to_owned());
            probe.latency_ms = Some(started.elapsed().as_millis() as u64);
            return probe;
        }
    };
    let request = format!(
        "HEAD / HTTP/1.0\r\nHost: {}\r\nConnection: close\r\n\r\n",
        target.host
    );
    if let Err(error) = tls.write_all(request.as_bytes()).await {
        probe.handshake = ProxyHandshake::Rejected;
        probe.detail = format!("writing through Trojan failed: {error}");
        probe.latency_ms = Some(started.elapsed().as_millis() as u64);
        return probe;
    }
    let mut first = [0u8; 1];
    match tokio::time::timeout(timeout, tls.read(&mut first)).await {
        Ok(Ok(0)) => {
            probe.handshake = ProxyHandshake::AuthenticationFailed;
            probe.detail =
                "Trojan server closed the connection (wrong password or target unreachable)"
                    .to_owned();
        }
        Ok(Ok(_)) => {
            probe.handshake = ProxyHandshake::Available;
            probe.tcp_connect_supported = true;
            probe.detail = "Trojan tunnel accepted and target responded".to_owned();
        }
        Ok(Err(error))
            if error.kind() == std::io::ErrorKind::UnexpectedEof
                || error.kind() == std::io::ErrorKind::ConnectionReset =>
        {
            probe.handshake = ProxyHandshake::AuthenticationFailed;
            probe.detail =
                "Trojan server closed the connection (wrong password or target unreachable)"
                    .to_owned();
        }
        Ok(Err(error)) => {
            probe.handshake = ProxyHandshake::Rejected;
            probe.detail = format!("reading through Trojan failed: {error}");
        }
        Err(_) => {
            probe.handshake = ProxyHandshake::Timeout;
            probe.detail = "Trojan probe timed out waiting for the target".to_owned();
        }
    }
    probe.latency_ms = Some(started.elapsed().as_millis() as u64);
    probe
}

/// A SOCKS5 UDP ASSOCIATE transport. The TCP control connection is kept open
/// for the lifetime of the association; dropping this value closes both the
/// control connection and the UDP socket.
pub struct Socks5UdpClient {
    _control: TcpStream,
    socket: UdpSocket,
    timeout: Duration,
}

impl Socks5UdpClient {
    pub async fn connect(endpoint: &ProxyEndpoint, timeout: Duration) -> Result<Self, MeshError> {
        Self::connect_with_credentials(endpoint, None, timeout).await
    }

    pub async fn connect_with_credentials(
        endpoint: &ProxyEndpoint,
        credentials: Option<&ProxyCredentials>,
        timeout: Duration,
    ) -> Result<Self, MeshError> {
        let mut control = connect_proxy(endpoint, timeout).await?;
        tokio::time::timeout(timeout, socks5_greet(&mut control, credentials))
            .await
            .map_err(|_| {
                MeshError::with_context(ErrorCode::PlatformTimeout, "SOCKS5 UDP greeting timed out")
            })??;
        let (host, port) =
            tokio::time::timeout(timeout, socks5_request_bound(&mut control, 0x03, None))
                .await
                .map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::PlatformTimeout,
                        "SOCKS5 UDP ASSOCIATE timed out",
                    )
                })??;
        if port == 0 {
            return Err(MeshError::with_context(
                ErrorCode::ProtocolVersionMismatch,
                "SOCKS5 UDP ASSOCIATE returned port 0",
            ));
        }
        // An unspecified bound address means the relay is on the proxy host.
        let relay_host = match host.parse::<std::net::IpAddr>() {
            Ok(ip) if ip.is_unspecified() => endpoint.host.clone(),
            _ => host,
        };
        let relay = tokio::time::timeout(
            timeout,
            tokio::net::lookup_host((relay_host.as_str(), port)),
        )
        .await
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::PlatformTimeout,
                "resolving the SOCKS5 UDP relay timed out",
            )
        })?
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("resolving the SOCKS5 UDP relay failed: {error}"),
            )
        })?
        .next()
        .ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::ProtocolVersionMismatch,
                "SOCKS5 UDP relay address did not resolve",
            )
        })?;
        let bind = if relay.is_ipv4() {
            std::net::SocketAddr::from(([0, 0, 0, 0], 0))
        } else {
            std::net::SocketAddr::from(([0u16; 8], 0))
        };
        let socket = meshvia_connect::platform::bind_udp(bind)
            .await
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("binding the SOCKS5 UDP client failed: {error}"),
                )
            })?;
        socket.connect(relay).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("connecting the SOCKS5 UDP client failed: {error}"),
            )
        })?;
        Ok(Self {
            _control: control,
            socket,
            timeout,
        })
    }

    pub async fn send_to(&self, target: &ProxyTarget, payload: &[u8]) -> Result<usize, MeshError> {
        let datagram = encode_udp_datagram(target, payload)?;
        tokio::time::timeout(self.timeout, self.socket.send(&datagram))
            .await
            .map_err(|_| {
                MeshError::with_context(ErrorCode::PlatformTimeout, "SOCKS5 UDP send timed out")
            })?
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("SOCKS5 UDP send failed: {error}"),
                )
            })?;
        Ok(payload.len())
    }

    pub async fn recv_from(&self, buffer: &mut [u8]) -> Result<(usize, ProxyTarget), MeshError> {
        let mut datagram = vec![0u8; buffer.len().saturating_add(262)];
        let read = tokio::time::timeout(self.timeout, self.socket.recv(&mut datagram))
            .await
            .map_err(|_| {
                MeshError::with_context(ErrorCode::PlatformTimeout, "SOCKS5 UDP receive timed out")
            })?
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("SOCKS5 UDP receive failed: {error}"),
                )
            })?;
        let (target, payload) = decode_udp_datagram(&datagram[..read])?;
        if payload.len() > buffer.len() {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                "SOCKS5 UDP response exceeds the caller buffer",
            ));
        }
        buffer[..payload.len()].copy_from_slice(payload);
        Ok((payload.len(), target))
    }
}

fn encode_udp_datagram(target: &ProxyTarget, payload: &[u8]) -> Result<Vec<u8>, MeshError> {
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
            "SOCKS5 UDP datagram exceeds the protocol limit",
        ));
    }
    datagram.extend_from_slice(payload);
    Ok(datagram)
}

fn decode_udp_datagram(datagram: &[u8]) -> Result<(ProxyTarget, &[u8]), MeshError> {
    if datagram.len() < 4 || datagram[0] != 0 || datagram[1] != 0 {
        return Err(MeshError::with_context(
            ErrorCode::ProtocolVersionMismatch,
            "SOCKS5 UDP response header is invalid",
        ));
    }
    if datagram[2] != 0 {
        return Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "SOCKS5 UDP fragmentation is not supported",
        ));
    }
    let (host, offset) = match datagram[3] {
        0x01 => {
            if datagram.len() < 8 {
                return Err(MeshError::with_context(
                    ErrorCode::ProtocolVersionMismatch,
                    "SOCKS5 UDP IPv4 response is truncated",
                ));
            }
            (
                std::net::Ipv4Addr::new(datagram[4], datagram[5], datagram[6], datagram[7])
                    .to_string(),
                8,
            )
        }
        0x04 => {
            if datagram.len() < 20 {
                return Err(MeshError::with_context(
                    ErrorCode::ProtocolVersionMismatch,
                    "SOCKS5 UDP IPv6 response is truncated",
                ));
            }
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&datagram[4..20]);
            (std::net::Ipv6Addr::from(octets).to_string(), 20)
        }
        0x03 => {
            let Some(length) = datagram.get(4).copied() else {
                return Err(MeshError::with_context(
                    ErrorCode::ProtocolVersionMismatch,
                    "SOCKS5 UDP hostname length is missing",
                ));
            };
            let end = 5 + usize::from(length);
            if datagram.len() < end {
                return Err(MeshError::with_context(
                    ErrorCode::ProtocolVersionMismatch,
                    "SOCKS5 UDP hostname response is truncated",
                ));
            }
            (
                String::from_utf8(datagram[5..end].to_vec()).map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::ProtocolVersionMismatch,
                        "SOCKS5 UDP hostname is not UTF-8",
                    )
                })?,
                end,
            )
        }
        other => {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                format!("SOCKS5 UDP response address type {other:#04x}"),
            ))
        }
    };
    if datagram.len() < offset + 2 {
        return Err(MeshError::with_context(
            ErrorCode::ProtocolVersionMismatch,
            "SOCKS5 UDP response port is missing",
        ));
    }
    let port = u16::from_be_bytes([datagram[offset], datagram[offset + 1]]);
    let target = ProxyTarget::new(host, port)?;
    Ok((target, &datagram[offset + 2..]))
}

pub fn parse_proxy_endpoint(address: SocketAddr) -> ProxyEndpoint {
    ProxyEndpoint {
        host: address.ip().to_string(),
        port: address.port(),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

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

    /// A real SOCKS5 server with a UDP relay. It forwards one datagram at a
    /// time to the requested target and returns the response with a SOCKS5 UDP
    /// header. This is deliberately independent of `Socks5UdpClient` so the
    /// client is tested against a protocol peer, not against itself.
    async fn spawn_socks5_udp_proxy() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut greeting = [0u8; 2];
                    if stream.read_exact(&mut greeting).await.is_err() {
                        return;
                    }
                    let mut methods = vec![0u8; usize::from(greeting[1])];
                    if stream.read_exact(&mut methods).await.is_err() {
                        return;
                    }
                    if stream.write_all(&[5, 0]).await.is_err() {
                        return;
                    }
                    let mut header = [0u8; 4];
                    if stream.read_exact(&mut header).await.is_err() {
                        return;
                    }
                    if header[1] != 0x03 {
                        let _ = stream.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                        return;
                    }
                    // Skip the client-declared source address (IPv4 here).
                    let mut discard = [0u8; 6];
                    if stream.read_exact(&mut discard).await.is_err() {
                        return;
                    }
                    let Ok(relay) = UdpSocket::bind("127.0.0.1:0").await else {
                        let _ = stream.write_all(&[5, 1, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                        return;
                    };
                    let relay_address = relay.local_addr().unwrap();
                    let mut reply = vec![5, 0, 0, 1];
                    match relay_address.ip() {
                        std::net::IpAddr::V4(ip) => reply.extend_from_slice(&ip.octets()),
                        std::net::IpAddr::V6(ip) => reply.extend_from_slice(&ip.octets()),
                    }
                    reply.extend_from_slice(&relay_address.port().to_be_bytes());
                    if stream.write_all(&reply).await.is_err() {
                        return;
                    }
                    let mut control = [0u8; 1];
                    let relay_task = async {
                        let mut buffer = vec![0u8; 65_535];
                        loop {
                            let Ok((read, client)) = relay.recv_from(&mut buffer).await else {
                                return;
                            };
                            let Ok((target, payload)) = decode_udp_datagram(&buffer[..read]) else {
                                continue;
                            };
                            let Ok(upstream) = UdpSocket::bind("127.0.0.1:0").await else {
                                continue;
                            };
                            let Ok(target_address) =
                                tokio::net::lookup_host((target.host.as_str(), target.port))
                                    .await
                                    .ok()
                                    .and_then(|mut addresses| addresses.next())
                                    .ok_or(())
                            else {
                                continue;
                            };
                            if upstream.send_to(payload, target_address).await.is_err() {
                                continue;
                            }
                            let mut response = vec![0u8; 65_535];
                            let Ok(Ok(read)) = tokio::time::timeout(
                                Duration::from_secs(1),
                                upstream.recv(&mut response),
                            )
                            .await
                            else {
                                continue;
                            };
                            let Ok(datagram) = encode_udp_datagram(&target, &response[..read])
                            else {
                                continue;
                            };
                            let _ = relay.send_to(&datagram, client).await;
                        }
                    };
                    tokio::select! {
                        _ = stream.read(&mut control) => {}
                        _ = relay_task => {}
                    }
                });
            }
        });
        address
    }

    #[tokio::test]
    async fn socks5_udp_client_carries_real_datagrams() {
        let echo = spawn_udp_echo().await;
        let proxy = spawn_socks5_udp_proxy().await;
        let client = Socks5UdpClient::connect(&parse_proxy_endpoint(proxy), Duration::from_secs(2))
            .await
            .unwrap();
        let target = ProxyTarget::new(echo.ip().to_string(), echo.port()).unwrap();
        client
            .send_to(&target, b"through-socks5-udp")
            .await
            .unwrap();
        let mut buffer = [0u8; 2048];
        let (read, source) =
            tokio::time::timeout(Duration::from_secs(2), client.recv_from(&mut buffer))
                .await
                .expect("the SOCKS5 UDP data plane must return a response")
                .unwrap();
        assert_eq!(&buffer[..read], b"through-socks5-udp");
        assert_eq!(source, target);
    }

    async fn spawn_http_proxy(require_auth: bool) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let request = read_headers(&mut stream).await;
                    let Some(target) = parse_connect_target(&request) else {
                        let _ = stream
                            .write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n")
                            .await;
                        return;
                    };
                    if require_auth {
                        let _ = stream
                            .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\ncontent-length: 0\r\n\r\n")
                            .await;
                        return;
                    }
                    let Ok(mut upstream) = TcpStream::connect(target).await else {
                        let _ = stream
                            .write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n")
                            .await;
                        return;
                    };
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                        .await;
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
                });
            }
        });
        address
    }

    async fn read_headers(stream: &mut TcpStream) -> String {
        let mut buffer = Vec::new();
        let mut byte = [0u8; 1];
        while buffer.len() < MAX_HANDSHAKE_RESPONSE {
            if stream.read_exact(&mut byte).await.is_err() {
                break;
            }
            buffer.push(byte[0]);
            if buffer.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&buffer).into_owned()
    }

    fn parse_connect_target(request: &str) -> Option<SocketAddr> {
        let line = request.lines().next()?;
        let mut parts = line.split_whitespace();
        if parts.next()? != "CONNECT" {
            return None;
        }
        parts.next()?.parse().ok()
    }

    async fn spawn_socks5_proxy(require_auth: bool) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut greeting = [0u8; 2];
                    if stream.read_exact(&mut greeting).await.is_err() {
                        return;
                    }
                    let mut methods = vec![0u8; usize::from(greeting[1])];
                    if stream.read_exact(&mut methods).await.is_err() {
                        return;
                    }
                    if require_auth {
                        let _ = stream.write_all(&[5, 2]).await;
                        return;
                    }
                    let _ = stream.write_all(&[5, 0]).await;
                    let mut header = [0u8; 4];
                    if stream.read_exact(&mut header).await.is_err() {
                        return;
                    }
                    if header[1] == 0x03 {
                        // UDP ASSOCIATE: report success without opening a relay.
                        let _ = stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                        return;
                    }
                    if header[1] != 1 || header[3] != 1 {
                        let _ = stream.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                        return;
                    }
                    let mut address = [0u8; 4];
                    if stream.read_exact(&mut address).await.is_err() {
                        return;
                    }
                    let mut port = [0u8; 2];
                    if stream.read_exact(&mut port).await.is_err() {
                        return;
                    }
                    let target = SocketAddr::from((
                        std::net::Ipv4Addr::from(address),
                        u16::from_be_bytes(port),
                    ));
                    let Ok(mut upstream) = TcpStream::connect(target).await else {
                        let _ = stream.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                        return;
                    };
                    let _ = stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
                });
            }
        });
        address
    }

    async fn spawn_http_auth_proxy(username: &str, password: &str) -> SocketAddr {
        let expected = format!(
            "Proxy-Authorization: Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"))
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let expected = expected.clone();
                tokio::spawn(async move {
                    let request = read_headers(&mut stream).await;
                    let Some(target) = parse_connect_target(&request) else {
                        let _ = stream
                            .write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n")
                            .await;
                        return;
                    };
                    if !request
                        .lines()
                        .any(|line| line.eq_ignore_ascii_case(&expected))
                    {
                        let _ = stream
                            .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\ncontent-length: 0\r\n\r\n")
                            .await;
                        return;
                    }
                    let Ok(mut upstream) = TcpStream::connect(target).await else {
                        let _ = stream
                            .write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n")
                            .await;
                        return;
                    };
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                        .await;
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
                });
            }
        });
        address
    }

    async fn spawn_socks5_auth_proxy(username: &str, password: &str) -> SocketAddr {
        let expected_user = username.to_owned();
        let expected_password = password.to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let expected_user = expected_user.clone();
                let expected_password = expected_password.clone();
                tokio::spawn(async move {
                    let mut greeting = [0u8; 2];
                    if stream.read_exact(&mut greeting).await.is_err() {
                        return;
                    }
                    let mut methods = vec![0u8; usize::from(greeting[1])];
                    if stream.read_exact(&mut methods).await.is_err() {
                        return;
                    }
                    if stream.write_all(&[5, 2]).await.is_err() {
                        return;
                    }
                    let mut header = [0u8; 2];
                    if stream.read_exact(&mut header).await.is_err() {
                        return;
                    }
                    let mut user = vec![0u8; usize::from(header[1])];
                    if stream.read_exact(&mut user).await.is_err() {
                        return;
                    }
                    let mut length = [0u8; 1];
                    if stream.read_exact(&mut length).await.is_err() {
                        return;
                    }
                    let mut password = vec![0u8; usize::from(length[0])];
                    if stream.read_exact(&mut password).await.is_err() {
                        return;
                    }
                    if header[0] != 1
                        || user != expected_user.as_bytes()
                        || password != expected_password.as_bytes()
                    {
                        let _ = stream.write_all(&[1, 1]).await;
                        return;
                    }
                    if stream.write_all(&[1, 0]).await.is_err() {
                        return;
                    }
                    let mut request = [0u8; 4];
                    if stream.read_exact(&mut request).await.is_err() {
                        return;
                    }
                    if request[1] != 1 || request[3] != 1 {
                        let _ = stream.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                        return;
                    }
                    let mut address = [0u8; 4];
                    if stream.read_exact(&mut address).await.is_err() {
                        return;
                    }
                    let mut port = [0u8; 2];
                    if stream.read_exact(&mut port).await.is_err() {
                        return;
                    }
                    let target = SocketAddr::from((
                        std::net::Ipv4Addr::from(address),
                        u16::from_be_bytes(port),
                    ));
                    let Ok(mut upstream) = TcpStream::connect(target).await else {
                        let _ = stream.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                        return;
                    };
                    let _ = stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
                });
            }
        });
        address
    }

    fn config(protocol: ProxyProtocol, address: SocketAddr) -> NativeProxyConfig {
        NativeProxyConfig {
            protocol,
            endpoint: parse_proxy_endpoint(address),
            secret_reference: None,
            server_name: None,
            tls_insecure: false,
        }
    }

    async fn round_trip(
        config: &NativeProxyConfig,
        credentials: Option<&ProxyCredentials>,
        target: &ProxyTarget,
    ) {
        let message = b"hello through proxy";
        let mut stream =
            connect_with_credentials(config, credentials, target, Duration::from_secs(2))
                .await
                .expect("proxy connect");
        stream.write_all(message).await.unwrap();
        let mut echo = vec![0u8; message.len()];
        stream.read_exact(&mut echo).await.unwrap();
        assert_eq!(&echo, message);
    }

    #[tokio::test]
    async fn http_connect_and_socks5_are_real_protocol_paths() {
        let echo = spawn_echo().await;
        let target = ProxyTarget::new("127.0.0.1", echo.port()).unwrap();
        let http = spawn_http_proxy(false).await;
        round_trip(&config(ProxyProtocol::HttpConnect, http), None, &target).await;
        let socks = spawn_socks5_proxy(false).await;
        round_trip(&config(ProxyProtocol::Socks5, socks), None, &target).await;
    }

    #[tokio::test]
    async fn probes_report_real_handshakes() {
        let echo = spawn_echo().await;
        let target = ProxyTarget::new("127.0.0.1", echo.port()).unwrap();
        let http = spawn_http_proxy(false).await;
        let http_probe = probe(
            ProxyProtocol::HttpConnect,
            &parse_proxy_endpoint(http),
            &target,
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(http_probe.handshake, ProxyHandshake::Available);
        assert!(http_probe.tcp_connect_supported);
        assert_eq!(http_probe.udp_supported, Some(false));

        let socks = spawn_socks5_proxy(false).await;
        let socks_probe = probe(
            ProxyProtocol::Socks5,
            &parse_proxy_endpoint(socks),
            &target,
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(socks_probe.handshake, ProxyHandshake::Available);
        assert!(socks_probe.tcp_connect_supported);
        // The fake server accepts UDP ASSOCIATE but has no UDP data plane.
        // A handshake is not data-plane evidence, so the field is unknown.
        assert_eq!(socks_probe.udp_supported, None);

        let auth = spawn_http_proxy(true).await;
        let auth_probe = probe(
            ProxyProtocol::HttpConnect,
            &parse_proxy_endpoint(auth),
            &target,
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(auth_probe.handshake, ProxyHandshake::AuthenticationRequired);
        assert!(!auth_probe.is_available());
    }

    #[tokio::test]
    async fn authentication_required_is_typed_not_a_direct_fallback() {
        let echo = spawn_echo().await;
        let target = ProxyTarget::new("127.0.0.1", echo.port()).unwrap();
        let socks = spawn_socks5_proxy(true).await;
        let error = connect(
            &config(ProxyProtocol::Socks5, socks),
            &target,
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
    }

    #[tokio::test]
    async fn http_connect_carries_supplied_credentials_without_leaking_them() {
        let echo = spawn_echo().await;
        let target = ProxyTarget::new("127.0.0.1", echo.port()).unwrap();
        let proxy = spawn_http_auth_proxy("static-user", "s3cret-value").await;
        let config = config(ProxyProtocol::HttpConnect, proxy);
        let credentials = ProxyCredentials::new("static-user", "s3cret-value").unwrap();
        round_trip(&config, Some(&credentials), &target).await;

        let probe = probe_with_credentials(
            ProxyProtocol::HttpConnect,
            &config.endpoint,
            Some(&credentials),
            &target,
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(probe.handshake, ProxyHandshake::Available);
        assert!(!format!("{probe:?}").contains("s3cret-value"));
        assert!(!format!("{credentials:?}").contains("s3cret-value"));
    }

    #[tokio::test]
    async fn wrong_http_credentials_are_authentication_failed_not_direct() {
        let echo = spawn_echo().await;
        let target = ProxyTarget::new("127.0.0.1", echo.port()).unwrap();
        let proxy = spawn_http_auth_proxy("static-user", "right").await;
        let config = config(ProxyProtocol::HttpConnect, proxy);
        let wrong = ProxyCredentials::new("static-user", "wrong").unwrap();
        let error =
            connect_with_credentials(&config, Some(&wrong), &target, Duration::from_secs(1))
                .await
                .unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert!(!error
            .context
            .as_deref()
            .unwrap_or_default()
            .contains("wrong"));
        let probe = probe_with_credentials(
            ProxyProtocol::HttpConnect,
            &config.endpoint,
            Some(&wrong),
            &target,
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(probe.handshake, ProxyHandshake::AuthenticationFailed);
    }

    #[tokio::test]
    async fn socks5_carries_supplied_credentials_and_rejects_wrong_ones() {
        let echo = spawn_echo().await;
        let target = ProxyTarget::new("127.0.0.1", echo.port()).unwrap();
        let proxy = spawn_socks5_auth_proxy("static-user", "s3cret-value").await;
        let config = config(ProxyProtocol::Socks5, proxy);
        let good = ProxyCredentials::new("static-user", "s3cret-value").unwrap();
        round_trip(&config, Some(&good), &target).await;

        let no_credentials = probe(
            ProxyProtocol::Socks5,
            &config.endpoint,
            &target,
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(
            no_credentials.handshake,
            ProxyHandshake::AuthenticationRequired
        );

        let wrong = ProxyCredentials::new("static-user", "nope").unwrap();
        let error =
            connect_with_credentials(&config, Some(&wrong), &target, Duration::from_secs(1))
                .await
                .unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        let probe = probe_with_credentials(
            ProxyProtocol::Socks5,
            &config.endpoint,
            Some(&wrong),
            &target,
            Duration::from_secs(1),
        )
        .await;
        assert_eq!(probe.handshake, ProxyHandshake::AuthenticationFailed);
    }

    #[test]
    fn proxy_credentials_round_trip_only_through_the_secret_string() {
        let credentials = ProxyCredentials::new("user", "p:a:ss").unwrap();
        let secret = credentials.to_secret();
        assert!(secret.contains("p:a:ss"));
        let restored = ProxyCredentials::from_secret(&secret).unwrap();
        assert_eq!(restored.username, "user");
        assert_eq!(restored.password(), "p:a:ss");
        assert!(ProxyCredentials::from_secret("not-json").is_err());
        assert!(ProxyCredentials::from_secret("").is_err());
        assert!(ProxyCredentials::new("user:name", "pw").is_err());
        assert!(ProxyCredentials::new("", "pw").is_err());
        assert!(ProxyCredentials::new("user", "bad\npassword").is_err());
    }

    #[tokio::test]
    async fn shadowsocks_is_explicitly_unsupported_until_the_adr_selects_a_core() {
        let echo = spawn_echo().await;
        let target = ProxyTarget::new("127.0.0.1", echo.port()).unwrap();
        let error = connect(
            &NativeProxyConfig {
                protocol: ProxyProtocol::Shadowsocks,
                endpoint: ProxyEndpoint {
                    host: "127.0.0.1".to_owned(),
                    port: 9,
                },
                secret_reference: Some("secret://test".to_owned()),
                server_name: None,
                tls_insecure: false,
            },
            &target,
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::PlatformUnsupported);
    }

    #[tokio::test]
    async fn discovery_only_probes_loopback_listeners() {
        let echo = spawn_echo().await;
        let target = ProxyTarget::new("127.0.0.1", echo.port()).unwrap();
        let socks = spawn_socks5_proxy(false).await;
        let listener = crate::snapshot::ProxyListener {
            pid: 1,
            process: "test".to_owned(),
            address: socks,
            loopback: true,
        };
        let probes = verify_local_candidates(&[listener], &target, Duration::from_secs(1)).await;
        assert!(probes
            .iter()
            .any(|probe| probe.protocol == ProxyProtocol::Socks5 && probe.is_available()));
    }
}
