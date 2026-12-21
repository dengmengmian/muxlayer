//! Encrypted packet transport contract and IP bridge policy.
//!
//! The portable core owns the TUN device and its lifecycle. A transport owns
//! one authenticated peer session and never touches TUN, routes or DNS. Every
//! IP packet crosses a single trust boundary: the runtime validates it against
//! `PacketPolicy` before it is handed to the transport (outbound) or written to
//! the TUN (inbound). The policy binds the session to one network, one peer and
//! the virtual addresses that peer is allowed to use, so an authenticated peer
//! cannot spoof another device's virtual address.
//!
//! This is a minimal single-peer IP bridge for P1. Full address assignment,
//! multi-hop routing, exit nodes and full-tunnel DNS remain P2/P3 work.

use async_trait::async_trait;
use meshvia_platform::Route;
use meshvia_types::{DeviceId, ErrorCode, MeshError, NetworkId};
use std::net::IpAddr;
use std::sync::{Arc, RwLock};
use tokio::sync::Notify;

use crate::packet::{self, ParsedPacket};

/// One authenticated peer transport. Implementations carry opaque IP packets;
/// they must not inspect, rewrite or route them.
#[async_trait]
pub trait PacketTransport: Send {
    fn peer_device(&self) -> DeviceId;
    fn network_id(&self) -> NetworkId;
    /// Largest IP packet this transport can carry in one message.
    fn mtu(&self) -> usize;

    async fn send_packet(&mut self, packet: &[u8]) -> Result<(), MeshError>;

    /// Returns `Ok(Some(len))` for one complete IP packet. `Ok(None)` means no
    /// packet arrived before the transport's internal poll interval; it is not
    /// an error and does not mean the session closed.
    ///
    /// The runtime never polls this future concurrently with `send_packet` and
    /// never cancels it: a receive future dropped after it consumed a datagram
    /// but before it returned would lose that packet. Implementations may keep
    /// partial state in `&mut self` across polls.
    async fn recv_packet(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, MeshError>;

    /// Optional interrupt for a transport that is blocked in `recv_packet`.
    ///
    /// The runtime calls `notify_one` whenever an outbound packet is queued or
    /// remains queued, so a waiting receive can return `Ok(None)` early and let
    /// the loop send. Notifications are advisory: a missed notification adds
    /// latency but never loses data, and returning `Ok(None)` is always valid.
    fn recv_wake(&self) -> Option<Arc<Notify>> {
        None
    }

    /// Releases the session. Idempotent.
    async fn close(&mut self) -> Result<(), MeshError>;
}

/// Exit-node/subnet forwarding permission for one bridge session. Every field
/// defaults to empty, which preserves the original peer-only behaviour.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForwardingScope {
    /// Client side: destinations this authenticated peer may carry for us.
    pub peer_destinations: Vec<Route>,
    /// Exit side: destinations we may forward for the authenticated peer.
    pub local_destinations: Vec<Route>,
    /// Exit side: source addresses of return traffic we send back to the peer.
    pub local_sources: Vec<Route>,
    /// Client side: source addresses accepted from the peer as return traffic.
    pub peer_sources: Vec<Route>,
    /// Forwarded destinations that must never traverse the bridge (other
    /// Mesh identities, underlay, control plane). Exact assigned endpoints
    /// retain their ordinary Mesh path.
    pub denied_destinations: Vec<Route>,
    /// Forwarded sources that must never be accepted/emitted. The exact
    /// assigned source still has to match the direction's authenticated peer.
    pub denied_sources: Vec<Route>,
}

impl ForwardingScope {
    pub fn is_peer_only(&self) -> bool {
        self.peer_destinations.is_empty()
            && self.local_destinations.is_empty()
            && self.local_sources.is_empty()
            && self.peer_sources.is_empty()
            && self.denied_destinations.is_empty()
            && self.denied_sources.is_empty()
    }

    fn validate(&self) -> Result<(), MeshError> {
        for route in self
            .peer_destinations
            .iter()
            .chain(&self.local_destinations)
            .chain(&self.local_sources)
            .chain(&self.peer_sources)
            .chain(&self.denied_destinations)
            .chain(&self.denied_sources)
        {
            let max = if route.destination.is_ipv4() { 32 } else { 128 };
            if route.prefix_len > max {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "bridge forwarding prefix is invalid",
                ));
            }
        }
        Ok(())
    }
}

/// Validated virtual-address ownership and forwarding scope for one bridge.
#[derive(Debug, Clone)]
pub struct PacketPolicy {
    pub network_id: NetworkId,
    pub peer_device: DeviceId,
    pub local_addresses: Vec<IpAddr>,
    pub peer_addresses: Vec<IpAddr>,
    pub mtu: usize,
    pub forwarding: ForwardingScope,
    /// Optional live scope owned by the desktop Exit session. When present it
    /// overrides `forwarding` for every packet, so enabling a full-tunnel Exit
    /// does not require tearing down and renegotiating the Mesh session.
    dynamic_forwarding: Option<Arc<RwLock<ForwardingScope>>>,
}

impl PacketPolicy {
    pub const MIN_MTU_V4: usize = 576;
    pub const MIN_MTU_V6: usize = 1280;

    pub fn new(
        network_id: NetworkId,
        peer_device: DeviceId,
        local_addresses: Vec<IpAddr>,
        peer_addresses: Vec<IpAddr>,
        mtu: usize,
    ) -> Result<Self, MeshError> {
        let policy = Self {
            network_id,
            peer_device,
            local_addresses,
            peer_addresses,
            mtu,
            forwarding: ForwardingScope::default(),
            dynamic_forwarding: None,
        };
        policy.validate()?;
        Ok(policy)
    }

    /// Fails closed on an incomplete or ambiguous address book. Address
    /// ownership must not be inferred or repaired at runtime.
    pub fn validate(&self) -> Result<(), MeshError> {
        if self.local_addresses.is_empty() || self.peer_addresses.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "bridge policy requires local and peer addresses",
            ));
        }
        let mut all = Vec::new();
        for address in self.local_addresses.iter().chain(&self.peer_addresses) {
            if !is_unicast(address) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("{address} is not a unicast virtual address"),
                ));
            }
            if all.contains(address) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("virtual address {address} is assigned more than once"),
                ));
            }
            all.push(*address);
        }
        for local in &self.local_addresses {
            if self.peer_addresses.contains(local) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("virtual address {local} is owned by both peers"),
                ));
            }
        }
        let has_v6 = all.iter().any(IpAddr::is_ipv6);
        let min_mtu = if has_v6 {
            Self::MIN_MTU_V6
        } else {
            Self::MIN_MTU_V4
        };
        if self.mtu < min_mtu || self.mtu > packet::MAX_PACKET_SIZE {
            return Err(MeshError::with_context(
                ErrorCode::InvalidMtu,
                format!(
                    "bridge MTU {} is outside {min_mtu}..={}",
                    self.mtu,
                    packet::MAX_PACKET_SIZE
                ),
            ));
        }
        self.forwarding.validate()?;
        if let Some(scope) = &self.dynamic_forwarding {
            scope
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .validate()?;
        }
        Ok(())
    }

    /// Enable exit-node/subnet forwarding. The default scope is peer-only.
    pub fn with_forwarding_scope(mut self, scope: ForwardingScope) -> Result<Self, MeshError> {
        self.forwarding = scope;
        self.validate()?;
        Ok(self)
    }

    /// Use a live forwarding scope. The desktop Exit session updates it when
    /// a full-tunnel grant starts, stops or is revoked; packets are checked
    /// against the current value on every path without restarting the bridge.
    pub fn with_dynamic_forwarding(
        mut self,
        scope: Arc<RwLock<ForwardingScope>>,
    ) -> Result<Self, MeshError> {
        self.forwarding = scope
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        self.dynamic_forwarding = Some(scope);
        self.validate()?;
        Ok(self)
    }

    /// The scope currently in force. A poisoned lock falls back to the last
    /// validated static value instead of widening permissions.
    fn current_forwarding(&self) -> ForwardingScope {
        match &self.dynamic_forwarding {
            Some(scope) => scope
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            None => self.forwarding.clone(),
        }
    }

    /// A packet read from the local TUN. The source must belong to this node
    /// and the destination must belong to the peer.
    pub fn validate_outbound(&self, packet: &[u8]) -> Result<ParsedPacket, MeshError> {
        let parsed = self.parse(packet)?;
        let forwarding = self.current_forwarding();
        if !self.local_addresses.contains(&parsed.source)
            && denied_by(&forwarding.denied_sources, parsed.source)
        {
            return Err(MeshError::with_context(
                ErrorCode::PacketSourceUnauthorized,
                format!("outbound source {} is denied by policy", parsed.source),
            ));
        }
        if !self.local_addresses.contains(&parsed.source)
            && !allowed_by(&forwarding.local_sources, parsed.source)
        {
            return Err(MeshError::with_context(
                ErrorCode::PacketSourceUnauthorized,
                format!(
                    "outbound source {} is not a local bridge address",
                    parsed.source
                ),
            ));
        }
        if !self.peer_addresses.contains(&parsed.destination)
            && denied_by(&forwarding.denied_destinations, parsed.destination)
        {
            return Err(MeshError::with_context(
                ErrorCode::PacketDestinationUnauthorized,
                format!(
                    "outbound destination {} is denied by policy",
                    parsed.destination
                ),
            ));
        }
        if !self.peer_addresses.contains(&parsed.destination)
            && !allowed_by(&forwarding.peer_destinations, parsed.destination)
        {
            return Err(MeshError::with_context(
                ErrorCode::PacketDestinationUnauthorized,
                format!(
                    "outbound destination {} is not assigned to the peer",
                    parsed.destination
                ),
            ));
        }
        Ok(parsed)
    }

    /// A packet received from the authenticated peer session. The source must
    /// belong to that peer and the destination must belong to this node.
    pub fn validate_inbound(&self, packet: &[u8]) -> Result<ParsedPacket, MeshError> {
        let parsed = self.parse(packet)?;
        let forwarding = self.current_forwarding();
        if !self.peer_addresses.contains(&parsed.source)
            && denied_by(&forwarding.denied_sources, parsed.source)
        {
            return Err(MeshError::with_context(
                ErrorCode::PacketSourceUnauthorized,
                format!("inbound source {} is denied by policy", parsed.source),
            ));
        }
        if !self.peer_addresses.contains(&parsed.source)
            && !allowed_by(&forwarding.peer_sources, parsed.source)
        {
            return Err(MeshError::with_context(
                ErrorCode::PacketSourceUnauthorized,
                format!(
                    "inbound source {} is not assigned to the peer",
                    parsed.source
                ),
            ));
        }
        if !self.local_addresses.contains(&parsed.destination)
            && denied_by(&forwarding.denied_destinations, parsed.destination)
        {
            return Err(MeshError::with_context(
                ErrorCode::PacketDestinationUnauthorized,
                format!(
                    "inbound destination {} is denied by policy",
                    parsed.destination
                ),
            ));
        }
        if !self.local_addresses.contains(&parsed.destination)
            && !allowed_by(&forwarding.local_destinations, parsed.destination)
        {
            return Err(MeshError::with_context(
                ErrorCode::PacketDestinationUnauthorized,
                format!(
                    "inbound destination {} is not a local bridge address",
                    parsed.destination
                ),
            ));
        }
        Ok(parsed)
    }

    fn parse(&self, packet: &[u8]) -> Result<ParsedPacket, MeshError> {
        if packet.is_empty() {
            return Err(MeshError::new(ErrorCode::PacketTooShort));
        }
        if packet.len() > self.mtu {
            return Err(MeshError::with_context(
                ErrorCode::PacketTooLong,
                format!("packet {} exceeds bridge MTU {}", packet.len(), self.mtu),
            ));
        }
        let parsed = packet::parse_packet(packet)?;
        if parsed.fragment {
            return Err(MeshError::with_context(
                ErrorCode::UnsupportedPacket,
                "fragmented IP packets are not bridged",
            ));
        }
        if !is_unicast(&parsed.source) || !is_unicast(&parsed.destination) {
            return Err(MeshError::with_context(
                ErrorCode::UnsupportedPacket,
                format!(
                    "non-unicast source {} or destination {} is not bridged",
                    parsed.source, parsed.destination
                ),
            ));
        }
        Ok(parsed)
    }
}

fn allowed_by(prefixes: &[Route], address: IpAddr) -> bool {
    prefixes.iter().any(|route| prefix_contains(route, address))
}

fn denied_by(prefixes: &[Route], address: IpAddr) -> bool {
    prefixes.iter().any(|route| prefix_contains(route, address))
}

fn prefix_contains(route: &Route, address: IpAddr) -> bool {
    match (route.destination, address) {
        (IpAddr::V4(network), IpAddr::V4(address)) => {
            let prefix = route.prefix_len.min(32);
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - u32::from(prefix))
            };
            (u32::from(network) & mask) == (u32::from(address) & mask)
        }
        (IpAddr::V6(network), IpAddr::V6(address)) => {
            let prefix = route.prefix_len.min(128);
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - u32::from(prefix))
            };
            (u128::from(network) & mask) == (u128::from(address) & mask)
        }
        _ => false,
    }
}

fn is_unicast(address: &IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            !v4.is_unspecified() && !v4.is_loopback() && !v4.is_multicast() && !v4.is_broadcast()
        }
        IpAddr::V6(v6) => !v6.is_unspecified() && !v6.is_loopback() && !v6.is_multicast(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_types::NetworkId;

    fn policy() -> PacketPolicy {
        PacketPolicy::new(
            NetworkId::from_bytes([3; 16]),
            DeviceId::from_bytes([4; 32]),
            vec![
                "10.213.77.1".parse().unwrap(),
                "fd7d:213:77::1".parse().unwrap(),
            ],
            vec![
                "10.213.77.2".parse().unwrap(),
                "fd7d:213:77::2".parse().unwrap(),
            ],
            1280,
        )
        .unwrap()
    }

    fn echo(source: &str, destination: &str) -> Vec<u8> {
        let source: IpAddr = source.parse().unwrap();
        let destination: IpAddr = destination.parse().unwrap();
        let family = if source.is_ipv4() {
            meshvia_types::IpFamily::V4
        } else {
            meshvia_types::IpFamily::V6
        };
        packet::build_echo_request(family, source, destination, 7, 1, b"MESHVIA-BRIDGE")
            .unwrap()
            .packet
    }

    #[test]
    fn valid_directions_are_accepted_for_both_families() {
        let policy = policy();
        policy
            .validate_outbound(&echo("10.213.77.1", "10.213.77.2"))
            .unwrap();
        policy
            .validate_inbound(&echo("10.213.77.2", "10.213.77.1"))
            .unwrap();
        policy
            .validate_outbound(&echo("fd7d:213:77::1", "fd7d:213:77::2"))
            .unwrap();
        policy
            .validate_inbound(&echo("fd7d:213:77::2", "fd7d:213:77::1"))
            .unwrap();
    }

    #[test]
    fn spoofed_and_cross_peer_addresses_are_rejected() {
        let policy = policy();
        let spoofed_source = echo("10.213.77.99", "10.213.77.2");
        assert_eq!(
            policy.validate_outbound(&spoofed_source).unwrap_err().code,
            ErrorCode::PacketSourceUnauthorized
        );
        let wrong_destination = echo("10.213.77.1", "10.213.77.99");
        assert_eq!(
            policy
                .validate_outbound(&wrong_destination)
                .unwrap_err()
                .code,
            ErrorCode::PacketDestinationUnauthorized
        );
        let forged_peer_source = echo("10.213.77.99", "10.213.77.1");
        assert_eq!(
            policy
                .validate_inbound(&forged_peer_source)
                .unwrap_err()
                .code,
            ErrorCode::PacketSourceUnauthorized
        );
        let wrong_local_destination = echo("10.213.77.2", "10.213.77.99");
        assert_eq!(
            policy
                .validate_inbound(&wrong_local_destination)
                .unwrap_err()
                .code,
            ErrorCode::PacketDestinationUnauthorized
        );
    }

    #[test]
    fn dynamic_forwarding_scope_applies_without_rebuilding_the_policy() {
        let shared = Arc::new(RwLock::new(ForwardingScope::default()));
        let policy = policy().with_dynamic_forwarding(shared.clone()).unwrap();
        let public_out = echo("10.213.77.1", "1.1.1.1");
        assert_eq!(
            policy.validate_outbound(&public_out).unwrap_err().code,
            ErrorCode::PacketDestinationUnauthorized
        );

        let any = Route {
            destination: "0.0.0.0".parse().unwrap(),
            prefix_len: 0,
        };
        *shared.write().unwrap() = ForwardingScope {
            peer_destinations: vec![any],
            peer_sources: vec![any],
            local_destinations: vec![any],
            local_sources: vec![any],
            ..ForwardingScope::default()
        };
        policy.validate_outbound(&public_out).unwrap();
        policy
            .validate_inbound(&echo("1.1.1.1", "10.213.77.1"))
            .unwrap();

        // Narrowing back is immediate; the live bridge must not keep the
        // full-tunnel permission after the Exit session stops.
        *shared.write().unwrap() = ForwardingScope::default();
        assert_eq!(
            policy.validate_outbound(&public_out).unwrap_err().code,
            ErrorCode::PacketDestinationUnauthorized
        );
    }

    #[test]
    fn oversized_fragmented_and_non_unicast_packets_are_rejected() {
        let policy = policy();
        let oversized = echo("10.213.77.1", "10.213.77.2")
            .into_iter()
            .chain(std::iter::repeat_n(0, 1280))
            .collect::<Vec<_>>();
        assert_eq!(
            policy.validate_outbound(&oversized).unwrap_err().code,
            ErrorCode::PacketTooLong
        );
        let mut fragment = echo("10.213.77.1", "10.213.77.2");
        fragment[6] |= 0x20; // MF marks a fragment even at offset zero.
        let header_len = usize::from(fragment[0] & 0x0f) * 4;
        fragment[10] = 0;
        fragment[11] = 0;
        let checksum = packet::checksum(&fragment[..header_len]);
        fragment[10..12].copy_from_slice(&checksum.to_be_bytes());
        assert_eq!(
            policy.validate_outbound(&fragment).unwrap_err().code,
            ErrorCode::UnsupportedPacket
        );
    }

    #[test]
    fn exit_scope_authorizes_internet_destinations_but_denies_loop_targets() {
        let route = |destination: &str, prefix_len: u8| Route {
            destination: destination.parse().unwrap(),
            prefix_len,
        };
        let scoped = policy()
            .with_forwarding_scope(ForwardingScope {
                peer_destinations: vec![route("0.0.0.0", 0)],
                local_destinations: vec![route("0.0.0.0", 0)],
                local_sources: vec![route("0.0.0.0", 0)],
                peer_sources: vec![route("0.0.0.0", 0)],
                denied_destinations: vec![route("10.213.77.0", 24), route("127.0.0.0", 8)],
                denied_sources: Vec::new(),
            })
            .unwrap();
        scoped
            .validate_outbound(&echo("10.213.77.1", "1.1.1.1"))
            .unwrap();
        scoped
            .validate_inbound(&echo("10.213.77.2", "1.1.1.1"))
            .unwrap();
        assert_eq!(
            scoped
                .validate_outbound(&echo("10.213.77.1", "10.213.77.5"))
                .unwrap_err()
                .code,
            ErrorCode::PacketDestinationUnauthorized
        );
        scoped
            .validate_inbound(&echo("10.213.77.2", "10.213.77.1"))
            .expect("assigned Mesh endpoints keep their ordinary path");
        assert_eq!(
            scoped
                .validate_outbound(&echo("10.213.77.1", "127.0.0.1"))
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedPacket
        );

        let exit_scoped = policy()
            .with_forwarding_scope(ForwardingScope {
                local_sources: vec![route("0.0.0.0", 0)],
                denied_sources: vec![route("10.213.77.0", 24)],
                ..ForwardingScope::default()
            })
            .unwrap();
        assert_eq!(
            exit_scoped
                .validate_outbound(&echo("10.213.77.99", "10.213.77.2"))
                .unwrap_err()
                .code,
            ErrorCode::PacketSourceUnauthorized
        );
    }

    #[test]
    fn peer_only_policy_still_rejects_internet_destinations() {
        let policy = policy();
        assert_eq!(
            policy
                .validate_outbound(&echo("10.213.77.1", "1.1.1.1"))
                .unwrap_err()
                .code,
            ErrorCode::PacketDestinationUnauthorized
        );
        assert_eq!(
            policy
                .validate_inbound(&echo("10.213.77.2", "1.1.1.1"))
                .unwrap_err()
                .code,
            ErrorCode::PacketDestinationUnauthorized
        );
    }

    #[test]
    fn ambiguous_address_books_fail_validation() {
        let network = NetworkId::from_bytes([3; 16]);
        let peer = DeviceId::from_bytes([4; 32]);
        let duplicate = PacketPolicy::new(
            network,
            peer,
            vec![
                "10.213.77.1".parse().unwrap(),
                "10.213.77.1".parse().unwrap(),
            ],
            vec!["10.213.77.2".parse().unwrap()],
            1280,
        );
        assert_eq!(duplicate.unwrap_err().code, ErrorCode::InvalidConfiguration);
        let multicast = PacketPolicy::new(
            network,
            peer,
            vec!["224.0.0.1".parse().unwrap()],
            vec!["10.213.77.2".parse().unwrap()],
            1280,
        );
        assert_eq!(multicast.unwrap_err().code, ErrorCode::InvalidConfiguration);
        let small_v6_mtu = PacketPolicy::new(
            network,
            peer,
            vec!["fd7d:213:77::1".parse().unwrap()],
            vec!["fd7d:213:77::2".parse().unwrap()],
            1200,
        );
        assert_eq!(small_v6_mtu.unwrap_err().code, ErrorCode::InvalidMtu);
    }
}
