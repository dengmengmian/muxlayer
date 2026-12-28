//! Transparent proxy flow ingress shared by the macOS Network Extension
//! bridge and the unified gateway policy engine.
//!
//! The platform extension authenticates to the local bridge and forwards
//! per-flow metadata plus the flow payload. This module defines the wire
//! contract, validates it, and carries TCP/UDP flows through the exact same
//! router, outbound connectors and connection tracker as the explicit and
//! system-proxy ingresses. It never opens a second rule engine and never
//! falls back to direct egress when the evaluated policy names an unavailable
//! outbound.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use meshvia_types::{ErrorCode, MeshError};

use crate::connections::{
    ConnectionFailure, ConnectionHandle, ConnectionMeta, ConnectionProtocol, ConnectionStatus,
    ConnectionTracker, FailureCategory, IngressTag, OutboundRef, RuleRef,
};
use crate::dns_ingress::{
    answer_dns_query, attribute_target, dns_error_reply, evidence_name, AttributedTarget,
    AttributionOutcome, DnsIngressContext,
};
use crate::dns_wire::MAX_DNS_MESSAGE;
use crate::inbound::{
    classify_connect_failure, finish_relay, record_connect_failure, record_route_failure,
    relay_counted, IngressRouter, OutboundUdp, RateController, RouteDecision, RouteFailure,
    RouteFailureKind,
};
use crate::proxy::ProxyTarget;

pub const TRANSPARENT_PROTOCOL_VERSION: u16 = 1;
/// Upper bound for one JSON control line (evaluate request/reply).
pub const MAX_CONTROL_LINE: usize = 16 * 1024;
pub const MAX_FLOW_ID_LEN: usize = 128;
const MAX_IDENTITY_TEXT: usize = 512;
const MAX_UDP_TARGETS_PER_FLOW: usize = 256;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const UDP_IDLE: Duration = Duration::from_secs(120);
/// Idle window for intercepted DNS UDP flows. The extension normally closes
/// the IPC connection as soon as the app closes its socket; a shorter idle
/// bound limits stale sessions when the close signal is delayed.
const DNS_UDP_IDLE: Duration = Duration::from_secs(20);
/// Process-wide in-flight transparent flow budget (TCP + UDP, including
/// unmanaged traffic and DNS ingress). The per-app connection limits only
/// apply to configured policies; this bound keeps descriptors/sessions from
/// growing without limit under bursts of short-lived flows.
pub const MAX_TRANSPARENT_FLOWS: usize = 512;
const DATAGRAM_MAX_PAYLOAD: usize = 65_507;
const DATAGRAM_HEADER_LEN: usize = 1 + 16 + 2;
const MAX_DATAGRAM_BODY: usize = DATAGRAM_HEADER_LEN + DATAGRAM_MAX_PAYLOAD;
const UNIDENTIFIED_SOURCE: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0);

/// Which platform ingress delivered a transparent flow. Policy, DNS, outbound
/// and accounting stay identical; only the observed ingress and protocol
/// labels differ so Connections never misattributes TUN packets as
/// transparent-proxy flows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransparentIngress {
    Transparent,
    Tun,
}

impl TransparentIngress {
    fn protocol_tcp(self) -> ConnectionProtocol {
        match self {
            Self::Transparent => ConnectionProtocol::TransparentTcp,
            Self::Tun => ConnectionProtocol::TunTcp,
        }
    }

    fn protocol_udp(self) -> ConnectionProtocol {
        match self {
            Self::Transparent => ConnectionProtocol::TransparentUdp,
            Self::Tun => ConnectionProtocol::TunUdp,
        }
    }

    fn tag(self, selection: &TransparentSelection) -> IngressTag {
        match self {
            Self::Transparent => ingress_tag(selection),
            Self::Tun => IngressTag::tun(),
        }
    }
}

// ── wire types ──────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransparentTransport {
    Tcp,
    Udp,
}

/// Source application evidence reported by the platform extension for one
/// flow. Every field is treated as untrusted input and bounded; policy keys
/// are derived from the kernel-attested executable path, never from the
/// display name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceIdentityEvidence {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_start_time_us: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_identifier: Option<String>,
    /// Raw `audit_token_t` (32 bytes) as lowercase hex, when the platform
    /// extension provided it. The bridge re-resolves it through the kernel
    /// security API before deriving identity keys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_token: Option<String>,
}

impl SourceIdentityEvidence {
    pub fn validate(&self) -> Result<(), MeshError> {
        fn check_text(field: &str, value: &Option<String>, max: usize) -> Result<(), MeshError> {
            if let Some(value) = value {
                if value.is_empty() || value.len() > max || value.chars().any(|c| c.is_control()) {
                    return Err(invalid(format!("identity field {field} is invalid")));
                }
            }
            Ok(())
        }
        check_text("signing_identifier", &self.signing_identifier, 253)?;
        check_text("bundle_id", &self.bundle_id, 253)?;
        check_text("team_id", &self.team_id, 64)?;
        check_text("process_name", &self.process_name, 128)?;
        check_text("unique_identifier", &self.unique_identifier, 128)?;
        check_text("audit_token", &self.audit_token, 64)?;
        if let Some(path) = &self.executable_path {
            if path.is_empty()
                || path.len() > MAX_IDENTITY_TEXT
                || path.chars().any(|c| c.is_control())
                || !path.starts_with('/')
                || path.contains("..")
            {
                return Err(invalid("identity field executable_path is invalid"));
            }
        }
        if self.pid == Some(0) {
            return Err(invalid("identity pid must be non-zero"));
        }
        if let Some(token) = &self.audit_token {
            if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(invalid("audit_token must be 64 hex characters"));
            }
        }
        Ok(())
    }
}

/// One flow request sent by the extension over an authenticated data
/// connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransparentFlowMeta {
    pub protocol_version: u16,
    pub flow_id: String,
    pub transport: TransparentTransport,
    pub remote_host: String,
    pub remote_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_hostname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_port: Option<u16>,
    #[serde(default)]
    pub identity: SourceIdentityEvidence,
}

impl TransparentFlowMeta {
    pub fn validate(&self) -> Result<(), MeshError> {
        if self.protocol_version != TRANSPARENT_PROTOCOL_VERSION {
            return Err(invalid("unsupported transparent protocol version"));
        }
        if self.flow_id.is_empty()
            || self.flow_id.len() > MAX_FLOW_ID_LEN
            || !self.flow_id.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
            })
        {
            return Err(invalid("flow_id is invalid"));
        }
        let host = self.remote_host.trim();
        if host.is_empty()
            || host.len() > 253
            || host
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '/')
            || self.remote_port == 0
        {
            return Err(invalid("remote endpoint is invalid"));
        }
        if let Some(name) = &self.remote_hostname {
            if name.is_empty()
                || name.len() > 253
                || name
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace() || c == '/' || c == ':')
                || name.contains("..")
            {
                return Err(invalid("remote_hostname is invalid"));
            }
        }
        if let Some(address) = &self.local_address {
            if address.is_empty()
                || address.len() > 64
                || address.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return Err(invalid("local_address is invalid"));
            }
        }
        self.identity.validate()
    }

    /// Target used for policy matching and outbound dialing. The endpoint host
    /// is authoritative: when the kernel reports a numeric endpoint, the
    /// optional `remote_hostname` can be a reverse/cache hint for that IP (a
    /// last-resolved domain) and must not be treated as the requested host.
    /// Domain intent for numeric endpoints comes from the controlled DNS
    /// ingress (Fake-IP or bounded evidence), never from that cache hint.
    pub fn target(&self) -> Result<ProxyTarget, MeshError> {
        let host = self.remote_host.trim();
        let host = host
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
            .unwrap_or(host);
        ProxyTarget::new(host, self.remote_port)
    }
}

/// Ordered, display-safe application identity resolved by the control plane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransparentIdentity {
    /// Policy keys from most specific to least (`bundle:...`, `path:...`).
    pub app_keys: Vec<String>,
    /// Process names used only by PROCESS-NAME rules.
    pub process_names: Vec<String>,
    /// Display label of the owning application.
    pub app_label: Option<String>,
    /// Kernel-reported process id of the flow source (display only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_pid: Option<u32>,
    /// Kernel-attested executable path of the flow source (display only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable_path: Option<String>,
}

impl TransparentIdentity {
    pub fn sanitized(mut self) -> Self {
        self.app_keys.truncate(8);
        self.app_keys.retain(|key| {
            !key.is_empty() && key.len() <= MAX_IDENTITY_TEXT && !key.chars().any(char::is_control)
        });
        self.process_names.truncate(4);
        self.process_names.retain(|name| {
            !name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
        });
        self.app_label = self.app_label.filter(|label| {
            !label.is_empty()
                && label.chars().count() <= 128
                && !label.chars().any(char::is_control)
        });
        self.process_pid = self.process_pid.filter(|pid| *pid != 0);
        self.executable_path = self.executable_path.filter(|path| {
            !path.is_empty()
                && path.len() <= MAX_IDENTITY_TEXT
                && path.starts_with('/')
                && !path.contains("..")
                && !path
                    .chars()
                    .any(|character| character.is_control() || character == '\0')
        });
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransparentDecisionKind {
    /// The gateway carries the flow and returns/accepts payload data.
    Tunnel,
    /// The flow was not claimed by the gateway; a transparent provider lets
    /// the system networking stack handle it directly.
    PassThrough,
    /// Policy rejected the flow. The provider must terminate it; a
    /// transparent provider returning NO would let it pass instead.
    Reject,
    /// The flow cannot be carried safely (unavailable outbound, unsupported
    /// transport, gateway down). The provider must terminate it.
    FailClosed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransparentDecision {
    pub kind: TransparentDecisionKind,
    /// True when an explicit application policy matched the identity.
    pub managed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_policy_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_policy_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbound_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbound_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbound_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl TransparentDecision {
    fn unmanaged(kind: TransparentDecisionKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            managed: false,
            app_policy_id: None,
            app_key: None,
            app_policy_label: None,
            rule_id: None,
            rule_label: None,
            outbound_id: None,
            outbound_label: None,
            outbound_kind: None,
            detail: Some(detail.into()),
        }
    }
}

/// First reply on a data connection, followed by raw TCP bytes or framed UDP
/// datagrams only when `ok` is true and `decision == tunnel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransparentFlowReply {
    pub ok: bool,
    pub decision: TransparentDecisionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<u64>,
    #[serde(default)]
    pub managed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_policy_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbound_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Selection of the router, policy metadata and accounting context for one
/// transparent flow. Built by the runtime from the running generation.
#[derive(Clone)]
pub(crate) struct TransparentSelection {
    pub router: Arc<dyn IngressRouter>,
    pub managed: bool,
    pub app_policy_id: Option<String>,
    pub app_key: Option<String>,
    pub label: Option<String>,
    pub rate: Option<Arc<RateController>>,
    pub max_connections: Option<u32>,
    pub active_counter: Arc<AtomicU64>,
    pub accepted_counter: Option<Arc<AtomicU64>>,
    pub global_active_counter: Arc<AtomicU64>,
    pub global_max_connections: u32,
    pub dns: Option<DnsIngressContext>,
}

// ── JSON line and datagram framing ──────────────────────────────

pub async fn write_json_line<W>(writer: &mut W, value: &impl Serialize) -> Result<(), MeshError>
where
    W: AsyncWrite + Unpin + ?Sized,
{
    let mut encoded = serde_json::to_vec(value).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InternalError,
            format!("encoding transparent reply failed: {error}"),
        )
    })?;
    encoded.push(b'\n');
    writer.write_all(&encoded).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("writing transparent reply failed: {error}"),
        )
    })?;
    writer.flush().await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("flushing transparent reply failed: {error}"),
        )
    })
}

/// Reads one newline-terminated JSON line bounded by [`MAX_CONTROL_LINE`].
/// Clean EOF before any byte returns `Ok(None)`; a partial or oversized line
/// is an error.
pub async fn read_json_line<R>(reader: &mut R) -> Result<Option<Vec<u8>>, MeshError>
where
    R: AsyncRead + Unpin + ?Sized,
{
    let mut buffer = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        let read = reader.read(&mut byte).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading transparent request failed: {error}"),
            )
        })?;
        if read == 0 {
            if buffer.is_empty() {
                return Ok(None);
            }
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                "transparent request ended before a newline",
            ));
        }
        if buffer.len() >= MAX_CONTROL_LINE {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                "transparent control line exceeded the limit",
            ));
        }
        if byte[0] == b'\n' {
            return Ok(Some(buffer));
        }
        if byte[0] != b'\r' {
            buffer.push(byte[0]);
        }
    }
}

/// Encodes one UDP datagram frame with its 4-byte big-endian length prefix.
/// The body is `family (4|6) | address | port (be16) | payload`.
pub fn encode_datagram_frame(target: &ProxyTarget, payload: &[u8]) -> Result<Vec<u8>, MeshError> {
    if payload.len() > DATAGRAM_MAX_PAYLOAD {
        return Err(MeshError::with_context(
            ErrorCode::FrameTooLarge,
            "UDP payload exceeds the datagram limit",
        ));
    }
    let address: IpAddr = target.host.parse().map_err(|_| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "transparent UDP datagram needs an IP address target",
        )
    })?;
    let mut body = Vec::with_capacity(DATAGRAM_HEADER_LEN + payload.len());
    match address {
        IpAddr::V4(ip) => {
            body.push(4);
            body.extend_from_slice(&ip.octets());
        }
        IpAddr::V6(ip) => {
            body.push(6);
            body.extend_from_slice(&ip.octets());
        }
    }
    body.extend_from_slice(&target.port.to_be_bytes());
    body.extend_from_slice(payload);
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

/// Decodes a datagram body (without the 4-byte length prefix).
pub fn decode_datagram_frame(body: &[u8]) -> Result<(ProxyTarget, Vec<u8>), MeshError> {
    if body.len() > MAX_DATAGRAM_BODY {
        return Err(MeshError::with_context(
            ErrorCode::FrameTooLarge,
            "UDP datagram frame exceeds the limit",
        ));
    }
    let Some((&family, rest)) = body.split_first() else {
        return Err(invalid("UDP datagram frame is empty"));
    };
    let (address, rest): (IpAddr, &[u8]) = match family {
        4 => {
            if rest.len() < 4 + 2 {
                return Err(invalid("UDP datagram frame is truncated"));
            }
            let mut octets = [0u8; 4];
            octets.copy_from_slice(&rest[..4]);
            (IpAddr::from(octets), &rest[4..])
        }
        6 => {
            if rest.len() < 16 + 2 {
                return Err(invalid("UDP datagram frame is truncated"));
            }
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&rest[..16]);
            (IpAddr::from(octets), &rest[16..])
        }
        _ => return Err(invalid("UDP datagram frame has an unsupported family")),
    };
    let port = u16::from_be_bytes([rest[0], rest[1]]);
    if port == 0 {
        return Err(invalid("UDP datagram frame has a zero port"));
    }
    Ok((
        ProxyTarget::new(address.to_string(), port)?,
        rest[2..].to_vec(),
    ))
}

/// Control frame that tells the extension the UDP session cannot continue.
/// It is an ordinary length-prefixed frame whose family byte is 0.
pub fn encode_udp_error_frame(message: &str) -> Vec<u8> {
    let payload = message.as_bytes();
    let mut body = Vec::with_capacity(2 + payload.len());
    body.push(0);
    body.push(1);
    body.extend_from_slice(payload);
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    frame
}

fn invalid(message: impl AsRef<str>) -> MeshError {
    MeshError::with_context(ErrorCode::InvalidConfiguration, message)
}

// ── policy evaluation ───────────────────────────────────────────

fn is_private_destination(target: &ProxyTarget) -> bool {
    let host = target
        .host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(&target.host);
    let Ok(address) = host.parse::<IpAddr>() else {
        return false;
    };
    match address {
        IpAddr::V4(v4) => private_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4() {
                if v6.to_ipv4_mapped().is_some() {
                    return private_v4(v4);
                }
            }
            let segments = v6.segments();
            v6.is_multicast()
                || (segments[0] & 0xffc0) == 0xfe80
                || (segments[0] & 0xffc0) == 0xfec0
                || (segments[0] & 0xfe00) == 0xfc00
        }
    }
}

fn private_v4(v4: Ipv4Addr) -> bool {
    let octets = v4.octets();
    // Loopback stays policy-evaluated: local proxy clients may explicitly
    // route to a loopback service, and the transparent extension never sees
    // loopback traffic anyway. LAN / link-local / tailnet ranges bypass
    // proxy-capable defaults just like TUN's OS-level bypass routes.
    v4.is_private()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_multicast()
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
}

pub(crate) async fn evaluate(
    selection: Option<TransparentSelection>,
    target: &ProxyTarget,
    identity: &TransparentIdentity,
) -> TransparentDecision {
    let Some(selection) = selection else {
        return TransparentDecision::unmanaged(
            TransparentDecisionKind::FailClosed,
            "gateway_unavailable",
        );
    };
    if !selection.managed && is_private_destination(target) && target.port != 53 {
        if let Some(direct) = selection.router.private_direct_route(
            target,
            &identity.process_names,
            &identity.executable_path.iter().cloned().collect::<Vec<_>>(),
        ) {
            let mut result =
                decision_from_route(&selection, TransparentDecisionKind::PassThrough, direct);
            result.detail = Some("private_direct".to_owned());
            return result;
        }
    }
    match selection
        .router
        .route_with_process(
            target,
            &identity.process_names,
            &identity.executable_path.iter().cloned().collect::<Vec<_>>(),
        )
        .await
    {
        Ok(decision) => {
            let is_dns = target.port == 53;
            let dns_ingress = is_dns
                && selection
                    .dns
                    .as_ref()
                    .is_some_and(|context| context.config().ingress_enabled);
            let direct = decision.outbound.kind == "direct";
            let fake_target = target
                .host
                .parse::<IpAddr>()
                .is_ok_and(crate::domain::FakeIpPool::is_fake_ip);
            let kind = if dns_ingress {
                TransparentDecisionKind::Tunnel
            } else if is_dns || (!selection.managed && direct && !fake_target) {
                TransparentDecisionKind::PassThrough
            } else {
                TransparentDecisionKind::Tunnel
            };
            let mut result = decision_from_route(&selection, kind, decision);
            if is_dns {
                // Without the ingress, ordinary DNS stays on the system
                // resolver; with it, the flow is tunnelled and answered by the
                // gateway's DNS policy. A block policy still rejects above.
                result.detail = Some(if dns_ingress {
                    "dns_ingress".to_owned()
                } else {
                    "dns_system_resolver".to_owned()
                });
            }
            result
        }
        Err(failure) => verdict_from_failure(&selection, failure),
    }
}

fn apply_attribution_to_handle(handle: &ConnectionHandle, attributed: &AttributedTarget) {
    handle.set_domain_evidence(
        attributed.domain.as_deref(),
        attributed.evidence.map(evidence_name),
        attributed.dns_path.as_deref(),
    );
}

fn merged_resolved(attributed: &AttributedTarget, decision_ips: &[IpAddr]) -> Vec<IpAddr> {
    let mut merged = attributed.resolved_ips.clone();
    for address in decision_ips {
        if !merged.contains(address) {
            merged.push(*address);
        }
    }
    merged
}

fn socket_hint(target: &ProxyTarget) -> Option<SocketAddr> {
    let host = target
        .host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(&target.host);
    host.parse::<IpAddr>()
        .ok()
        .map(|address| SocketAddr::new(address, target.port))
}

/// Upstream hint for DNS ingress. Native TUN temporarily points system DNS
/// at MuxLayer's virtual resolver address; using that destination as the
/// upstream hint would loop DNS back through the TUN/helper path and time out.
/// Drop the hint for those virtual endpoints so the DNS policy resolves the
/// real upstream from the system resolver snapshot instead.
fn dns_ingress_upstream_hint(target: &ProxyTarget) -> Option<SocketAddr> {
    let hint = socket_hint(target)?;
    let virtual_tun_dns = match hint.ip() {
        IpAddr::V4(address) => address == Ipv4Addr::new(172, 19, 0, 2),
        IpAddr::V6(address) => address == Ipv6Addr::new(0xfdfe, 0xdcba, 0x9876, 0, 0, 0, 0, 2),
    };
    (!virtual_tun_dns).then_some(hint)
}

fn attribution_failure_reply(
    selection: &TransparentSelection,
    handle: &ConnectionHandle,
    detail: &'static str,
) -> TransparentFlowReply {
    handle.finish_failed(
        ConnectionStatus::Failed,
        ConnectionFailure::new(
            FailureCategory::DnsFailure,
            Some(ErrorCode::DnsResolutionFailed.name().to_owned()),
            Some(detail.to_owned()),
        ),
    );
    TransparentFlowReply {
        ok: false,
        decision: TransparentDecisionKind::FailClosed,
        connection_id: Some(handle.id()),
        managed: selection.managed,
        app_policy_id: selection.app_policy_id.clone(),
        app_key: selection.app_key.clone(),
        rule_id: None,
        outbound_label: None,
        error: Some(detail.to_owned()),
        detail: Some(detail.to_owned()),
    }
}

fn decision_from_route(
    selection: &TransparentSelection,
    kind: TransparentDecisionKind,
    decision: RouteDecision,
) -> TransparentDecision {
    TransparentDecision {
        kind,
        managed: selection.managed,
        app_policy_id: selection.app_policy_id.clone(),
        app_key: selection.app_key.clone(),
        app_policy_label: selection.label.clone(),
        rule_id: Some(decision.rule.id),
        rule_label: Some(decision.rule.label),
        outbound_id: Some(decision.outbound.id),
        outbound_label: Some(decision.outbound.label),
        outbound_kind: Some(decision.outbound.kind),
        detail: None,
    }
}

fn failure_code(failure: &RouteFailure) -> &'static str {
    match failure.kind {
        RouteFailureKind::RuleRejected => "rule_rejected",
        RouteFailureKind::DnsFailure => "dns_failure",
        RouteFailureKind::OutboundUnavailable => "outbound_unavailable",
        RouteFailureKind::Unsupported => "unsupported",
    }
}

fn verdict_from_failure(
    selection: &TransparentSelection,
    failure: RouteFailure,
) -> TransparentDecision {
    let kind = if failure.kind == RouteFailureKind::RuleRejected {
        TransparentDecisionKind::Reject
    } else {
        TransparentDecisionKind::FailClosed
    };
    TransparentDecision {
        kind,
        managed: selection.managed,
        app_policy_id: selection.app_policy_id.clone(),
        app_key: selection.app_key.clone(),
        app_policy_label: selection.label.clone(),
        rule_id: failure.rule.as_ref().map(|rule| rule.id.clone()),
        rule_label: failure.rule.as_ref().map(|rule| rule.label.clone()),
        outbound_id: failure
            .outbound
            .as_ref()
            .map(|outbound| outbound.id.clone()),
        outbound_label: failure
            .outbound
            .as_ref()
            .map(|outbound| outbound.label.clone()),
        outbound_kind: failure
            .outbound
            .as_ref()
            .map(|outbound| outbound.kind.clone()),
        detail: Some(failure_code(&failure).to_owned()),
    }
}

fn reject_message(failure: &RouteFailure) -> String {
    match &failure.rule {
        Some(rule) => format!("被安全规则阻止 (blocked by rule: {})", rule.label),
        None => "被安全规则阻止 (blocked by rule)".to_owned(),
    }
}

// ── connection limits ───────────────────────────────────────────

struct ActiveFlowGuard {
    counter: Arc<AtomicU64>,
}

impl ActiveFlowGuard {
    fn try_acquire(counter: Arc<AtomicU64>, limit: Option<u32>) -> Option<Self> {
        if let Some(limit) = limit {
            let limit = u64::from(limit);
            if counter
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
                    (current < limit).then_some(current + 1)
                })
                .is_err()
            {
                return None;
            }
        } else {
            counter.fetch_add(1, Ordering::SeqCst);
        }
        Some(Self { counter })
    }
}

impl Drop for ActiveFlowGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

fn ingress_tag(selection: &TransparentSelection) -> IngressTag {
    IngressTag::transparent(
        selection.app_policy_id.as_deref(),
        selection.app_key.as_deref(),
        selection.label.as_deref(),
    )
}

fn display_name(identity: &TransparentIdentity) -> Option<&str> {
    identity
        .app_label
        .as_deref()
        .or_else(|| identity.app_keys.first().map(String::as_str))
}

fn apply_identity_to_handle(handle: &ConnectionHandle, identity: &TransparentIdentity) {
    if let Some(name) = display_name(identity) {
        handle.set_app_name(name);
    }
    handle.set_process_identity(
        identity.process_names.first().map(String::as_str),
        identity.process_pid,
        identity.executable_path.as_deref(),
    );
}

fn fail_reply(
    decision: TransparentDecisionKind,
    selection: Option<&TransparentSelection>,
    error: impl Into<String>,
    detail: Option<String>,
) -> TransparentFlowReply {
    TransparentFlowReply {
        ok: false,
        decision,
        connection_id: None,
        managed: selection.is_some_and(|selection| selection.managed),
        app_policy_id: selection.and_then(|selection| selection.app_policy_id.clone()),
        app_key: selection.and_then(|selection| selection.app_key.clone()),
        rule_id: None,
        outbound_label: None,
        error: Some(error.into()),
        detail,
    }
}

/// Writes a terminal JSON reply and shuts the stream's write side down. The
/// caller must then close the flow on the extension side.
async fn send_terminal_reply<S>(
    stream: &mut S,
    reply: &TransparentFlowReply,
) -> Result<(), MeshError>
where
    S: AsyncWrite + Unpin + ?Sized,
{
    if !reply.ok {
        eprintln!(
            "[transparent] terminal flow failure: decision={:?} detail={:?} error={:?} rule={:?} outbound={:?}",
            reply.decision, reply.detail, reply.error, reply.rule_id, reply.outbound_label
        );
    }
    write_json_line(stream, reply).await?;
    let _ = stream.shutdown().await;
    Ok(())
}

// ── TCP data plane ──────────────────────────────────────────────

pub(crate) async fn serve_tcp<S>(
    stream: S,
    target: ProxyTarget,
    identity: TransparentIdentity,
    selection: Option<TransparentSelection>,
    tracker: Arc<ConnectionTracker>,
) -> Result<(), MeshError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    serve_tcp_with_ingress(
        stream,
        target,
        identity,
        selection,
        tracker,
        TransparentIngress::Transparent,
        UNIDENTIFIED_SOURCE,
    )
    .await
}

pub(crate) async fn serve_tcp_with_ingress<S>(
    mut stream: S,
    target: ProxyTarget,
    identity: TransparentIdentity,
    selection: Option<TransparentSelection>,
    tracker: Arc<ConnectionTracker>,
    ingress: TransparentIngress,
    origin: SocketAddr,
) -> Result<(), MeshError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let Some(selection) = selection else {
        let reply = fail_reply(
            TransparentDecisionKind::FailClosed,
            None,
            "gateway_unavailable",
            Some("gateway_unavailable".to_owned()),
        );
        return send_terminal_reply(&mut stream, &reply).await;
    };
    if let Some(accepted) = selection.accepted_counter.as_ref() {
        accepted.fetch_add(1, Ordering::SeqCst);
    }
    let Some(_guard) =
        ActiveFlowGuard::try_acquire(selection.active_counter.clone(), selection.max_connections)
    else {
        let reply = fail_reply(
            TransparentDecisionKind::FailClosed,
            Some(&selection),
            "max_connections_reached",
            Some("max_connections".to_owned()),
        );
        return send_terminal_reply(&mut stream, &reply).await;
    };
    let Some(_global_guard) = ActiveFlowGuard::try_acquire(
        selection.global_active_counter.clone(),
        Some(selection.global_max_connections),
    ) else {
        let reply = fail_reply(
            TransparentDecisionKind::FailClosed,
            Some(&selection),
            "max_connections_reached",
            Some("max_connections".to_owned()),
        );
        return send_terminal_reply(&mut stream, &reply).await;
    };

    let dns_enabled = selection
        .dns
        .as_ref()
        .is_some_and(|context| context.config().ingress_enabled);
    if target.port == 53 && dns_enabled {
        return serve_dns_tcp_flow(
            stream, target, identity, selection, tracker, ingress, origin,
        )
        .await;
    }

    let attributed = match selection.dns.as_ref() {
        Some(context) => {
            attribute_target(context, &selection.router, &target, &identity, ingress).await
        }
        None => AttributionOutcome::Target(AttributedTarget {
            target: target.clone(),
            domain: None,
            evidence: None,
            resolved_ips: Vec::new(),
            dns_path: None,
        }),
    };
    let attributed = match attributed {
        AttributionOutcome::Target(value) => value,
        AttributionOutcome::FailClosed { detail } => {
            let handle = tracker.begin_with_ingress(
                ConnectionMeta {
                    protocol: ingress.protocol_tcp(),
                    target: target.clone(),
                    source: origin,
                },
                ingress.tag(&selection),
            );
            apply_identity_to_handle(&handle, &identity);
            let reply = attribution_failure_reply(&selection, &handle, detail);
            return send_terminal_reply(&mut stream, &reply).await;
        }
    };
    let target = attributed.target.clone();

    let handle = tracker.begin_with_ingress(
        ConnectionMeta {
            protocol: ingress.protocol_tcp(),
            target: target.clone(),
            source: origin,
        },
        ingress.tag(&selection),
    );
    let _connection_guard = TcpConnectionGuard {
        handle: handle.clone(),
    };
    apply_identity_to_handle(&handle, &identity);
    apply_attribution_to_handle(&handle, &attributed);

    let cancel = handle.cancel_token();
    let process_paths: Vec<String> = identity.executable_path.clone().into_iter().collect();
    let routed = tokio::select! {
        _ = cancel.cancelled() => None,
        routed = async {
            if !selection.managed && is_private_destination(&target) {
                if let Some(direct) = selection.router.private_direct_route(&target,&identity.process_names,&process_paths) {
                    return Ok(direct);
                }
            }
            selection
                .router
                .route_with_process(&target, &identity.process_names, &process_paths)
                .await
        } => Some(routed),
    };
    let decision = match routed {
        None => {
            handle.finish_closed(Some("已由用户断开".to_owned()));
            return Ok(());
        }
        Some(Err(failure)) => {
            let verdict = verdict_from_failure(&selection, failure.clone());
            let status = if verdict.kind == TransparentDecisionKind::Reject {
                ConnectionStatus::Rejected
            } else {
                ConnectionStatus::Failed
            };
            record_route_failure(&handle, &failure, status);
            let reply = TransparentFlowReply {
                ok: false,
                decision: verdict.kind,
                connection_id: Some(handle.id()),
                managed: verdict.managed,
                app_policy_id: verdict.app_policy_id,
                app_key: verdict.app_key,
                rule_id: verdict.rule_id,
                outbound_label: verdict.outbound_label,
                error: Some(if verdict.kind == TransparentDecisionKind::Reject {
                    reject_message(&failure)
                } else {
                    verdict
                        .detail
                        .clone()
                        .unwrap_or_else(|| "fail_closed".to_owned())
                }),
                detail: verdict.detail,
            };
            return send_terminal_reply(&mut stream, &reply).await;
        }
        Some(Ok(decision)) => decision,
    };
    handle.set_route(decision.rule.clone(), decision.outbound.clone());
    handle.set_resolved(&merged_resolved(&attributed, &decision.resolved_ips));

    let connect = tokio::time::timeout(CONNECT_TIMEOUT, decision.connector.connect(&target));
    let connected = tokio::select! {
        _ = cancel.cancelled() => None,
        connected = connect => Some(match connected {
            Ok(result) => result,
            Err(_) => Err(MeshError::with_context(
                ErrorCode::PlatformTimeout,
                format!(
                    "connecting to {} through {} timed out",
                    target.authority(),
                    decision.outbound.label
                ),
            )),
        }),
    };
    let mut upstream = match connected {
        None => {
            handle.finish_closed(Some("已由用户断开".to_owned()));
            return Ok(());
        }
        Some(Err(error)) => {
            record_connect_failure(&handle, &decision, &error);
            let message = error
                .context
                .clone()
                .unwrap_or_else(|| error.code.name().to_owned());
            let reply = TransparentFlowReply {
                ok: false,
                decision: TransparentDecisionKind::FailClosed,
                connection_id: Some(handle.id()),
                managed: selection.managed,
                app_policy_id: selection.app_policy_id.clone(),
                app_key: selection.app_key.clone(),
                rule_id: Some(decision.rule.id.clone()),
                outbound_label: Some(decision.outbound.label.clone()),
                error: Some(message),
                detail: Some("connect_failed".to_owned()),
            };
            return send_terminal_reply(&mut stream, &reply).await;
        }
        Some(Ok(upstream)) => upstream,
    };

    handle.mark_active();
    let reply = TransparentFlowReply {
        ok: true,
        decision: TransparentDecisionKind::Tunnel,
        connection_id: Some(handle.id()),
        managed: selection.managed,
        app_policy_id: selection.app_policy_id.clone(),
        app_key: selection.app_key.clone(),
        rule_id: Some(decision.rule.id.clone()),
        outbound_label: Some(decision.outbound.label.clone()),
        error: None,
        detail: None,
    };
    if let Err(error) = write_json_line(&mut stream, &reply).await {
        handle.finish_failed(
            ConnectionStatus::Failed,
            ConnectionFailure::new(
                FailureCategory::IoError,
                Some(error.code.name().to_owned()),
                error.context.clone(),
            ),
        );
        return Ok(());
    }
    let outcome = relay_counted(
        &mut stream,
        &mut upstream,
        &handle,
        selection.rate.as_deref(),
    )
    .await;
    finish_relay(&handle, outcome);
    Ok(())
}

async fn serve_dns_tcp_flow<S>(
    mut stream: S,
    target: ProxyTarget,
    identity: TransparentIdentity,
    selection: TransparentSelection,
    tracker: Arc<ConnectionTracker>,
    ingress: TransparentIngress,
    origin: SocketAddr,
) -> Result<(), MeshError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let Some(context) = selection.dns.clone() else {
        let reply = fail_reply(
            TransparentDecisionKind::FailClosed,
            Some(&selection),
            "dns_ingress_unavailable",
            Some("dns_ingress_unavailable".to_owned()),
        );
        return send_terminal_reply(&mut stream, &reply).await;
    };
    let handle = tracker.begin_with_ingress(
        ConnectionMeta {
            protocol: ingress.protocol_tcp(),
            target: target.clone(),
            source: origin,
        },
        ingress.tag(&selection),
    );
    let _connection_guard = TcpConnectionGuard {
        handle: handle.clone(),
    };
    apply_identity_to_handle(&handle, &identity);
    handle.set_domain_evidence(None, Some("dns_query"), Some("dns_ingress_tcp"));
    handle.set_detail("dns_ingress_tcp");
    let cancel = handle.cancel_token();
    if selection.router.rejects_all() {
        let failure = RouteFailure {
            kind: RouteFailureKind::RuleRejected,
            rule: None,
            outbound: None,
            error: MeshError::with_context(
                ErrorCode::PermissionDenied,
                "application policy blocks all traffic",
            ),
        };
        record_route_failure(&handle, &failure, ConnectionStatus::Rejected);
        let reply = TransparentFlowReply {
            ok: false,
            decision: TransparentDecisionKind::Reject,
            connection_id: Some(handle.id()),
            managed: selection.managed,
            app_policy_id: selection.app_policy_id.clone(),
            app_key: selection.app_key.clone(),
            rule_id: None,
            outbound_label: None,
            error: Some("被应用策略阻止".to_owned()),
            detail: Some("rule_rejected".to_owned()),
        };
        return send_terminal_reply(&mut stream, &reply).await;
    }
    handle.set_route(
        RuleRef {
            id: "dns_ingress".to_owned(),
            label: "DNS 入口".to_owned(),
        },
        OutboundRef {
            id: "dns".to_owned(),
            label: "DNS 策略".to_owned(),
            kind: "dns".to_owned(),
        },
    );
    handle.mark_active();
    let reply = TransparentFlowReply {
        ok: true,
        decision: TransparentDecisionKind::Tunnel,
        connection_id: Some(handle.id()),
        managed: selection.managed,
        app_policy_id: selection.app_policy_id.clone(),
        app_key: selection.app_key.clone(),
        rule_id: Some("dns_ingress".to_owned()),
        outbound_label: Some("DNS 策略".to_owned()),
        error: None,
        detail: Some("dns_ingress".to_owned()),
    };
    if let Err(error) = write_json_line(&mut stream, &reply).await {
        handle.finish_failed(
            ConnectionStatus::Failed,
            ConnectionFailure::new(
                FailureCategory::IoError,
                Some(error.code.name().to_owned()),
                error.context.clone(),
            ),
        );
        return Ok(());
    }
    let hint = dns_ingress_upstream_hint(&target);
    loop {
        let mut len_buf = [0u8; 2];
        let read = tokio::select! {
            _ = cancel.cancelled() => {
                handle.finish_closed(Some("已由用户断开".to_owned()));
                return Ok(());
            }
            read = tokio::time::timeout(Duration::from_secs(30), stream.read_exact(&mut len_buf)) => read,
        };
        match read {
            Err(_) => {
                handle.finish_closed(Some("DNS TCP 空闲关闭".to_owned()));
                return Ok(());
            }
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                handle.finish_closed(Some("连接已结束".to_owned()));
                return Ok(());
            }
            Ok(Err(error)) => {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading DNS TCP length failed: {error}"),
                ))
            }
            Ok(Ok(_)) => {}
        }
        let length = usize::from(u16::from_be_bytes(len_buf));
        if length == 0 || length > MAX_DNS_MESSAGE {
            handle.finish_closed(Some("DNS TCP 帧长度无效".to_owned()));
            return Ok(());
        }
        let mut query = vec![0u8; length];
        let read_query = tokio::select! {
            _ = cancel.cancelled() => {
                handle.finish_closed(Some("已由用户断开".to_owned()));
                return Ok(());
            }
            read = tokio::time::timeout(Duration::from_secs(10), stream.read_exact(&mut query)) => read,
        };
        match read_query {
            Err(_) => {
                handle.finish_closed(Some("DNS 查询读取超时".to_owned()));
                return Ok(());
            }
            Ok(Err(error)) => {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading DNS TCP query failed: {error}"),
                ))
            }
            Ok(Ok(_)) => {}
        }
        handle.add_upload(query.len() as u64);
        let answer = tokio::time::timeout(
            Duration::from_secs(8),
            answer_dns_query(&context, &selection.router, &identity, &query, hint, true),
        )
        .await;
        let response = match answer {
            Ok(Some(response)) => response,
            _ => match dns_error_reply(&query, 2, true) {
                Some(response) => response,
                None => continue,
            },
        };
        let frame_len = (response.len() as u16).to_be_bytes();
        let write = tokio::select! {
            _ = cancel.cancelled() => {
                handle.finish_closed(Some("已由用户断开".to_owned()));
                return Ok(());
            }
            write = async {
                stream.write_all(&frame_len).await.map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("writing DNS TCP length failed: {error}"),
                    )
                })?;
                stream.write_all(&response).await.map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("writing DNS TCP response failed: {error}"),
                    )
                })?;
                stream.flush().await.map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("flushing DNS TCP response failed: {error}"),
                    )
                })?;
                Ok::<(), MeshError>(())
            } => write,
        };
        write?;
        handle.add_download(response.len() as u64);
    }
}

struct TcpConnectionGuard {
    handle: ConnectionHandle,
}

impl Drop for TcpConnectionGuard {
    fn drop(&mut self) {
        let detail = if self.handle.cancelled_by_user() {
            "已由用户断开"
        } else {
            "连接已结束"
        };
        self.handle.finish_closed(Some(detail.to_owned()));
    }
}

// ── UDP data plane ──────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
async fn serve_dns_udp_flow<S>(
    mut read_half: tokio::io::ReadHalf<S>,
    writer: Arc<AsyncMutex<tokio::io::WriteHalf<S>>>,
    target: ProxyTarget,
    identity: TransparentIdentity,
    selection: TransparentSelection,
    tracker: Arc<ConnectionTracker>,
    ingress: TransparentIngress,
    origin: SocketAddr,
) -> Result<(), MeshError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let Some(context) = selection.dns.clone() else {
        let reply = fail_reply(
            TransparentDecisionKind::FailClosed,
            Some(&selection),
            "dns_ingress_unavailable",
            Some("dns_ingress_unavailable".to_owned()),
        );
        let _ = write_json_line(&mut *writer.lock().await, &reply).await;
        return Ok(());
    };
    let handle = tracker.begin_with_ingress(
        ConnectionMeta {
            protocol: ingress.protocol_udp(),
            target: target.clone(),
            source: origin,
        },
        ingress.tag(&selection),
    );
    apply_identity_to_handle(&handle, &identity);
    handle.set_domain_evidence(None, Some("dns_query"), Some("dns_ingress_udp"));
    handle.set_detail("dns_ingress_udp");
    if selection.router.rejects_all() {
        let failure = RouteFailure {
            kind: RouteFailureKind::RuleRejected,
            rule: None,
            outbound: None,
            error: MeshError::with_context(
                ErrorCode::PermissionDenied,
                "application policy blocks all traffic",
            ),
        };
        record_route_failure(&handle, &failure, ConnectionStatus::Rejected);
        let reply = TransparentFlowReply {
            ok: false,
            decision: TransparentDecisionKind::Reject,
            connection_id: Some(handle.id()),
            managed: selection.managed,
            app_policy_id: selection.app_policy_id.clone(),
            app_key: selection.app_key.clone(),
            rule_id: None,
            outbound_label: None,
            error: Some("被应用策略阻止".to_owned()),
            detail: Some("rule_rejected".to_owned()),
        };
        let _ = write_json_line(&mut *writer.lock().await, &reply).await;
        return Ok(());
    }
    handle.set_route(
        RuleRef {
            id: "dns_ingress".to_owned(),
            label: "DNS 入口".to_owned(),
        },
        OutboundRef {
            id: "dns".to_owned(),
            label: "DNS 策略".to_owned(),
            kind: "dns".to_owned(),
        },
    );
    handle.mark_active();
    let reply = TransparentFlowReply {
        ok: true,
        decision: TransparentDecisionKind::Tunnel,
        connection_id: Some(handle.id()),
        managed: selection.managed,
        app_policy_id: selection.app_policy_id.clone(),
        app_key: selection.app_key.clone(),
        rule_id: Some("dns_ingress".to_owned()),
        outbound_label: Some("DNS 策略".to_owned()),
        error: None,
        detail: Some("dns_ingress".to_owned()),
    };
    if let Err(error) = write_json_line(&mut *writer.lock().await, &reply).await {
        handle.finish_failed(
            ConnectionStatus::Failed,
            ConnectionFailure::new(
                FailureCategory::IoError,
                Some(error.code.name().to_owned()),
                error.context.clone(),
            ),
        );
        return Ok(());
    }
    let session_cancel = CancellationToken::new();
    let cancel_watcher = watch_flow_cancel(&handle, session_cancel.clone());
    let _flow_guard = DnsUdpFlowGuard {
        handle: handle.clone(),
        watcher: cancel_watcher,
    };
    let local_limit = Arc::new(tokio::sync::Semaphore::new(32));
    let mut tasks: tokio::task::JoinSet<()> = tokio::task::JoinSet::new();
    let mut last_activity = tokio::time::Instant::now();
    let outcome: Result<(), MeshError> = loop {
        let remaining = DNS_UDP_IDLE.saturating_sub(last_activity.elapsed());
        if remaining.is_zero() {
            break Ok(());
        }
        let mut length = [0u8; 4];
        let read = tokio::select! {
            _ = session_cancel.cancelled() => break Ok(()),
            read = tokio::time::timeout(remaining, read_half.read_exact(&mut length)) => read,
        };
        match read {
            Err(_) => break Ok(()),
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => break Ok(()),
            Ok(Err(error)) => {
                break Err(MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading transparent DNS UDP frame failed: {error}"),
                ))
            }
            Ok(Ok(_)) => {}
        }
        let body_len = u32::from_be_bytes(length) as usize;
        if body_len == 0 || body_len > MAX_DATAGRAM_BODY {
            break Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                "transparent DNS UDP frame exceeded the limit",
            ));
        }
        let mut body = vec![0u8; body_len];
        let read_body = tokio::select! {
            _ = session_cancel.cancelled() => break Ok(()),
            read = read_half.read_exact(&mut body) => read,
        };
        if let Err(error) = read_body {
            break Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading transparent DNS UDP payload failed: {error}"),
            ));
        }
        last_activity = tokio::time::Instant::now();
        let (datagram_target, payload) = match decode_datagram_frame(&body) {
            Ok(parsed) => parsed,
            Err(error) => break Err(error),
        };
        let permit = tokio::select! {
            _ = session_cancel.cancelled() => break Ok(()),
            permit = local_limit.clone().acquire_owned() => permit,
        };
        let Ok(permit) = permit else { break Ok(()) };
        let task_context = context.clone();
        let task_router = selection.router.clone();
        let task_identity = identity.clone();
        let task_writer = writer.clone();
        let task_cancel = session_cancel.clone();
        let task_handle = handle.clone();
        let hint = dns_ingress_upstream_hint(&datagram_target);
        tasks.spawn(async move {
            let _permit = permit;
            task_handle.add_upload(payload.len() as u64);
            let answer = tokio::time::timeout(
                Duration::from_secs(8),
                answer_dns_query(
                    &task_context,
                    &task_router,
                    &task_identity,
                    &payload,
                    hint,
                    false,
                ),
            )
            .await;
            let response = match answer {
                Ok(Some(response)) => response,
                _ => match dns_error_reply(&payload, 2, false) {
                    Some(response) => response,
                    None => return,
                },
            };
            let Ok(frame) = encode_datagram_frame(&datagram_target, &response) else {
                return;
            };
            let write = tokio::select! {
                _ = task_cancel.cancelled() => Ok(()),
                write = async {
                    let mut guard = task_writer.lock().await;
                    guard.write_all(&frame).await.map_err(|error| {
                        MeshError::with_context(
                            ErrorCode::PlatformIo,
                            format!("writing DNS UDP reply failed: {error}"),
                        )
                    })?;
                    guard.flush().await.map_err(|error| {
                        MeshError::with_context(
                            ErrorCode::PlatformIo,
                            format!("flushing DNS UDP reply failed: {error}"),
                        )
                    })?;
                    Ok::<(), MeshError>(())
                } => write,
            };
            if write.is_ok() {
                task_handle.add_download(response.len() as u64);
            }
        });
        while tasks.try_join_next().is_some() {}
    };
    session_cancel.cancel();
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    match outcome {
        Ok(()) => handle.finish_closed(Some("连接已结束".to_owned())),
        Err(error) => handle.finish_failed(
            ConnectionStatus::Failed,
            ConnectionFailure::new(
                FailureCategory::IoError,
                Some(error.code.name().to_owned()),
                error.context.clone(),
            ),
        ),
    }
    Ok(())
}

/// Finishes the DNS UDP connection record and stops the cancel watcher even
/// when the bridge future is dropped mid-flight (for example on stop).
struct DnsUdpFlowGuard {
    handle: ConnectionHandle,
    watcher: tokio::task::JoinHandle<()>,
}

impl Drop for DnsUdpFlowGuard {
    fn drop(&mut self) {
        self.watcher.abort();
        let detail = if self.handle.cancelled_by_user() {
            "已由用户断开"
        } else {
            "连接已结束"
        };
        self.handle.finish_closed(Some(detail.to_owned()));
    }
}

struct UdpFlowEntry {
    handle: ConnectionHandle,
    outbound_id: String,
    outbound_kind: String,
    failed: bool,
}

/// Owns the generic UDP flow's spawned receivers, cancel watchers and
/// connection records so an aborted/dropped handler still cancels them and
/// releases the IPC write half instead of leaking until transport EOF.
struct UdpSessionCleanup {
    session_cancel: CancellationToken,
    receivers: Vec<tokio::task::JoinHandle<()>>,
    watchers: Vec<tokio::task::JoinHandle<()>>,
    flows: Arc<StdMutex<BTreeMap<String, UdpFlowEntry>>>,
    detail: String,
}

impl UdpSessionCleanup {
    fn new(
        session_cancel: CancellationToken,
        flows: Arc<StdMutex<BTreeMap<String, UdpFlowEntry>>>,
    ) -> Self {
        Self {
            session_cancel,
            receivers: Vec::new(),
            watchers: Vec::new(),
            flows,
            detail: "透明代理已停止".to_owned(),
        }
    }
}

impl Drop for UdpSessionCleanup {
    fn drop(&mut self) {
        self.session_cancel.cancel();
        for receiver in &self.receivers {
            receiver.abort();
        }
        for watcher in &self.watchers {
            watcher.abort();
        }
        let flows = self
            .flows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for flow in flows.values() {
            if !flow.failed {
                let reason = if flow.handle.cancelled_by_user() {
                    "已由用户断开".to_owned()
                } else {
                    self.detail.clone()
                };
                flow.handle.finish_closed(Some(reason));
            }
        }
    }
}

fn target_key(target: &ProxyTarget) -> String {
    format!(
        "{}|{}",
        target.host.trim_matches(['[', ']']).to_ascii_lowercase(),
        target.port
    )
}

fn watch_flow_cancel(
    handle: &ConnectionHandle,
    session: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    let cancel = handle.cancel_token();
    tokio::spawn(async move {
        cancel.cancelled().await;
        session.cancel();
    })
}

pub(crate) async fn serve_udp<S>(
    stream: S,
    target: ProxyTarget,
    identity: TransparentIdentity,
    selection: Option<TransparentSelection>,
    tracker: Arc<ConnectionTracker>,
) -> Result<(), MeshError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    serve_udp_with_ingress(
        stream,
        target,
        identity,
        selection,
        tracker,
        TransparentIngress::Transparent,
        UNIDENTIFIED_SOURCE,
    )
    .await
}

pub(crate) async fn serve_udp_with_ingress<S>(
    stream: S,
    target: ProxyTarget,
    identity: TransparentIdentity,
    selection: Option<TransparentSelection>,
    tracker: Arc<ConnectionTracker>,
    ingress: TransparentIngress,
    origin: SocketAddr,
) -> Result<(), MeshError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut read_half, write_half) = tokio::io::split(stream);
    let writer = Arc::new(AsyncMutex::new(write_half));

    let Some(selection) = selection else {
        let reply = fail_reply(
            TransparentDecisionKind::FailClosed,
            None,
            "gateway_unavailable",
            Some("gateway_unavailable".to_owned()),
        );
        let _ = write_json_line(&mut *writer.lock().await, &reply).await;
        return Ok(());
    };
    if let Some(accepted) = selection.accepted_counter.as_ref() {
        accepted.fetch_add(1, Ordering::SeqCst);
    }
    let Some(_guard) =
        ActiveFlowGuard::try_acquire(selection.active_counter.clone(), selection.max_connections)
    else {
        let reply = fail_reply(
            TransparentDecisionKind::FailClosed,
            Some(&selection),
            "max_connections_reached",
            Some("max_connections".to_owned()),
        );
        let _ = write_json_line(&mut *writer.lock().await, &reply).await;
        return Ok(());
    };
    let Some(_global_guard) = ActiveFlowGuard::try_acquire(
        selection.global_active_counter.clone(),
        Some(selection.global_max_connections),
    ) else {
        let reply = fail_reply(
            TransparentDecisionKind::FailClosed,
            Some(&selection),
            "max_connections_reached",
            Some("max_connections".to_owned()),
        );
        let _ = write_json_line(&mut *writer.lock().await, &reply).await;
        return Ok(());
    };

    if target.port == 53
        && selection
            .dns
            .as_ref()
            .is_some_and(|context| context.config().ingress_enabled)
    {
        return serve_dns_udp_flow(
            read_half, writer, target, identity, selection, tracker, ingress, origin,
        )
        .await;
    }
    // Route the initial datagram target before accepting the flow so blocked
    // applications and TCP-only exits are refused without any payload leaving
    // the machine.
    let attributed = match selection.dns.as_ref() {
        Some(context) => {
            match attribute_target(context, &selection.router, &target, &identity, ingress).await {
                AttributionOutcome::Target(value) => value,
                AttributionOutcome::FailClosed { detail } => {
                    let handle = tracker.begin_with_ingress(
                        ConnectionMeta {
                            protocol: ingress.protocol_udp(),
                            target: target.clone(),
                            source: origin,
                        },
                        ingress.tag(&selection),
                    );
                    apply_identity_to_handle(&handle, &identity);
                    let reply = attribution_failure_reply(&selection, &handle, detail);
                    let _ = write_json_line(&mut *writer.lock().await, &reply).await;
                    return Ok(());
                }
            }
        }
        None => AttributedTarget {
            target: target.clone(),
            domain: None,
            evidence: None,
            resolved_ips: Vec::new(),
            dns_path: None,
        },
    };
    let target = attributed.target.clone();
    let initial_handle = tracker.begin_with_ingress(
        ConnectionMeta {
            protocol: ingress.protocol_udp(),
            target: target.clone(),
            source: origin,
        },
        ingress.tag(&selection),
    );
    apply_identity_to_handle(&initial_handle, &identity);
    for address in &attributed.resolved_ips {
        let _ = address;
    }
    apply_attribution_to_handle(&initial_handle, &attributed);
    let routed_cancel = initial_handle.cancel_token();
    let process_paths: Vec<String> = identity.executable_path.clone().into_iter().collect();
    let routed = tokio::select! {
        _ = routed_cancel.cancelled() => None,
        routed = async {
            if !selection.managed && is_private_destination(&target) {
                if let Some(direct) = selection.router.private_direct_route(&target,&identity.process_names,&process_paths) {
                    return Ok(direct);
                }
            }
            selection
                .router
                .route_with_process(&target, &identity.process_names, &process_paths)
                .await
        } => Some(routed),
    };
    let decision = match routed {
        None => {
            initial_handle.finish_closed(Some("已由用户断开".to_owned()));
            return Ok(());
        }
        Some(Err(failure)) => {
            let verdict = verdict_from_failure(&selection, failure.clone());
            let status = if verdict.kind == TransparentDecisionKind::Reject {
                ConnectionStatus::Rejected
            } else {
                ConnectionStatus::Failed
            };
            record_route_failure(&initial_handle, &failure, status);
            let reply = TransparentFlowReply {
                ok: false,
                decision: verdict.kind,
                connection_id: Some(initial_handle.id()),
                managed: verdict.managed,
                app_policy_id: verdict.app_policy_id,
                app_key: verdict.app_key,
                rule_id: verdict.rule_id,
                outbound_label: verdict.outbound_label,
                error: Some(if verdict.kind == TransparentDecisionKind::Reject {
                    reject_message(&failure)
                } else {
                    verdict
                        .detail
                        .clone()
                        .unwrap_or_else(|| "fail_closed".to_owned())
                }),
                detail: verdict.detail,
            };
            let _ = write_json_line(&mut *writer.lock().await, &reply).await;
            return Ok(());
        }
        Some(Ok(decision)) => decision,
    };
    initial_handle.set_route(decision.rule.clone(), decision.outbound.clone());
    initial_handle.set_resolved(&merged_resolved(&attributed, &decision.resolved_ips));

    if !decision.connector.udp_supported() {
        let message = format!(
            "出口 {} 不支持 UDP（出口协议无 UDP 数据面）",
            decision.outbound.label
        );
        initial_handle.finish_failed(
            ConnectionStatus::Failed,
            ConnectionFailure::new(
                FailureCategory::Unsupported,
                Some(ErrorCode::PlatformUnsupported.name().to_owned()),
                Some(message.clone()),
            ),
        );
        let reply = TransparentFlowReply {
            ok: false,
            decision: TransparentDecisionKind::FailClosed,
            connection_id: Some(initial_handle.id()),
            managed: selection.managed,
            app_policy_id: selection.app_policy_id.clone(),
            app_key: selection.app_key.clone(),
            rule_id: Some(decision.rule.id.clone()),
            outbound_label: Some(decision.outbound.label.clone()),
            error: Some(message),
            detail: Some("unsupported".to_owned()),
        };
        let _ = write_json_line(&mut *writer.lock().await, &reply).await;
        return Ok(());
    }
    let initial_transport = match decision.connector.udp_associate().await {
        Ok(transport) => transport,
        Err(error) => {
            let (category, code, message) =
                classify_connect_failure(&error, &decision.outbound.kind);
            let text = format!(
                "UDP 出口 {} 不可用: {}",
                decision.outbound.label,
                message
                    .clone()
                    .unwrap_or_else(|| error.code.name().to_owned())
            );
            initial_handle.finish_failed(
                ConnectionStatus::Failed,
                ConnectionFailure::new(category, code, Some(text.clone())),
            );
            let reply = TransparentFlowReply {
                ok: false,
                decision: TransparentDecisionKind::FailClosed,
                connection_id: Some(initial_handle.id()),
                managed: selection.managed,
                app_policy_id: selection.app_policy_id.clone(),
                app_key: selection.app_key.clone(),
                rule_id: Some(decision.rule.id.clone()),
                outbound_label: Some(decision.outbound.label.clone()),
                error: Some(text),
                detail: Some("udp_associate_failed".to_owned()),
            };
            let _ = write_json_line(&mut *writer.lock().await, &reply).await;
            return Ok(());
        }
    };

    let flows: Arc<StdMutex<BTreeMap<String, UdpFlowEntry>>> =
        Arc::new(StdMutex::new(BTreeMap::new()));
    let transports: Arc<StdMutex<BTreeMap<String, Arc<dyn OutboundUdp>>>> =
        Arc::new(StdMutex::new(BTreeMap::new()));
    transports
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(decision.outbound.id.clone(), initial_transport.clone());
    let initial_key = target_key(&target);
    flows
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(
            initial_key,
            UdpFlowEntry {
                handle: initial_handle.clone(),
                outbound_id: decision.outbound.id.clone(),
                outbound_kind: decision.outbound.kind.clone(),
                failed: false,
            },
        );

    let reply = TransparentFlowReply {
        ok: true,
        decision: TransparentDecisionKind::Tunnel,
        connection_id: Some(initial_handle.id()),
        managed: selection.managed,
        app_policy_id: selection.app_policy_id.clone(),
        app_key: selection.app_key.clone(),
        rule_id: Some(decision.rule.id.clone()),
        outbound_label: Some(decision.outbound.label.clone()),
        error: None,
        detail: None,
    };
    if let Err(error) = write_json_line(&mut *writer.lock().await, &reply).await {
        initial_handle.finish_failed(
            ConnectionStatus::Failed,
            ConnectionFailure::new(
                FailureCategory::IoError,
                Some(error.code.name().to_owned()),
                error.context.clone(),
            ),
        );
        return Ok(());
    }
    initial_handle.mark_active();
    let session_cancel = CancellationToken::new();
    let mut cleanup = UdpSessionCleanup::new(session_cancel.clone(), flows.clone());
    cleanup
        .watchers
        .push(watch_flow_cancel(&initial_handle, session_cancel.clone()));

    // One receiver task per outbound UDP transport forwards replies back to
    // the extension as framed datagrams.
    cleanup.receivers.push(spawn_udp_receiver(
        decision.outbound.id.clone(),
        initial_transport,
        writer.clone(),
        flows.clone(),
        session_cancel.clone(),
        selection.rate.clone(),
    ));

    let mut last_activity = tokio::time::Instant::now();
    let outcome: Result<(), MeshError> = loop {
        let remaining = UDP_IDLE.saturating_sub(last_activity.elapsed());
        if remaining.is_zero() {
            break Ok(());
        }
        let mut length = [0u8; 4];
        let read = tokio::select! {
            _ = session_cancel.cancelled() => break Ok(()),
            read = tokio::time::timeout(remaining, read_half.read_exact(&mut length)) => read,
        };
        match read {
            Err(_) => break Ok(()), // idle timeout closes the session
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => break Ok(()),
            Ok(Err(error)) => {
                break Err(MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("reading transparent UDP frame failed: {error}"),
                ))
            }
            Ok(Ok(_)) => {}
        }
        let body_len = u32::from_be_bytes(length) as usize;
        if body_len == 0 || body_len > MAX_DATAGRAM_BODY {
            let error = MeshError::with_context(
                ErrorCode::FrameTooLarge,
                "transparent UDP frame exceeded the limit",
            );
            break Err(error);
        }
        let mut body = vec![0u8; body_len];
        if let Err(error) = read_half.read_exact(&mut body).await {
            break Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading transparent UDP payload failed: {error}"),
            ));
        }
        let (datagram_raw, payload) = match decode_datagram_frame(&body) {
            Ok(parsed) => parsed,
            Err(error) => break Err(error),
        };
        last_activity = tokio::time::Instant::now();
        let datagram_attributed = match selection.dns.as_ref() {
            Some(context) => match attribute_target(
                context,
                &selection.router,
                &datagram_raw,
                &identity,
                ingress,
            )
            .await
            {
                AttributionOutcome::Target(value) => value,
                AttributionOutcome::FailClosed { detail } => {
                    let handle = tracker.begin_with_ingress(
                        ConnectionMeta {
                            protocol: ingress.protocol_udp(),
                            target: datagram_raw.clone(),
                            source: origin,
                        },
                        ingress.tag(&selection),
                    );
                    apply_identity_to_handle(&handle, &identity);
                    handle.finish_failed(
                        ConnectionStatus::Failed,
                        ConnectionFailure::new(
                            FailureCategory::DnsFailure,
                            Some(ErrorCode::DnsResolutionFailed.name().to_owned()),
                            Some(detail.to_owned()),
                        ),
                    );
                    let _ = send_udp_error(&writer, detail).await;
                    continue;
                }
            },
            None => AttributedTarget {
                target: datagram_raw.clone(),
                domain: None,
                evidence: None,
                resolved_ips: Vec::new(),
                dns_path: None,
            },
        };
        let datagram_target = datagram_attributed.target.clone();
        let key = target_key(&datagram_target);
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
            let transport = transports
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&outbound_id)
                .cloned();
            let Some(transport) = transport else {
                continue;
            };
            if let Some(rate) = selection.rate.as_deref() {
                rate.acquire(true, payload.len()).await;
            }
            match send_udp(&transport, &datagram_target, &payload).await {
                Ok(written) => {
                    handle.add_upload(written as u64);
                    last_activity = tokio::time::Instant::now();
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
                    let _ =
                        send_udp_error(&writer, &format!("UDP 发送失败: {}", error.code.name()))
                            .await;
                    break Ok(());
                }
            }
            continue;
        }

        // New destination inside the same UDP flow.
        let flow_count = flows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len();
        if flow_count >= MAX_UDP_TARGETS_PER_FLOW {
            let _ = send_udp_error(&writer, "UDP 会话目标数量超过上限").await;
            break Ok(());
        }
        let handle = tracker.begin_with_ingress(
            ConnectionMeta {
                protocol: ingress.protocol_udp(),
                target: datagram_target.clone(),
                source: origin,
            },
            ingress.tag(&selection),
        );
        apply_identity_to_handle(&handle, &identity);
        apply_attribution_to_handle(&handle, &datagram_attributed);
        let routed = selection
            .router
            .route_with_process(
                &datagram_target,
                &identity.process_names,
                &identity.executable_path.iter().cloned().collect::<Vec<_>>(),
            )
            .await;
        let decision = match routed {
            Err(failure) => {
                let verdict = verdict_from_failure(&selection, failure.clone());
                let status = if verdict.kind == TransparentDecisionKind::Reject {
                    ConnectionStatus::Rejected
                } else {
                    ConnectionStatus::Failed
                };
                record_route_failure(&handle, &failure, status);
                let message = if verdict.kind == TransparentDecisionKind::Reject {
                    reject_message(&failure)
                } else {
                    verdict
                        .detail
                        .clone()
                        .unwrap_or_else(|| "fail_closed".to_owned())
                };
                flows
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(
                        key.clone(),
                        UdpFlowEntry {
                            handle,
                            outbound_id: String::new(),
                            outbound_kind: String::new(),
                            failed: true,
                        },
                    );
                let _ = send_udp_error(&writer, &message).await;
                break Ok(());
            }
            Ok(decision) => decision,
        };
        handle.set_route(decision.rule.clone(), decision.outbound.clone());
        handle.set_resolved(&merged_resolved(
            &datagram_attributed,
            &decision.resolved_ips,
        ));
        if !decision.connector.udp_supported() {
            let message = format!(
                "出口 {} 不支持 UDP（出口协议无 UDP 数据面）",
                decision.outbound.label
            );
            handle.finish_failed(
                ConnectionStatus::Failed,
                ConnectionFailure::new(
                    FailureCategory::Unsupported,
                    Some(ErrorCode::PlatformUnsupported.name().to_owned()),
                    Some(message.clone()),
                ),
            );
            flows
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(
                    key,
                    UdpFlowEntry {
                        handle,
                        outbound_id: decision.outbound.id.clone(),
                        outbound_kind: decision.outbound.kind.clone(),
                        failed: true,
                    },
                );
            let _ = send_udp_error(&writer, &message).await;
            break Ok(());
        }
        let transport = {
            let existing = transports
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&decision.outbound.id)
                .cloned();
            match existing {
                Some(transport) => transport,
                None => match decision.connector.udp_associate().await {
                    Ok(transport) => {
                        transports
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .insert(decision.outbound.id.clone(), transport.clone());
                        cleanup.receivers.push(spawn_udp_receiver(
                            decision.outbound.id.clone(),
                            transport.clone(),
                            writer.clone(),
                            flows.clone(),
                            session_cancel.clone(),
                            selection.rate.clone(),
                        ));
                        transport
                    }
                    Err(error) => {
                        let (category, code, message) =
                            classify_connect_failure(&error, &decision.outbound.kind);
                        let text = format!(
                            "UDP 出口 {} 不可用: {}",
                            decision.outbound.label,
                            message
                                .clone()
                                .unwrap_or_else(|| error.code.name().to_owned())
                        );
                        handle.finish_failed(
                            ConnectionStatus::Failed,
                            ConnectionFailure::new(category, code, Some(text.clone())),
                        );
                        flows
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .insert(
                                key,
                                UdpFlowEntry {
                                    handle,
                                    outbound_id: decision.outbound.id.clone(),
                                    outbound_kind: decision.outbound.kind.clone(),
                                    failed: true,
                                },
                            );
                        let _ = send_udp_error(&writer, &text).await;
                        break Ok(());
                    }
                },
            }
        };
        flows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                key.clone(),
                UdpFlowEntry {
                    handle: handle.clone(),
                    outbound_id: decision.outbound.id.clone(),
                    outbound_kind: decision.outbound.kind.clone(),
                    failed: false,
                },
            );
        handle.mark_active();
        cleanup
            .watchers
            .push(watch_flow_cancel(&handle, session_cancel.clone()));
        if let Some(rate) = selection.rate.as_deref() {
            rate.acquire(true, payload.len()).await;
        }
        match send_udp(&transport, &datagram_target, &payload).await {
            Ok(written) => {
                handle.add_upload(written as u64);
                last_activity = tokio::time::Instant::now();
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
                let _ =
                    send_udp_error(&writer, &format!("UDP 发送失败: {}", error.code.name())).await;
                break Ok(());
            }
        }
    };

    match outcome {
        Ok(()) => {
            cleanup.detail = "连接已结束".to_owned();
            Ok(())
        }
        Err(error) => {
            cleanup.detail = error
                .context
                .clone()
                .unwrap_or_else(|| "UDP 会话异常结束".to_owned());
            Err(error)
        }
    }
}

async fn send_udp(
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
}

async fn send_udp_error<W>(writer: &Arc<AsyncMutex<W>>, message: &str) -> Result<(), MeshError>
where
    W: AsyncWrite + Unpin,
{
    let frame = encode_udp_error_frame(message);
    let mut writer = writer.lock().await;
    writer.write_all(&frame).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("writing transparent UDP error frame failed: {error}"),
        )
    })?;
    writer.flush().await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("flushing transparent UDP error frame failed: {error}"),
        )
    })
}

fn spawn_udp_receiver<W>(
    outbound_id: String,
    transport: Arc<dyn OutboundUdp>,
    writer: Arc<AsyncMutex<W>>,
    flows: Arc<StdMutex<BTreeMap<String, UdpFlowEntry>>>,
    cancel: CancellationToken,
    rate: Option<Arc<RateController>>,
) -> tokio::task::JoinHandle<()>
where
    W: AsyncWrite + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut buffer = vec![0u8; DATAGRAM_MAX_PAYLOAD];
        loop {
            let received = tokio::select! {
                _ = cancel.cancelled() => return,
                received = transport.recv_from(&mut buffer) => received,
            };
            let Ok((read, source)) = received else {
                return;
            };
            let payload = &buffer[..read];
            {
                let mut flows = flows
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let key = target_key(&source);
                let exact = flows
                    .get(&key)
                    .is_some_and(|flow| flow.outbound_id == outbound_id && !flow.failed);
                let attributed = if exact {
                    Some(key)
                } else {
                    let mut candidates = flows
                        .iter()
                        .filter(|(_, flow)| flow.outbound_id == outbound_id && !flow.failed)
                        .map(|(key, _)| key.clone());
                    match (candidates.next(), candidates.next()) {
                        (Some(single), None) => Some(single),
                        _ => None,
                    }
                };
                if let Some(key) = attributed {
                    if let Some(flow) = flows.get_mut(&key) {
                        if !flow.failed {
                            flow.handle.add_download(read as u64);
                        }
                    }
                }
            }
            let Ok(frame) = encode_datagram_frame(&source, payload) else {
                continue;
            };
            if let Some(rate) = rate.as_deref() {
                rate.acquire(false, payload.len()).await;
            }
            let send = {
                let mut writer = writer.lock().await;
                match writer.write_all(&frame).await {
                    Ok(()) => writer.flush().await.is_ok(),
                    Err(_) => false,
                }
            };
            if !send {
                return;
            }
        }
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn dns_ingress_hint_ignores_native_tun_virtual_resolver_but_keeps_real_upstreams() {
        let virtual_target = ProxyTarget::new("172.19.0.2".to_owned(), 53).unwrap();
        assert!(dns_ingress_upstream_hint(&virtual_target).is_none());
        let virtual_v6 = ProxyTarget::new("[fdfe:dcba:9876::2]".to_owned(), 53).unwrap();
        assert!(dns_ingress_upstream_hint(&virtual_v6).is_none());
        let real_target = ProxyTarget::new("223.5.5.5".to_owned(), 53).unwrap();
        assert_eq!(
            dns_ingress_upstream_hint(&real_target),
            Some(SocketAddr::from(([223, 5, 5, 5], 53)))
        );
    }
    use super::*;

    #[test]
    fn flow_meta_validation_rejects_bad_shapes() {
        let mut meta = TransparentFlowMeta {
            protocol_version: TRANSPARENT_PROTOCOL_VERSION,
            flow_id: "flow-1".to_owned(),
            transport: TransparentTransport::Tcp,
            remote_host: "93.184.216.34".to_owned(),
            remote_port: 443,
            remote_hostname: Some("example.com".to_owned()),
            local_address: None,
            local_port: None,
            identity: SourceIdentityEvidence::default(),
        };
        assert!(meta.validate().is_ok());
        meta.protocol_version = 2;
        assert!(meta.validate().is_err());
        meta.protocol_version = TRANSPARENT_PROTOCOL_VERSION;
        meta.flow_id = "../etc".to_owned();
        assert!(meta.validate().is_err());
        meta.flow_id = "flow-1".to_owned();
        meta.remote_hostname = Some("bad host".to_owned());
        assert!(meta.validate().is_err());
        meta.remote_hostname = None;
        meta.identity.executable_path = Some("relative/path".to_owned());
        assert!(meta.identity.validate().is_err());
        meta.identity.executable_path = Some("/Applications/A.app/Contents/MacOS/A".to_owned());
        meta.identity.audit_token = Some("zz".repeat(32));
        assert!(meta.identity.validate().is_err());
        meta.identity.audit_token = Some("ab".repeat(32));
        assert!(meta.identity.validate().is_ok());
        // Bracketed IPv6 literal normalises to a bare host for ProxyTarget.
        meta.remote_host = "[2001:db8::1]".to_owned();
        assert_eq!(meta.target().unwrap().host, "2001:db8::1");
        // A hostname field on a numeric endpoint may be a system-cache reverse
        // hint rather than the requested domain; it must not route the flow.
        meta.remote_hostname = Some("cached.example".to_owned());
        assert_eq!(meta.target().unwrap().host, "2001:db8::1");
        // A genuine hostname endpoint is routed by the endpoint hostname.
        meta.remote_host = "connect.example".to_owned();
        meta.remote_hostname = Some("connect.example".to_owned());
        assert_eq!(meta.target().unwrap().host, "connect.example");
    }

    #[test]
    fn identity_sanitizer_bounds_and_filters_fields() {
        let identity = TransparentIdentity {
            app_keys: (0..20)
                .map(|index| format!("bundle:com.example.{index}"))
                .collect(),
            process_names: vec!["ok".to_owned(), "bad\nname".to_owned()],
            app_label: Some("bad\nlabel".to_owned()),
            process_pid: Some(0),
            executable_path: Some("/usr/bin/../bad".to_owned()),
        }
        .sanitized();
        assert_eq!(identity.app_keys.len(), 8);
        assert_eq!(identity.process_names, vec!["ok".to_owned()]);
        assert!(identity.app_label.is_none());
        assert!(identity.process_pid.is_none());
        assert!(identity.executable_path.is_none());
    }

    #[test]
    fn udp_error_frame_is_distinguishable_from_datagram_frame() {
        let error = encode_udp_error_frame("unsupported");
        assert_eq!(&error[4..6], &[0, 1]);
        assert!(decode_datagram_frame(&error[4..]).is_err());
        let frame =
            encode_datagram_frame(&ProxyTarget::new("127.0.0.1", 53).unwrap(), b"x").unwrap();
        assert_eq!(frame[4], 4);
    }
}
