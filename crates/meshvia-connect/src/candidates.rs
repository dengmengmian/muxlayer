//! Candidate discovery and RFC 5389 STUN binding.
//!
//! Candidates are connection metadata and are only published to the controller
//! for authenticated members of the same network. Loopback candidates are
//! included for local two-process tests and explicitly marked; they are not
//! evidence of cross-device connectivity.

use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;

use meshvia_types::{ErrorCode, MeshError};

use crate::wire::now_ms;

pub const CANDIDATE_TTL_MS: u64 = 5 * 60 * 1000;
pub const MAX_CANDIDATES: usize = 32;
pub const STUN_MAGIC_COOKIE: u32 = 0x2112_A442;
pub const STUN_BINDING_REQUEST: u16 = 0x0001;
pub const STUN_BINDING_SUCCESS: u16 = 0x0101;
pub const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
pub const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateKind {
    Host,
    ServerReflexive,
    Relay,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub kind: CandidateKind,
    pub address: SocketAddr,
    pub priority: u32,
    pub source: String,
    pub expires_at_ms: u64,
}

impl Candidate {
    pub fn validate(&self) -> Result<(), MeshError> {
        if self.address.port() == 0 {
            return Err(MeshError::with_context(
                ErrorCode::CandidateInvalid,
                "candidate port must not be zero",
            ));
        }
        let ip = self.address.ip();
        if ip.is_unspecified() || ip.is_multicast() {
            return Err(MeshError::with_context(
                ErrorCode::CandidateInvalid,
                "candidate address is unspecified or multicast",
            ));
        }
        if let IpAddr::V4(v4) = ip {
            if v4.is_broadcast() {
                return Err(MeshError::with_context(
                    ErrorCode::CandidateInvalid,
                    "candidate address is broadcast",
                ));
            }
        }
        if self.expires_at_ms <= now_ms() {
            return Err(MeshError::with_context(
                ErrorCode::CandidateInvalid,
                "candidate is already expired",
            ));
        }
        Ok(())
    }

    pub fn is_usable(&self) -> bool {
        self.expires_at_ms > now_ms() && self.validate().is_ok()
    }

    pub fn host(address: SocketAddr, source: impl Into<String>, priority: u32) -> Self {
        Self {
            kind: CandidateKind::Host,
            address,
            priority,
            source: source.into(),
            expires_at_ms: now_ms() + CANDIDATE_TTL_MS,
        }
    }

    pub fn server_reflexive(address: SocketAddr, source: impl Into<String>) -> Self {
        Self {
            kind: CandidateKind::ServerReflexive,
            address,
            priority: 200,
            source: source.into(),
            expires_at_ms: now_ms() + CANDIDATE_TTL_MS,
        }
    }
}

fn is_tunnel_interface(name: &str) -> bool {
    name.starts_with("utun")
}

/// Best-effort local candidates. The UDP socket binds an ephemeral port; every
/// local address that can carry UDP is paired with that port.
pub fn local_candidates(port: u16) -> Result<Vec<Candidate>, MeshError> {
    let interfaces = if_addrs::get_if_addrs().map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("enumerating interfaces failed: {error}"),
        )
    })?;
    let mut candidates = Vec::new();
    for interface in interfaces {
        if !interface.is_oper_up() {
            continue;
        }
        // Never advertise another VPN's tunnel address as a P1 underlay
        // candidate. Doing so would send path checks into that tunnel and
        // could disturb an unrelated VPN (including the P0 dev UTUN).
        if is_tunnel_interface(&interface.name) {
            continue;
        }
        let ip = interface.ip();
        if ip.is_unspecified() || ip.is_multicast() {
            continue;
        }
        if let IpAddr::V6(v6) = ip {
            // Link-local IPv6 needs a scope id; skip it rather than emit an
            // ambiguous candidate. ULA/global addresses are usable.
            // fe80::/10 link-local IPv6 needs a scope id; skip it rather than
            // emit an ambiguous candidate. (`is_unicast_link_local` is newer
            // than the workspace MSRV.)
            if (v6.segments()[0] & 0xffc0) == 0xfe80 {
                continue;
            }
        }
        let priority = if interface.is_loopback() {
            10
        } else if ip.is_ipv4() {
            100
        } else {
            90
        };
        let source = if interface.is_loopback() {
            format!("{}:loopback", interface.name)
        } else {
            interface.name.clone()
        };
        candidates.push(Candidate::host(SocketAddr::new(ip, port), source, priority));
    }
    candidates.sort_by(|left, right| {
        right
            .priority
            .cmp(&left.priority)
            .then_with(|| left.address.to_string().cmp(&right.address.to_string()))
    });
    candidates.dedup_by(|left, right| left.address == right.address);
    candidates.truncate(MAX_CANDIDATES);
    Ok(candidates)
}

/// Candidates for a socket that is pinned to one interface. A wildcard
/// socket may advertise every physical address; a bound socket must not,
/// because frames sent from it can only leave through the bound interface.
pub fn local_candidates_for_interface(
    port: u16,
    interface: Option<&str>,
) -> Result<Vec<Candidate>, MeshError> {
    let candidates = local_candidates(port)?;
    match interface {
        None => Ok(candidates),
        Some(name) => Ok(candidates
            .into_iter()
            .filter(|candidate| candidate.source == name)
            .collect()),
    }
}

pub fn merge_candidates(into: &mut Vec<Candidate>, extra: impl IntoIterator<Item = Candidate>) {
    for candidate in extra {
        if candidate.validate().is_err() {
            continue;
        }
        if let Some(existing) = into.iter_mut().find(|existing| {
            existing.address == candidate.address && existing.kind == candidate.kind
        }) {
            if candidate.expires_at_ms > existing.expires_at_ms {
                *existing = candidate;
            }
        } else if into.len() < MAX_CANDIDATES {
            into.push(candidate);
        }
    }
}

/// Builds an RFC 5389 Binding request with an explicit transaction id. A live
/// session uses this to re-discover its server-reflexive mapping without
/// blocking its receive loop.
pub fn stun_binding_request(transaction: [u8; 12]) -> [u8; 20] {
    let mut request = [0u8; 20];
    request[0..2].copy_from_slice(&STUN_BINDING_REQUEST.to_be_bytes());
    request[2..4].copy_from_slice(&0u16.to_be_bytes());
    request[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
    request[8..20].copy_from_slice(&transaction);
    request
}

/// Parses a Binding success response for a known transaction. A response with
/// another transaction id is ignored (`Ok(None)`), as required for concurrent
/// STUN traffic on a shared session socket.
pub fn parse_stun_binding_response(
    bytes: &[u8],
    transaction: &[u8; 12],
) -> Result<Option<SocketAddr>, MeshError> {
    parse_stun_response(bytes, transaction)
}

/// RFC 5389 Binding request over the supplied UDP socket. Returns the XOR-MAPPED
/// (or legacy MAPPED) address reported by the server.
pub async fn stun_mapping(
    server: &str,
    socket: &UdpSocket,
    timeout: Duration,
) -> Result<SocketAddr, MeshError> {
    let mut resolved = tokio::net::lookup_host(server).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::ControllerUnavailable,
            format!("resolving STUN server {server} failed: {error}"),
        )
    })?;
    let server_address = resolved.next().ok_or_else(|| {
        MeshError::with_context(
            ErrorCode::ControllerUnavailable,
            format!("STUN server {server} resolved to no address"),
        )
    })?;

    let mut transaction = [0u8; 12];
    getrandom::fill(&mut transaction).expect("OS randomness");
    let request = stun_binding_request(transaction);
    socket
        .send_to(&request, server_address)
        .await
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::ControllerUnavailable,
                format!("sending STUN request failed: {error}"),
            )
        })?;

    let deadline = tokio::time::Instant::now() + timeout;
    let mut buffer = [0u8; 1500];
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(MeshError::with_context(
                ErrorCode::ConnectionTimeout,
                "STUN binding timed out",
            ));
        }
        let received = tokio::time::timeout(remaining, socket.recv_from(&mut buffer)).await;
        let (length, from) = match received {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("receiving STUN response failed: {error}"),
                ));
            }
            Err(_) => {
                return Err(MeshError::with_context(
                    ErrorCode::ConnectionTimeout,
                    "STUN binding timed out",
                ));
            }
        };
        if from != server_address {
            continue;
        }
        match parse_stun_response(&buffer[..length], &transaction) {
            Ok(Some(address)) => return Ok(address),
            Ok(None) => continue,
            Err(error) => return Err(error),
        }
    }
}

fn parse_stun_response(
    bytes: &[u8],
    transaction: &[u8; 12],
) -> Result<Option<SocketAddr>, MeshError> {
    if bytes.len() < 20 {
        return Err(MeshError::with_context(
            ErrorCode::CandidateInvalid,
            "STUN response is shorter than its header",
        ));
    }
    let message_type = u16::from_be_bytes([bytes[0], bytes[1]]);
    let length = u16::from_be_bytes([bytes[2], bytes[3]]) as usize;
    if bytes.len() < 20 + length {
        return Err(MeshError::with_context(
            ErrorCode::CandidateInvalid,
            "STUN response length is truncated",
        ));
    }
    if message_type != STUN_BINDING_SUCCESS {
        return Ok(None);
    }
    if u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) != STUN_MAGIC_COOKIE {
        return Err(MeshError::with_context(
            ErrorCode::CandidateInvalid,
            "STUN response magic cookie mismatch",
        ));
    }
    if &bytes[8..20] != transaction {
        return Ok(None);
    }
    let mut offset = 20;
    let end = 20 + length;
    let mut mapped = None;
    let mut xor_mapped = None;
    while offset + 4 <= end {
        let attribute_type = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]);
        let attribute_length = u16::from_be_bytes([bytes[offset + 2], bytes[offset + 3]]) as usize;
        offset += 4;
        if offset + attribute_length > end {
            return Err(MeshError::with_context(
                ErrorCode::CandidateInvalid,
                "STUN attribute length is truncated",
            ));
        }
        let value = &bytes[offset..offset + attribute_length];
        if attribute_type == ATTR_XOR_MAPPED_ADDRESS {
            xor_mapped = parse_stun_address(value, Some(transaction))?;
        } else if attribute_type == ATTR_MAPPED_ADDRESS {
            mapped = parse_stun_address(value, None)?;
        }
        offset += attribute_length;
        offset = (offset + 3) & !3;
    }
    Ok(xor_mapped.or(mapped))
}

fn parse_stun_address(
    value: &[u8],
    xor: Option<&[u8; 12]>,
) -> Result<Option<SocketAddr>, MeshError> {
    if value.len() < 8 {
        return Ok(None);
    }
    let family = value[1];
    let mut port = u16::from_be_bytes([value[2], value[3]]);
    if xor.is_some() {
        port ^= (STUN_MAGIC_COOKIE >> 16) as u16;
    }
    match family {
        0x01 if value.len() >= 8 => {
            let mut address = [0u8; 4];
            address.copy_from_slice(&value[4..8]);
            if xor.is_some() {
                let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
                for index in 0..4 {
                    address[index] ^= cookie[index];
                }
            }
            Ok(Some(SocketAddr::new(IpAddr::V4(address.into()), port)))
        }
        0x02 if value.len() >= 20 => {
            let mut address = [0u8; 16];
            address.copy_from_slice(&value[4..20]);
            if let Some(transaction) = xor {
                let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
                for index in 0..4 {
                    address[index] ^= cookie[index];
                }
                for index in 0..12 {
                    address[4 + index] ^= transaction[index];
                }
            }
            Ok(Some(SocketAddr::new(
                IpAddr::V6(Ipv6Addr::from(address)),
                port,
            )))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn vpn_tunnel_interfaces_are_not_advertised() {
        assert!(super::is_tunnel_interface("utun6"));
        assert!(!super::is_tunnel_interface("en0"));
        assert!(!super::is_tunnel_interface("lo0"));
    }

    use super::*;

    #[test]
    fn local_candidates_are_valid_and_unique() {
        let candidates = local_candidates(4242).unwrap();
        assert!(!candidates.is_empty());
        for candidate in &candidates {
            candidate.validate().unwrap();
            assert_eq!(candidate.address.port(), 4242);
        }
        let mut addresses: Vec<_> = candidates
            .iter()
            .map(|candidate| candidate.address)
            .collect();
        addresses.sort();
        addresses.dedup();
        assert_eq!(addresses.len(), candidates.len());
    }

    #[test]
    fn invalid_candidates_are_rejected_or_merged() {
        let mut candidates = Vec::new();
        merge_candidates(
            &mut candidates,
            [Candidate::host("127.0.0.1:4000".parse().unwrap(), "lo", 10)],
        );
        assert_eq!(candidates.len(), 1);
        merge_candidates(
            &mut candidates,
            [Candidate::host("127.0.0.1:4000".parse().unwrap(), "lo", 10)],
        );
        assert_eq!(candidates.len(), 1);
        let mut invalid = Candidate::host("0.0.0.0:4000".parse().unwrap(), "bad", 1);
        invalid.kind = CandidateKind::Host;
        assert!(invalid.validate().is_err());
    }

    #[tokio::test]
    async fn stun_parser_accepts_xor_mapped_ipv4() {
        let transaction = [3u8; 12];
        let mut packet = vec![0u8; 20];
        packet[0..2].copy_from_slice(&STUN_BINDING_SUCCESS.to_be_bytes());
        packet[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
        packet[8..20].copy_from_slice(&transaction);
        let mut attribute = Vec::new();
        attribute.extend_from_slice(&ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
        attribute.extend_from_slice(&8u16.to_be_bytes());
        attribute.push(0);
        attribute.push(0x01);
        let port = 5555u16 ^ ((STUN_MAGIC_COOKIE >> 16) as u16);
        attribute.extend_from_slice(&port.to_be_bytes());
        let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
        attribute.extend_from_slice(&[203 ^ cookie[0], cookie[1], 113 ^ cookie[2], 7 ^ cookie[3]]);
        packet[2..4].copy_from_slice(&(attribute.len() as u16).to_be_bytes());
        packet.extend_from_slice(&attribute);
        let address = parse_stun_response(&packet, &transaction).unwrap().unwrap();
        assert_eq!(address, "203.0.113.7:5555".parse().unwrap());
    }

    #[tokio::test]
    async fn stun_client_round_trips_against_a_local_responder() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let server_address = server.local_addr().unwrap();
        let responder = tokio::spawn(async move {
            let mut request = [0u8; 1500];
            let (length, from) = server.recv_from(&mut request).await.unwrap();
            assert!(length >= 20);
            let transaction: [u8; 12] = request[8..20].try_into().unwrap();
            let mapping = from;
            let mut packet = vec![0u8; 20];
            packet[0..2].copy_from_slice(&STUN_BINDING_SUCCESS.to_be_bytes());
            packet[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
            packet[8..20].copy_from_slice(&transaction);
            let mut attribute = Vec::new();
            attribute.extend_from_slice(&ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
            attribute.extend_from_slice(&8u16.to_be_bytes());
            attribute.push(0);
            attribute.push(0x01);
            attribute.extend_from_slice(
                &((mapping.port() ^ ((STUN_MAGIC_COOKIE >> 16) as u16)).to_be_bytes()),
            );
            let cookie = STUN_MAGIC_COOKIE.to_be_bytes();
            if let IpAddr::V4(ip) = mapping.ip() {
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
            server.send_to(&packet, from).await.unwrap();
        });
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client_address = client.local_addr().unwrap();
        let mapping = stun_mapping(&server_address.to_string(), &client, Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(mapping, client_address);
        responder.await.unwrap();
    }
}
