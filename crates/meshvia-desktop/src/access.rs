//! Inbound Remote access policy shared by the session supervisor and the
//! bridge's packet filter.
//!
//! The policy is derived from the persisted `DesktopConfig` and deliberately
//! fails closed: a peer that is not in a local trust record gets no inbound
//! service, and turning the master switch off closes every service even if a
//! per-device grant still exists. The bridge consults this policy for every
//! inbound packet, so authorization is not a UI-only check.

use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use meshvia_connect::identity::DeviceId;
use meshvia_core::packet::ParsedPacket;
use meshvia_session::bridge::InboundPacketFilter;
use meshvia_types::NetworkId;

use crate::config::{
    DesktopConfig, InboundRemotePolicy, RemoteGrant, RemoteService, TrustedDevice,
};

/// SSH carries both the terminal and SFTP, so this filter cannot distinguish
/// Terminal from Files at the packet layer. The UI and documentation state
/// that limitation explicitly.
pub const SSH_PORT: u16 = 22;
/// macOS Screen Sharing / VNC.
pub const SCREEN_SHARING_PORT: u16 = 5900;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone, Debug, Default)]
struct AccessSnapshot {
    trusted: Vec<TrustedDevice>,
    inbound: InboundRemotePolicy,
    grants: Vec<RemoteGrant>,
}

/// Cheap-to-clone shared view of the local access decisions. `update` is
/// called after every configuration change that affects trust or Remote
/// authorization; bridge filters read the same snapshot synchronously.
#[derive(Clone, Debug, Default)]
pub struct AccessPolicy {
    inner: Arc<RwLock<AccessSnapshot>>,
}

impl AccessPolicy {
    pub fn from_config(config: &DesktopConfig) -> Self {
        let policy = Self::default();
        policy.update(config);
        policy
    }

    pub fn update(&self, config: &DesktopConfig) {
        let snapshot = AccessSnapshot {
            trusted: config.trusted_devices.clone(),
            inbound: config.inbound_remote,
            grants: config.remote_grants.clone(),
        };
        *self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = snapshot;
    }

    /// Trust is bound to the network, device id and long-term identity key.
    /// A renamed or re-addressed device is still trusted only if its key is
    /// unchanged.
    pub fn is_trusted(&self, network: NetworkId, device: DeviceId, identity_public: &str) -> bool {
        let snapshot = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        snapshot.trusted.iter().any(|trusted| {
            trusted.network_id == network
                && trusted.device_id == device
                && trusted
                    .identity_public
                    .eq_ignore_ascii_case(identity_public)
        })
    }

    fn trusted_device(&self, network: NetworkId, device: DeviceId) -> bool {
        let snapshot = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        snapshot
            .trusted
            .iter()
            .any(|trusted| trusted.network_id == network && trusted.device_id == device)
    }

    fn service_from_global(snapshot: &AccessSnapshot, service: RemoteService) -> bool {
        if !snapshot.inbound.allow_trusted {
            return false;
        }
        match service {
            RemoteService::Terminal => snapshot.inbound.terminal,
            RemoteService::Files => snapshot.inbound.files,
            RemoteService::Desktop => snapshot.inbound.desktop,
        }
    }

    fn service_from_grant(
        snapshot: &AccessSnapshot,
        device: DeviceId,
        service: RemoteService,
        now: u64,
    ) -> bool {
        snapshot.grants.iter().any(|grant| {
            grant.device_id == device && grant.service == service && grant.expires_at_ms > now
        })
    }

    /// The services this Mac offers to `device`. The master switch
    /// (`allow_trusted`) is authoritative; the per-service global flags and
    /// explicit per-device grants are additive reasons to allow a service.
    pub fn allowed_services(
        &self,
        network: NetworkId,
        device: DeviceId,
        now: u64,
    ) -> Vec<RemoteService> {
        if !self.trusted_device(network, device) {
            return Vec::new();
        }
        let snapshot = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !snapshot.inbound.allow_trusted {
            return Vec::new();
        }
        [
            RemoteService::Terminal,
            RemoteService::Files,
            RemoteService::Desktop,
        ]
        .into_iter()
        .filter(|service| {
            Self::service_from_global(&snapshot, *service)
                || Self::service_from_grant(&snapshot, device, *service, now)
        })
        .collect()
    }

    /// TCP destination ports permitted from `device` into this Mac. ICMP is
    /// handled separately and is always permitted for reachability.
    pub fn allowed_tcp_ports(
        &self,
        network: NetworkId,
        device: DeviceId,
        now: u64,
    ) -> BTreeSet<u16> {
        let services = self.allowed_services(network, device, now);
        let mut ports = BTreeSet::new();
        if services
            .iter()
            .any(|service| matches!(service, RemoteService::Terminal | RemoteService::Files))
        {
            ports.insert(SSH_PORT);
        }
        if services.contains(&RemoteService::Desktop) {
            ports.insert(SCREEN_SHARING_PORT);
        }
        ports
    }

    /// Build the bridge ingress filter for one authenticated peer.
    pub fn peer_filter(
        self: &Arc<Self>,
        network: NetworkId,
        peer: DeviceId,
    ) -> Arc<dyn InboundPacketFilter> {
        self.peer_filter_with_addresses(network, peer, Vec::new())
    }

    /// PacketPolicy has already checked the active grant's forwarding scope.
    /// Keep local Remote services behind their separate permission boundary.
    pub fn peer_filter_with_addresses(
        self: &Arc<Self>,
        network: NetworkId,
        peer: DeviceId,
        mesh_addresses: Vec<IpAddr>,
    ) -> Arc<dyn InboundPacketFilter> {
        Arc::new(PeerInboundFilter {
            policy: self.clone(),
            network,
            peer,
            flows: FlowTable::default(),
            mesh_addresses,
        })
    }
}

/// Reverse-flow key for a packet this host sends to the peer.
///
/// The ingress filter only sees packets arriving from the peer. To tell a
/// return packet (SYN-ACK or data for an SSH connection this Mac opened) from
/// an unsolicited inbound connection, it records the outbound tuple and looks
/// up its reverse when the reply arrives. Service authorization therefore
/// gates *new inbound connections* without breaking locally initiated ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FlowKey {
    protocol: u8,
    local: IpAddr,
    local_port: u16,
    remote: IpAddr,
    remote_port: u16,
}

const MAX_TRACKED_FLOWS: usize = 4096;
const TCP_FLOW_IDLE_MS: u64 = 5 * 60 * 1000;
const UDP_FLOW_IDLE_MS: u64 = 60 * 1000;

fn flow_idle_ms(protocol: u8) -> u64 {
    if protocol == 17 {
        UDP_FLOW_IDLE_MS
    } else {
        TCP_FLOW_IDLE_MS
    }
}

#[derive(Default)]
struct FlowTable {
    entries: Mutex<HashMap<FlowKey, u64>>,
}

impl FlowTable {
    fn note(&self, key: FlowKey, now: u64) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries.insert(key, now);
        if entries.len() > MAX_TRACKED_FLOWS {
            entries.retain(|flow, last| now.saturating_sub(*last) <= flow_idle_ms(flow.protocol));
        }
        while entries.len() > MAX_TRACKED_FLOWS {
            let oldest = entries
                .iter()
                .min_by_key(|(_, last)| **last)
                .map(|(flow, _)| *flow);
            match oldest {
                Some(flow) => {
                    entries.remove(&flow);
                }
                None => break,
            }
        }
    }

    fn fresh(&self, key: &FlowKey, now: u64) -> bool {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(last) = entries.get_mut(key) else {
            return false;
        };
        if now.saturating_sub(*last) > flow_idle_ms(key.protocol) {
            entries.remove(key);
            return false;
        }
        *last = now;
        true
    }
}

fn flow_key_outbound(packet: &ParsedPacket) -> Option<FlowKey> {
    let source_port = packet.source_port?;
    let destination_port = packet.destination_port?;
    Some(FlowKey {
        protocol: packet.protocol,
        local: packet.source,
        local_port: source_port,
        remote: packet.destination,
        remote_port: destination_port,
    })
}

fn flow_key_inbound(packet: &ParsedPacket) -> Option<FlowKey> {
    let source_port = packet.source_port?;
    let destination_port = packet.destination_port?;
    Some(FlowKey {
        protocol: packet.protocol,
        local: packet.destination,
        local_port: destination_port,
        remote: packet.source,
        remote_port: source_port,
    })
}

struct PeerInboundFilter {
    policy: Arc<AccessPolicy>,
    network: NetworkId,
    peer: DeviceId,
    flows: FlowTable,
    mesh_addresses: Vec<IpAddr>,
}

impl InboundPacketFilter for PeerInboundFilter {
    fn allow(&self, packet: &ParsedPacket) -> bool {
        // Reachability diagnostics stay available; they do not expose a
        // service. Fragments are rejected by PacketPolicy before this point.
        if matches!(packet.protocol, 1 | 58) {
            return true;
        }
        // Forward requests passed the current grant in PacketPolicy before
        // this filter. Return traffic still requires a locally initiated flow.
        let source_is_mesh = self.mesh_addresses.contains(&packet.source);
        let destination_is_mesh = self.mesh_addresses.contains(&packet.destination);
        if source_is_mesh && !destination_is_mesh {
            return true;
        }
        let now = now_ms();
        if matches!(packet.protocol, 6 | 17) {
            // Return traffic for a flow this Mac initiated. This must be
            // checked before the destination-port policy: SSH replies arrive
            // at an ephemeral local port, not at 22.
            if let Some(key) = flow_key_inbound(packet) {
                if self.flows.fresh(&key, now) {
                    return true;
                }
            }
        }
        if packet.protocol != 6 {
            return false;
        }
        let Some(port) = packet.destination_port else {
            return false;
        };
        self.policy
            .allowed_tcp_ports(self.network, self.peer, now)
            .contains(&port)
    }

    fn note_outbound(&self, packet: &ParsedPacket) {
        if !matches!(packet.protocol, 6 | 17) {
            return;
        }
        if let Some(key) = flow_key_outbound(packet) {
            self.flows.note(key, now_ms());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_connect::identity::DeviceIdentity;

    fn trust(
        config: &mut DesktopConfig,
        network: NetworkId,
        device: DeviceId,
        identity_public: &str,
    ) {
        config.trusted_devices.push(TrustedDevice {
            network_id: network,
            device_id: device,
            identity_public: identity_public.to_owned(),
            display_name: "peer".to_owned(),
            trusted_at_ms: 1,
            policy_version: 1,
        });
    }

    fn packet(protocol: u8, destination_port: Option<u16>) -> ParsedPacket {
        ParsedPacket {
            family: meshvia_types::IpFamily::V4,
            source: "10.213.77.2".parse().unwrap(),
            destination: "10.213.77.1".parse().unwrap(),
            protocol,
            total_len: 40,
            fragment: false,
            source_port: Some(49152),
            destination_port,
            icmp: None,
            icmp_payload_offset: None,
            icmp_payload_len: 0,
        }
    }

    #[test]
    fn default_policy_denies_every_service_and_port() {
        let (network, device) = (NetworkId::from_bytes([1; 16]), DeviceIdentity::generate());
        let policy = AccessPolicy::from_config(&DesktopConfig::default());
        assert!(policy
            .allowed_services(network, device.device_id(), 1)
            .is_empty());
        assert!(policy
            .allowed_tcp_ports(network, device.device_id(), 1)
            .is_empty());
        let filter = Arc::new(policy).peer_filter(network, device.device_id());
        assert!(filter.allow(&packet(1, None)));
        assert!(!filter.allow(&packet(6, Some(SSH_PORT))));
        assert!(!filter.allow(&packet(17, Some(SSH_PORT))));
    }

    #[test]
    fn grant_validated_forwarding_does_not_require_a_hardcoded_destination() {
        let policy = Arc::new(AccessPolicy::from_config(&DesktopConfig::default()));
        let filter = policy.peer_filter_with_addresses(
            NetworkId::from_bytes([9; 16]),
            DeviceIdentity::generate().device_id(),
            vec![
                "10.213.77.1".parse().unwrap(),
                "10.213.77.2".parse().unwrap(),
            ],
        );
        let mut forward = packet(6, Some(443));
        forward.destination = "9.9.9.9".parse().unwrap();
        assert!(
            filter.allow(&forward),
            "Remote filter rejected forwarding already authorized by PacketPolicy"
        );
    }

    #[test]
    fn exit_network_permission_does_not_grant_remote_service_access() {
        let peer = DeviceIdentity::generate();
        let policy = Arc::new(AccessPolicy::from_config(&DesktopConfig::default()));
        let filter = policy.peer_filter_with_addresses(
            NetworkId::from_bytes([9; 16]),
            peer.device_id(),
            vec![
                "10.213.77.1".parse().unwrap(),
                "10.213.77.2".parse().unwrap(),
            ],
        );
        for port in [22, 443, 5900] {
            assert!(
                !filter.allow(&packet(6, Some(port))),
                "Exit permission opened an unauthorized Mesh service on port {port}"
            );
            let mut spoofed = packet(6, Some(port));
            spoofed.source = "93.184.216.34".parse().unwrap();
            assert!(!filter.allow(&spoofed),
                "Exit permission opened an unsolicited service through a public source on port {port}");
        }
    }

    #[test]
    fn exit_return_traffic_requires_a_locally_initiated_flow() {
        for source in ["1.1.1.1", "93.184.216.34"] {
            for (protocol, remote_port) in [(6, 443), (17, 53)] {
                let peer = DeviceIdentity::generate();
                let policy = Arc::new(AccessPolicy::from_config(&DesktopConfig::default()));
                let filter = policy.peer_filter_with_addresses(
                    NetworkId::from_bytes([9; 16]),
                    peer.device_id(),
                    vec![
                        "10.213.77.1".parse().unwrap(),
                        "10.213.77.2".parse().unwrap(),
                    ],
                );
                let mut reply = packet(protocol, Some(49152));
                reply.source = source.parse().unwrap();
                reply.source_port = Some(remote_port);
                assert!(
                    !filter.allow(&reply),
                    "unsolicited public traffic was accepted"
                );
                let mut request = packet(protocol, Some(remote_port));
                request.source = reply.destination;
                request.destination = reply.source;
                filter.note_outbound(&request);
                assert!(
                    filter.allow(&reply),
                    "matching Internet response was rejected"
                );
            }
        }
    }

    #[test]
    fn trust_identity_and_master_switch_are_enforced() {
        let network = NetworkId::from_bytes([2; 16]);
        let peer = DeviceIdentity::generate();
        let mut config = DesktopConfig {
            inbound_remote: InboundRemotePolicy {
                allow_trusted: true,
                terminal: true,
                files: false,
                desktop: true,
            },
            ..DesktopConfig::default()
        };
        trust(
            &mut config,
            network,
            peer.device_id(),
            &hex::encode(peer.identity_public()),
        );
        let policy = Arc::new(AccessPolicy::from_config(&config));
        assert!(policy.is_trusted(
            network,
            peer.device_id(),
            &hex::encode(peer.identity_public())
        ));
        assert!(!policy.is_trusted(network, peer.device_id(), &"00".repeat(32)));
        assert_eq!(
            policy.allowed_services(network, peer.device_id(), 1),
            vec![RemoteService::Terminal, RemoteService::Desktop]
        );
        assert_eq!(
            policy.allowed_tcp_ports(network, peer.device_id(), 1),
            BTreeSet::from([SSH_PORT, SCREEN_SHARING_PORT])
        );

        let filter = policy.peer_filter(network, peer.device_id());
        assert!(filter.allow(&packet(6, Some(SSH_PORT))));
        assert!(filter.allow(&packet(6, Some(SCREEN_SHARING_PORT))));
        assert!(!filter.allow(&packet(6, Some(80))));

        let mut disabled = config.clone();
        disabled.inbound_remote.allow_trusted = false;
        let policy = Arc::new(AccessPolicy::from_config(&disabled));
        assert!(policy
            .allowed_services(network, peer.device_id(), 1)
            .is_empty());
        let filter = policy.peer_filter(network, peer.device_id());
        assert!(!filter.allow(&packet(6, Some(SSH_PORT))));
    }

    #[test]
    fn explicit_grant_is_scoped_and_expires() {
        let network = NetworkId::from_bytes([3; 16]);
        let peer = DeviceIdentity::generate();
        let other = DeviceIdentity::generate();
        let mut config = DesktopConfig {
            inbound_remote: InboundRemotePolicy {
                allow_trusted: true,
                ..InboundRemotePolicy::default()
            },
            ..DesktopConfig::default()
        };
        trust(
            &mut config,
            network,
            peer.device_id(),
            &hex::encode(peer.identity_public()),
        );
        config.remote_grants.push(RemoteGrant {
            device_id: peer.device_id(),
            service: RemoteService::Files,
            granted_at_ms: 1,
            expires_at_ms: 100,
        });
        let policy = AccessPolicy::from_config(&config);
        assert_eq!(
            policy.allowed_services(network, peer.device_id(), 99),
            vec![RemoteService::Files]
        );
        assert_eq!(
            policy.allowed_tcp_ports(network, peer.device_id(), 99),
            BTreeSet::from([SSH_PORT])
        );
        assert!(policy
            .allowed_services(network, peer.device_id(), 100)
            .is_empty());
        assert!(policy
            .allowed_services(network, other.device_id(), 99)
            .is_empty());
    }

    fn flow_packet(
        protocol: u8,
        source: &str,
        source_port: u16,
        destination: &str,
        destination_port: u16,
    ) -> ParsedPacket {
        ParsedPacket {
            family: meshvia_types::IpFamily::V4,
            source: source.parse().unwrap(),
            destination: destination.parse().unwrap(),
            protocol,
            total_len: 40,
            fragment: false,
            source_port: Some(source_port),
            destination_port: Some(destination_port),
            icmp: None,
            icmp_payload_offset: None,
            icmp_payload_len: 0,
        }
    }

    fn terminal_policy(network: NetworkId, peer: &DeviceIdentity) -> Arc<AccessPolicy> {
        let mut config = DesktopConfig {
            inbound_remote: InboundRemotePolicy {
                allow_trusted: true,
                terminal: true,
                ..InboundRemotePolicy::default()
            },
            ..DesktopConfig::default()
        };
        trust(
            &mut config,
            network,
            peer.device_id(),
            &hex::encode(peer.identity_public()),
        );
        Arc::new(AccessPolicy::from_config(&config))
    }

    /// This is the regression that made every SSH/SFTP/Screen Sharing
    /// connection from the other Mac hang: the reply carries an ephemeral
    /// destination port and the old stateless filter dropped it.
    #[test]
    fn return_traffic_for_locally_initiated_ssh_is_allowed() {
        let network = NetworkId::from_bytes([5; 16]);
        let peer = DeviceIdentity::generate();
        let filter = terminal_policy(network, &peer).peer_filter(network, peer.device_id());

        let outbound = flow_packet(6, "10.213.77.1", 50123, "10.213.77.2", SSH_PORT);
        filter.note_outbound(&outbound);

        let syn_ack = flow_packet(6, "10.213.77.2", SSH_PORT, "10.213.77.1", 50123);
        assert!(
            filter.allow(&syn_ack),
            "SYN-ACK for a locally initiated SSH flow must pass the inbound filter"
        );
        let data = flow_packet(6, "10.213.77.2", SSH_PORT, "10.213.77.1", 50123);
        assert!(filter.allow(&data));

        // A different local flow (unsolicited connection) is not covered by
        // the first flow and must still be denied.
        let unsolicited = flow_packet(6, "10.213.77.2", SSH_PORT, "10.213.77.1", 50124);
        assert!(!filter.allow(&unsolicited));
    }

    #[test]
    fn unsolicited_udp_is_denied_but_udp_replies_are_allowed() {
        let network = NetworkId::from_bytes([6; 16]);
        let peer = DeviceIdentity::generate();
        let policy = terminal_policy(network, &peer);
        let filter = policy.peer_filter(network, peer.device_id());

        let unsolicited = flow_packet(17, "10.213.77.2", 53, "10.213.77.1", 5353);
        assert!(!filter.allow(&unsolicited));

        let outbound = flow_packet(17, "10.213.77.1", 5353, "10.213.77.2", 53);
        filter.note_outbound(&outbound);
        let reply = flow_packet(17, "10.213.77.2", 53, "10.213.77.1", 5353);
        assert!(filter.allow(&reply));
    }

    #[test]
    fn inbound_new_connections_are_still_gated_by_the_service_policy() {
        let network = NetworkId::from_bytes([7; 16]);
        let peer = DeviceIdentity::generate();
        let policy = terminal_policy(network, &peer);
        let filter = policy.peer_filter(network, peer.device_id());
        let syn = flow_packet(6, "10.213.77.2", 50000, "10.213.77.1", SSH_PORT);
        assert!(filter.allow(&syn));
        let screen = flow_packet(6, "10.213.77.2", 50000, "10.213.77.1", SCREEN_SHARING_PORT);
        assert!(
            !filter.allow(&screen),
            "Desktop was not granted, so a new inbound 5900 connection must be denied"
        );
    }

    #[test]
    fn flow_entries_expire_by_protocol_idle_window() {
        let table = FlowTable::default();
        let tcp = FlowKey {
            protocol: 6,
            local: "10.0.0.1".parse().unwrap(),
            local_port: 50123,
            remote: "10.0.0.2".parse().unwrap(),
            remote_port: 22,
        };
        table.note(tcp, 1_000);
        assert!(table.fresh(&tcp, 1_000 + TCP_FLOW_IDLE_MS));
        let stale_tcp = FlowKey {
            remote_port: 23,
            ..tcp
        };
        table.note(stale_tcp, 1_000);
        assert!(!table.fresh(&stale_tcp, 1_000 + TCP_FLOW_IDLE_MS + 1));

        let udp = FlowKey {
            protocol: 17,
            ..tcp
        };
        table.note(udp, 5_000);
        assert!(table.fresh(&udp, 5_000 + UDP_FLOW_IDLE_MS));
        let stale_udp = FlowKey {
            remote_port: 53,
            ..udp
        };
        table.note(stale_udp, 5_000);
        assert!(!table.fresh(&stale_udp, 5_000 + UDP_FLOW_IDLE_MS + 1));
    }
}
