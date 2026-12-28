//! Unified read-only inventory of network resources before TUN planning.
//!
//! Everything here is derived from a real [`NetworkSnapshot`] plus explicit
//! ownership evidence (our active session/journal and system VPN interface mappings).

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use meshvia_gateway::snapshot::{
    DnsResolver, InterfaceInfo, InterfaceKind, NetworkSnapshot, RouteDestination, RouteEntry,
    SystemProxyConfig, VpnProvider,
};
use meshvia_types::IpFamily;
use serde::{Deserialize, Serialize};

use muxlayer_native_tun::config::{TUN_IPV4_DNS, TUN_IPV4_SUBNET, TUN_IPV6_DNS, TUN_IPV6_SUBNET};

pub const FAKE_IP_V4_SUBNET: (Ipv4Addr, u8) = (Ipv4Addr::new(198, 18, 0, 0), 16);
/// Mirrors `meshvia_gateway::domain::FakeIpPool::is_fake_ip` (top 18 bits of
/// `fc00::`).
pub const FAKE_IP_V6_SUBNET: (Ipv6Addr, u8) = (Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0), 18);
const TUNNEL_PREFIXES: &[&str] = &["utun", "tun", "tap", "ppp", "ipsec", "gif", "stf", "wg"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceRole {
    Loopback,
    Physical,
    TunnelLike,
    VirtualOther,
}

impl InterfaceRole {
    pub const fn is_tunnel_like(self) -> bool {
        matches!(self, Self::TunnelLike)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceOwner {
    MuxLayer,
    System,
    ThirdParty,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnershipConfidence {
    Confirmed,
    Inferred,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteScope {
    Global,
    InterfaceScoped,
    LinkLocal,
}

impl RouteScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::InterfaceScoped => "interface_scoped",
            Self::LinkLocal => "link_local",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnJournalRoute {
    pub interface: String,
    pub family: IpFamily,
    pub destination: String,
    pub network: IpAddr,
    pub prefix_len: u8,
    pub gateway: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnResources {
    pub active_ifname: Option<String>,
    pub journal_ifname: Option<String>,
    pub journal_present: bool,
    pub journal_pending: bool,
    pub journal_stage: Option<String>,
    pub journal_routes: Vec<OwnJournalRoute>,
}

impl OwnResources {
    fn owns_interface(&self, name: &str) -> bool {
        self.active_ifname.as_deref() == Some(name) || self.journal_ifname.as_deref() == Some(name)
    }

    fn owns_route(&self, interface: &str, network: IpAddr, prefix_len: u8) -> bool {
        if self.active_ifname.as_deref() == Some(interface) {
            return true;
        }
        self.journal_routes.iter().any(|route| {
            route.interface == interface
                && route.network == network
                && route.prefix_len == prefix_len
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryInterface {
    pub name: String,
    pub role: InterfaceRole,
    pub up: bool,
    pub running: bool,
    pub mtu: Option<u32>,
    pub addresses: Vec<String>,
    pub owner: ResourceOwner,
    pub ownership_confidence: OwnershipConfidence,
    pub provider_hint: Option<String>,
    pub has_traffic_address: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryRoute {
    pub interface: String,
    pub family: IpFamily,
    pub destination: String,
    pub network: Option<IpAddr>,
    pub prefix_len: Option<u8>,
    pub gateway: Option<String>,
    pub flags: String,
    pub scope: RouteScope,
    pub owner: ResourceOwner,
    pub ownership_confidence: OwnershipConfidence,
    pub provider_hint: Option<String>,
    pub self_address_route: bool,
    pub low_signal: bool,
}

impl InventoryRoute {
    pub fn is_specific(self_prefix: u8, route_prefix: u8) -> bool {
        route_prefix > self_prefix
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryDefaultRoute {
    pub family: IpFamily,
    pub interface: String,
    pub gateway: Option<String>,
    pub flags: String,
    pub scope: RouteScope,
    pub owner: ResourceOwner,
    pub ownership_confidence: OwnershipConfidence,
    pub provider_hint: Option<String>,
    pub interface_role: InterfaceRole,
}

impl InventoryDefaultRoute {
    pub fn is_effective_global(&self) -> bool {
        self.scope == RouteScope::Global
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsResolverRole {
    Own,
    Global,
    DomainScoped,
    InterfaceScoped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryDnsResolver {
    pub id: String,
    pub domains: Vec<String>,
    pub nameservers: Vec<String>,
    pub interface: Option<String>,
    pub reachable: Option<bool>,
    pub role: DnsResolverRole,
    pub owner: ResourceOwner,
    pub ownership_confidence: OwnershipConfidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreservedDnsSuffix {
    pub suffix: String,
    pub servers: Vec<String>,
    pub interface: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedProvider {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub running: bool,
    pub pids: Vec<u32>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalProxyListener {
    pub process: String,
    pub pid: u32,
    pub address: String,
    pub loopback: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkInventory {
    pub generation: u64,
    pub observed_at_ms: u64,
    pub interfaces: Vec<InventoryInterface>,
    pub routes: Vec<InventoryRoute>,
    pub default_routes: Vec<InventoryDefaultRoute>,
    pub dns_resolvers: Vec<InventoryDnsResolver>,
    pub preserved_dns: Vec<PreservedDnsSuffix>,
    pub fallback_system_dns: Vec<String>,
    pub system_proxy: SystemProxyConfig,
    pub local_proxies: Vec<LocalProxyListener>,
    pub providers: Vec<DetectedProvider>,
    pub own: OwnInventory,
    pub routing_table_unreadable: bool,
    pub interface_table_unreadable: bool,
    pub dns_table_unreadable: bool,
    pub hardware_ports_unreadable: bool,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnInventory {
    pub active_ifname: Option<String>,
    pub journal_ifname: Option<String>,
    pub journal_present: bool,
    pub journal_pending: bool,
    pub journal_stage: Option<String>,
    pub owned_routes: Vec<String>,
}

impl NetworkInventory {
    pub fn effective_defaults(&self, family: IpFamily) -> Vec<&InventoryDefaultRoute> {
        self.default_routes
            .iter()
            .filter(|route| route.family == family && route.is_effective_global())
            .collect()
    }

    pub fn interface(&self, name: &str) -> Option<&InventoryInterface> {
        self.interfaces.iter().find(|item| item.name == name)
    }

    pub fn provider_running(&self, id: &str) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.id == id && provider.running)
    }

    pub fn tunnel_interfaces(&self) -> Vec<&InventoryInterface> {
        self.interfaces
            .iter()
            .filter(|interface| interface.role.is_tunnel_like())
            .collect()
    }

    pub fn non_own_routes(&self) -> impl Iterator<Item = &InventoryRoute> {
        self.routes
            .iter()
            .filter(|route| route.owner != ResourceOwner::MuxLayer && !route.low_signal)
    }
}

pub fn interface_role(name: &str, kind: InterfaceKind) -> InterfaceRole {
    if kind == InterfaceKind::Loopback || name == "lo0" {
        return InterfaceRole::Loopback;
    }
    if kind == InterfaceKind::Utun
        || TUNNEL_PREFIXES
            .iter()
            .any(|prefix| name.to_ascii_lowercase().starts_with(prefix))
    {
        return InterfaceRole::TunnelLike;
    }
    if matches!(
        kind,
        InterfaceKind::Wifi | InterfaceKind::Ethernet | InterfaceKind::Bridge
    ) || is_physical_name(name)
    {
        return InterfaceRole::Physical;
    }
    InterfaceRole::VirtualOther
}

fn is_physical_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    (lower.starts_with("en") || lower.starts_with("eth"))
        && bytes.len() > 2
        && bytes[2..].iter().all(|byte| byte.is_ascii_digit())
}

fn is_link_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

fn is_low_signal_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_link_local()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_broadcast()
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_multicast()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

pub fn has_traffic_address(interface: &InterfaceInfo) -> bool {
    interface
        .addresses
        .iter()
        .any(|address| match address.address {
            IpAddr::V4(v4) => !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified(),
            IpAddr::V6(v6) => {
                !v6.is_loopback() && !v6.is_unspecified() && (v6.segments()[0] & 0xffc0) != 0xfe80
            }
        })
}

fn parse_ip_text(raw: &str) -> Option<IpAddr> {
    let bare = raw
        .split('%')
        .next()
        .unwrap_or(raw)
        .trim_start_matches('[')
        .trim_end_matches(']');
    bare.parse::<IpAddr>().ok()
}

fn gateway_is_link_local(raw: Option<&str>) -> bool {
    raw.and_then(parse_ip_text)
        .map(is_link_local)
        .unwrap_or_else(|| {
            raw.map(|value| value.to_ascii_lowercase().starts_with("fe80"))
                .unwrap_or(false)
        })
}

fn route_scope(
    flags: &[String],
    gateway: Option<&str>,
    interface_role: InterfaceRole,
) -> RouteScope {
    if flags.iter().any(|flag| flag == "I") {
        return RouteScope::InterfaceScoped;
    }
    if gateway_is_link_local(gateway) {
        return RouteScope::LinkLocal;
    }
    // A default route pointing at a utun without the IFSCOPE flag is global;
    // never downgrade it based on interface name alone.
    let _ = interface_role;
    RouteScope::Global
}

pub fn normalize_dns_suffix(raw: &str) -> Option<String> {
    normalize_domain(raw)
}

fn normalize_domain(raw: &str) -> Option<String> {
    let normalized = raw
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if normalized.is_empty() || normalized.len() > 253 {
        return None;
    }
    Some(normalized)
}

fn resolver_is_own(resolver: &DnsResolver, own: &OwnResources, own_dns: &[IpAddr]) -> bool {
    if resolver
        .interface
        .as_deref()
        .is_some_and(|interface| own.owns_interface(interface))
    {
        return true;
    }
    !resolver.nameservers.is_empty()
        && resolver
            .nameservers
            .iter()
            .all(|server| own_dns.contains(server))
}

fn classify_resolver(
    resolver: &DnsResolver,
    own: &OwnResources,
    own_dns: &[IpAddr],
) -> (DnsResolverRole, ResourceOwner, OwnershipConfidence) {
    if resolver_is_own(resolver, own, own_dns) {
        return (
            DnsResolverRole::Own,
            ResourceOwner::MuxLayer,
            OwnershipConfidence::Confirmed,
        );
    }
    let has_domains = resolver
        .domains
        .iter()
        .any(|domain| normalize_domain(domain).is_some());
    let owner = if resolver.interface.is_some() {
        ResourceOwner::Unknown
    } else {
        ResourceOwner::System
    };
    let confidence = if resolver.interface.is_some() {
        OwnershipConfidence::Unknown
    } else {
        OwnershipConfidence::Confirmed
    };
    if has_domains {
        return (DnsResolverRole::DomainScoped, owner, confidence);
    }
    if resolver.interface.is_some() {
        return (DnsResolverRole::InterfaceScoped, owner, confidence);
    }
    (DnsResolverRole::Global, owner, confidence)
}

fn is_self_address_route(
    interface: &str,
    destination: &RouteDestination,
    addresses: &[(String, IpAddr)],
) -> bool {
    let (address, prefix) = match destination {
        RouteDestination::Host { address } => (*address, if address.is_ipv4() { 32 } else { 128 }),
        RouteDestination::Prefix {
            address,
            prefix_len,
        } => (*address, *prefix_len),
        _ => return false,
    };
    let full = if address.is_ipv4() { 32 } else { 128 };
    if prefix != full {
        return false;
    }
    addresses
        .iter()
        .any(|(name, local)| name == interface && *local == address)
}

pub fn build_inventory(snapshot: &NetworkSnapshot, own: &OwnResources) -> NetworkInventory {
    let own_dns = vec![IpAddr::V4(TUN_IPV4_DNS), IpAddr::V6(TUN_IPV6_DNS)];
    let addresses: Vec<(String, IpAddr)> = snapshot
        .interfaces
        .iter()
        .flat_map(|interface| {
            interface
                .addresses
                .iter()
                .map(|address| (interface.name.clone(), address.address))
        })
        .collect();

    let interfaces: Vec<InventoryInterface> = snapshot
        .interfaces
        .iter()
        .map(|interface| {
            let role = interface_role(&interface.name, interface.kind);
            let mut matches = snapshot.vpn_providers.iter().filter(|provider| {
                provider.running
                    && provider.ownership == meshvia_gateway::snapshot::ProviderOwnership::Observed
                    && provider.interface.as_deref() == Some(interface.name.as_str())
            });
            let provider_hint = if role.is_tunnel_like() && !own.owns_interface(&interface.name) {
                matches
                    .next()
                    .filter(|_| matches.next().is_none())
                    .map(|provider| provider.name.clone())
            } else {
                None
            };
            let owner = if own.owns_interface(&interface.name) {
                ResourceOwner::MuxLayer
            } else if provider_hint.is_some() {
                ResourceOwner::ThirdParty
            } else if matches!(role, InterfaceRole::Loopback | InterfaceRole::Physical) {
                ResourceOwner::System
            } else {
                ResourceOwner::Unknown
            };
            let confidence = match owner {
                ResourceOwner::MuxLayer | ResourceOwner::ThirdParty | ResourceOwner::System => {
                    OwnershipConfidence::Confirmed
                }
                _ => OwnershipConfidence::Unknown,
            };
            InventoryInterface {
                name: interface.name.clone(),
                role,
                up: interface.up,
                running: interface.running,
                mtu: interface.mtu,
                addresses: interface
                    .addresses
                    .iter()
                    .map(|address| format!("{}/{}", address.address, address.prefix_len))
                    .collect(),
                owner,
                ownership_confidence: confidence,
                provider_hint,
                has_traffic_address: has_traffic_address(interface),
            }
        })
        .collect();

    let interface_by_name = |name: &str| interfaces.iter().find(|item| item.name == name);

    let default_routes: Vec<InventoryDefaultRoute> = snapshot
        .default_routes
        .iter()
        .map(|route| {
            let role = interface_by_name(&route.interface)
                .map(|interface| interface.role)
                .unwrap_or_else(|| interface_role(&route.interface, InterfaceKind::Other));
            let hint = interface_by_name(&route.interface)
                .and_then(|interface| interface.provider_hint.clone());
            let scope = route_scope(&route.flags, route.gateway.as_deref(), role);
            let (owner, confidence) = if own.owns_interface(&route.interface) {
                (ResourceOwner::MuxLayer, OwnershipConfidence::Confirmed)
            } else if hint.is_some() {
                (ResourceOwner::ThirdParty, OwnershipConfidence::Inferred)
            } else if matches!(role, InterfaceRole::Loopback | InterfaceRole::Physical) {
                (ResourceOwner::System, OwnershipConfidence::Confirmed)
            } else {
                (ResourceOwner::Unknown, OwnershipConfidence::Unknown)
            };
            InventoryDefaultRoute {
                family: route.family,
                interface: route.interface.clone(),
                gateway: route.gateway.clone(),
                flags: route.flags.join(""),
                scope,
                owner,
                ownership_confidence: confidence,
                provider_hint: hint,
                interface_role: role,
            }
        })
        .collect();

    let routes: Vec<InventoryRoute> = snapshot
        .routes
        .iter()
        .map(|route: &RouteEntry| {
            let role = interface_by_name(&route.interface)
                .map(|interface| interface.role)
                .unwrap_or_else(|| interface_role(&route.interface, InterfaceKind::Other));
            let hint = interface_by_name(&route.interface)
                .and_then(|interface| interface.provider_hint.clone());
            let scope = route_scope(&route.flags, route.gateway.as_deref(), role);
            let (network, prefix_len, destination) = match &route.destination {
                RouteDestination::Prefix {
                    address,
                    prefix_len,
                } => {
                    let max = if address.is_ipv4() { 32 } else { 128 };
                    let network = canonical_network(*address, (*prefix_len).min(max));
                    (
                        Some(network),
                        Some(*prefix_len),
                        format!("{network}/{}", (*prefix_len).min(max)),
                    )
                }
                RouteDestination::Host { address } => {
                    let max = if address.is_ipv4() { 32 } else { 128 };
                    (Some(*address), Some(max), format!("{address}/{max}"))
                }
                RouteDestination::Default => (None, Some(0), "default".to_owned()),
                RouteDestination::Unparsed { display } => (None, None, display.clone()),
            };
            let low_signal = route.flags.iter().any(|flag| flag == "b" || flag == "m")
                || match (network, &route.destination) {
                    // A zero-based network such as 0/1 or ::/2 carries traffic.
                    // Only the unspecified host itself is low signal.
                    (Some(address), RouteDestination::Prefix { prefix_len, .. })
                        if address.is_unspecified() =>
                    {
                        *prefix_len == if address.is_ipv4() { 32 } else { 128 }
                    }
                    (Some(address), _) => is_low_signal_address(address),
                    (None, RouteDestination::Unparsed { display }) => {
                        let lower = display.to_ascii_lowercase();
                        lower.starts_with("fe80")
                            || lower.starts_with("ff0")
                            || lower.starts_with("224.")
                            || lower.starts_with("239.")
                            || lower.starts_with("255.")
                    }
                    _ => false,
                };
            let self_address_route =
                is_self_address_route(&route.interface, &route.destination, &addresses);
            let (owner, confidence) = if network.is_some_and(|network| {
                own.owns_route(&route.interface, network, prefix_len.unwrap_or(0))
            }) || own.owns_interface(&route.interface)
            {
                (ResourceOwner::MuxLayer, OwnershipConfidence::Confirmed)
            } else if hint.is_some() {
                (ResourceOwner::ThirdParty, OwnershipConfidence::Inferred)
            } else if matches!(role, InterfaceRole::Loopback | InterfaceRole::Physical) {
                (ResourceOwner::System, OwnershipConfidence::Confirmed)
            } else {
                (ResourceOwner::Unknown, OwnershipConfidence::Unknown)
            };
            InventoryRoute {
                interface: route.interface.clone(),
                family: route.family,
                destination,
                network,
                prefix_len,
                gateway: route.gateway.clone(),
                flags: route.flags.join(""),
                scope,
                owner,
                ownership_confidence: confidence,
                provider_hint: hint,
                self_address_route,
                low_signal,
            }
        })
        .collect();

    let dns_resolvers: Vec<InventoryDnsResolver> = snapshot
        .dns_resolvers
        .iter()
        .map(|resolver| {
            let (role, owner, confidence) = classify_resolver(resolver, own, &own_dns);
            InventoryDnsResolver {
                id: resolver.id.clone(),
                domains: resolver.domains.clone(),
                nameservers: resolver
                    .nameservers
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
                interface: resolver.interface.clone(),
                reachable: resolver.reachable,
                role,
                owner,
                ownership_confidence: confidence,
            }
        })
        .collect();

    let own_resolver_ids: BTreeSet<usize> = dns_resolvers
        .iter()
        .enumerate()
        .filter(|(_, resolver)| resolver.role == DnsResolverRole::Own)
        .map(|(index, _)| index)
        .collect();
    let mut preserved_dns: Vec<PreservedDnsSuffix> = Vec::new();
    for (index, resolver) in dns_resolvers.iter().enumerate() {
        if own_resolver_ids.contains(&index) || resolver.role != DnsResolverRole::DomainScoped {
            continue;
        }
        for domain in &resolver.domains {
            let Some(suffix) = normalize_domain(domain) else {
                continue;
            };
            if let Some(existing) = preserved_dns.iter_mut().find(|item| item.suffix == suffix) {
                for server in &resolver.nameservers {
                    if !existing.servers.contains(server) {
                        existing.servers.push(server.clone());
                    }
                }
                if existing.interface.is_none() {
                    existing.interface = resolver.interface.clone();
                }
            } else {
                preserved_dns.push(PreservedDnsSuffix {
                    suffix,
                    servers: resolver.nameservers.clone(),
                    interface: resolver.interface.clone(),
                });
            }
        }
    }
    let fallback_system_dns: Vec<String> = dns_resolvers
        .iter()
        .enumerate()
        .filter(|(index, resolver)| {
            !own_resolver_ids.contains(index) && !resolver.nameservers.is_empty()
        })
        .min_by_key(|(_, resolver)| {
            (if resolver.role == DnsResolverRole::Global {
                0
            } else if resolver.interface.is_none() {
                1
            } else {
                2
            },)
        })
        .map(|(_, resolver)| resolver.nameservers.clone())
        .unwrap_or_default();

    // A listening socket alone says nothing about its protocol. Match only
    // explicit proxy settings, without probing arbitrary local services.
    let env = &snapshot.process_proxy;
    let endpoints: Vec<_> = snapshot
        .system_proxy
        .endpoints()
        .map(|(_, endpoint)| endpoint)
        .chain(
            [env.http.as_ref(), env.https.as_ref(), env.all.as_ref()]
                .into_iter()
                .flatten(),
        )
        .collect();
    let local_proxies: Vec<LocalProxyListener> = snapshot
        .proxy_listeners
        .iter()
        .filter(|listener| {
            let ip = listener.address.ip();
            listener.loopback
                && ip.is_loopback()
                && endpoints.iter().any(|endpoint| {
                    let host = endpoint.host.as_str();
                    let host = host
                        .strip_prefix('[')
                        .and_then(|s| s.strip_suffix(']'))
                        .unwrap_or(host);
                    endpoint.port == listener.address.port()
                        && (host.parse::<IpAddr>() == Ok(ip)
                            || (host.eq_ignore_ascii_case("localhost")
                                && (ip == Ipv4Addr::LOCALHOST || ip == Ipv6Addr::LOCALHOST)))
                })
        })
        .map(|listener| LocalProxyListener {
            process: listener.process.clone(),
            pid: listener.pid,
            address: listener.address.to_string(),
            loopback: listener.loopback,
        })
        .collect();

    let providers: Vec<DetectedProvider> = snapshot
        .vpn_providers
        .iter()
        .map(|provider: &VpnProvider| DetectedProvider {
            id: provider.id.clone(),
            name: provider.name.clone(),
            installed: provider.installed,
            running: provider.running,
            pids: provider.pids.clone(),
            notes: provider.notes.clone(),
        })
        .collect();

    let limitations = snapshot.limitations.clone();
    let has_limitation = |needles: &[&str]| {
        limitations.iter().any(|limitation| {
            let lower = limitation.to_ascii_lowercase();
            needles.iter().any(|needle| lower.contains(needle))
        })
    };
    let routing_table_unreadable = has_limitation(&["routing table"]);
    let interface_table_unreadable =
        has_limitation(&["ifconfig failed", "interface list is incomplete"]);
    let dns_table_unreadable = has_limitation(&["dns resolver configuration"]);
    let hardware_ports_unreadable = has_limitation(&["hardware ports"]);

    NetworkInventory {
        generation: snapshot.generation.0,
        observed_at_ms: snapshot.observed_at_ms,
        interfaces,
        routes,
        default_routes,
        dns_resolvers,
        preserved_dns,
        fallback_system_dns,
        system_proxy: snapshot.system_proxy.clone(),
        local_proxies,
        providers,
        own: OwnInventory {
            active_ifname: own.active_ifname.clone(),
            journal_ifname: own.journal_ifname.clone(),
            journal_present: own.journal_present,
            journal_pending: own.journal_pending,
            journal_stage: own.journal_stage.clone(),
            owned_routes: own
                .journal_routes
                .iter()
                .map(|route| format!("{} dev {}", route.destination, route.interface))
                .collect(),
        },
        routing_table_unreadable,
        interface_table_unreadable,
        dns_table_unreadable,
        hardware_ports_unreadable,
        limitations,
    }
}

pub fn canonical_network(address: IpAddr, prefix_len: u8) -> IpAddr {
    match address {
        IpAddr::V4(v4) => {
            let bits = u32::from(v4);
            let mask = if prefix_len == 0 {
                0
            } else {
                u32::MAX << (32 - u32::from(prefix_len.min(32)))
            };
            IpAddr::V4(Ipv4Addr::from(bits & mask))
        }
        IpAddr::V6(v6) => {
            let bits = u128::from(v6);
            let mask = if prefix_len == 0 {
                0
            } else {
                u128::MAX << (128 - u32::from(prefix_len.min(128)))
            };
            IpAddr::V6(Ipv6Addr::from(bits & mask))
        }
    }
}

pub fn prefix_overlap(a: IpAddr, a_len: u8, b: IpAddr, b_len: u8) -> bool {
    match (a, b) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let a_len = a_len.min(32);
            let b_len = b_len.min(32);
            let mask = a_len.min(b_len);
            canonical_network(IpAddr::V4(a), mask) == canonical_network(IpAddr::V4(b), mask)
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let a_len = a_len.min(128);
            let b_len = b_len.min(128);
            let mask = a_len.min(b_len);
            canonical_network(IpAddr::V6(a), mask) == canonical_network(IpAddr::V6(b), mask)
        }
        _ => false,
    }
}

pub fn prefix_contains(network: IpAddr, prefix_len: u8, address: IpAddr) -> bool {
    match (network, address) {
        (IpAddr::V4(_), IpAddr::V4(_)) | (IpAddr::V6(_), IpAddr::V6(_)) => prefix_overlap(
            network,
            prefix_len,
            address,
            if address.is_ipv4() { 32 } else { 128 },
        ),
        _ => false,
    }
}

pub fn address_in_tunnel_space(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => prefix_overlap(
            IpAddr::V4(v4),
            32,
            IpAddr::V4(TUN_IPV4_SUBNET.0),
            TUN_IPV4_SUBNET.1,
        ),
        IpAddr::V6(v6) => prefix_overlap(
            IpAddr::V6(v6),
            128,
            IpAddr::V6(TUN_IPV6_SUBNET.0),
            TUN_IPV6_SUBNET.1,
        ),
    }
}

pub fn address_in_fake_ip_space(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => prefix_overlap(
            IpAddr::V4(v4),
            32,
            IpAddr::V4(FAKE_IP_V4_SUBNET.0),
            FAKE_IP_V4_SUBNET.1,
        ),
        IpAddr::V6(v6) => prefix_overlap(
            IpAddr::V6(v6),
            128,
            IpAddr::V6(FAKE_IP_V6_SUBNET.0),
            FAKE_IP_V6_SUBNET.1,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_gateway::snapshot::{
        DefaultRoute, InterfaceAddress, ProxyListener, RouteEntry, SnapshotGeneration,
    };

    fn v4(value: &str) -> IpAddr {
        value.parse().unwrap()
    }

    fn interface(name: &str, kind: InterfaceKind, addresses: &[&str]) -> InterfaceInfo {
        InterfaceInfo {
            name: name.to_owned(),
            kind,
            up: true,
            running: true,
            mtu: Some(1500),
            addresses: addresses
                .iter()
                .map(|raw| {
                    let address = raw.parse::<IpAddr>().unwrap();
                    InterfaceAddress {
                        address,
                        prefix_len: if address.is_ipv4() { 32 } else { 64 },
                        family: if address.is_ipv4() {
                            IpFamily::V4
                        } else {
                            IpFamily::V6
                        },
                    }
                })
                .collect(),
        }
    }

    fn snapshot() -> NetworkSnapshot {
        NetworkSnapshot {
            generation: SnapshotGeneration(7),
            observed_at_ms: 100,
            platform: "test".to_owned(),
            interfaces: vec![
                interface("lo0", InterfaceKind::Loopback, &["127.0.0.1"]),
                interface("en1", InterfaceKind::Wifi, &["10.9.9.108"]),
                interface(
                    "utun6",
                    InterfaceKind::Utun,
                    &["100.122.109.61", "fd7a:115c:a1e0::1"],
                ),
            ],
            routes: vec![
                RouteEntry {
                    destination: RouteDestination::Prefix {
                        address: v4("10.9.9.0"),
                        prefix_len: 24,
                    },
                    gateway: None,
                    interface: "en1".to_owned(),
                    flags: vec!["U".to_owned()],
                    family: IpFamily::V4,
                },
                RouteEntry {
                    destination: RouteDestination::Host {
                        address: v4("100.100.100.100"),
                    },
                    gateway: None,
                    interface: "utun6".to_owned(),
                    flags: vec!["U".to_owned()],
                    family: IpFamily::V4,
                },
                RouteEntry {
                    destination: RouteDestination::Host {
                        address: v4("100.122.109.61"),
                    },
                    gateway: None,
                    interface: "utun6".to_owned(),
                    flags: vec!["U".to_owned(), "H".to_owned()],
                    family: IpFamily::V4,
                },
            ],
            default_routes: vec![
                DefaultRoute {
                    family: IpFamily::V4,
                    gateway: Some("10.9.9.1".to_owned()),
                    interface: "en1".to_owned(),
                    flags: vec!["U".to_owned(), "G".to_owned()],
                },
                DefaultRoute {
                    family: IpFamily::V4,
                    gateway: None,
                    interface: "utun6".to_owned(),
                    flags: vec!["U".to_owned(), "I".to_owned()],
                },
                DefaultRoute {
                    family: IpFamily::V6,
                    gateway: Some("fe80::%utun0".to_owned()),
                    interface: "utun0".to_owned(),
                    flags: vec!["U".to_owned(), "G".to_owned(), "I".to_owned()],
                },
            ],
            dns_resolvers: vec![
                DnsResolver {
                    id: "1".to_owned(),
                    domains: vec!["lan".to_owned()],
                    nameservers: vec![v4("223.5.5.5")],
                    interface: None,
                    reachable: Some(true),
                },
                DnsResolver {
                    id: "2".to_owned(),
                    domains: Vec::new(),
                    nameservers: vec![v4("223.5.5.5")],
                    interface: Some("utun6".to_owned()),
                    reachable: Some(true),
                },
            ],
            system_proxy: SystemProxyConfig::default(),
            process_proxy: Default::default(),
            proxy_listeners: vec![ProxyListener {
                pid: 10,
                process: "local-proxy".to_owned(),
                address: "127.0.0.1:7898".parse().unwrap(),
                loopback: true,
            }],
            vpn_providers: vec![VpnProvider {
                id: "tailscale".to_owned(),
                name: "Tailscale".to_owned(),
                installed: true,
                running: true,
                pids: vec![1],
                ownership: meshvia_gateway::snapshot::ProviderOwnership::Unknown,
                interface: None,
                notes: Vec::new(),
            }],
            mesh: None,
            limitations: Vec::new(),
        }
    }

    #[test]
    fn scoped_utun_defaults_are_not_global_defaults() {
        let inventory = build_inventory(&snapshot(), &OwnResources::default());
        let globals = inventory.effective_defaults(IpFamily::V4);
        assert_eq!(globals.len(), 1);
        assert_eq!(globals[0].interface, "en1");
        assert_eq!(globals[0].scope, RouteScope::Global);
        let scoped = inventory
            .default_routes
            .iter()
            .find(|route| route.interface == "utun6")
            .unwrap();
        assert_eq!(scoped.scope, RouteScope::InterfaceScoped);
        let v6 = inventory.effective_defaults(IpFamily::V6);
        assert!(v6.is_empty());
        assert_eq!(
            inventory
                .default_routes
                .iter()
                .find(|route| route.interface == "utun0")
                .unwrap()
                .scope,
            RouteScope::InterfaceScoped
        );
    }

    #[test]
    fn dynamic_detection_does_not_guess_ownership_from_process_or_subnet() {
        let inventory = build_inventory(&snapshot(), &OwnResources::default());
        let utun6 = inventory.interface("utun6").unwrap();
        assert_eq!(utun6.owner, ResourceOwner::Unknown);
        assert_eq!(utun6.ownership_confidence, OwnershipConfidence::Unknown);
        assert_eq!(utun6.provider_hint, None);
        let route = inventory
            .routes
            .iter()
            .find(|route| destination_ends_with(route, "100.100.100.100/32"))
            .unwrap();
        assert_eq!(route.owner, ResourceOwner::Unknown);
        assert_eq!(route.ownership_confidence, OwnershipConfidence::Unknown);
        let self_route = inventory
            .routes
            .iter()
            .find(|route| destination_ends_with(route, "100.122.109.61/32"))
            .unwrap();
        assert!(self_route.self_address_route);
    }

    #[test]
    fn dynamic_detection_only_attributes_the_interface_reported_by_the_system() {
        let mut snap = snapshot();
        snap.interfaces
            .push(interface("utun0", InterfaceKind::Utun, &["100.111.22.33"]));
        snap.vpn_providers = vec![VpnProvider {
            id: "random-id".to_owned(),
            name: "Office Link".to_owned(),
            installed: true,
            running: true,
            pids: Vec::new(),
            ownership: meshvia_gateway::snapshot::ProviderOwnership::Observed,
            interface: Some("utun6".to_owned()),
            notes: Vec::new(),
        }];
        let inventory = build_inventory(&snap, &OwnResources::default());
        assert_eq!(
            inventory
                .interface("utun6")
                .unwrap()
                .provider_hint
                .as_deref(),
            Some("Office Link")
        );
        assert_eq!(inventory.interface("utun0").unwrap().provider_hint, None);
        assert_eq!(
            inventory.interface("utun6").unwrap().ownership_confidence,
            OwnershipConfidence::Confirmed
        );
        // macOS identifies the service interface, not who installed a route on it.
        assert!(inventory
            .routes
            .iter()
            .any(|route| route.interface == "utun6"
                && route.owner == ResourceOwner::ThirdParty
                && route.ownership_confidence == OwnershipConfidence::Inferred));
    }

    #[test]
    fn dynamic_detection_requires_configured_loopback_proxy_endpoints() {
        use meshvia_gateway::snapshot::ProxyEndpoint;
        let mut snap = snapshot();
        assert!(build_inventory(&snap, &OwnResources::default())
            .local_proxies
            .is_empty());
        for address in [
            "127.0.0.1:3306",
            "127.0.0.2:7898",
            "[::1]:4042",
            "127.0.0.1:4043",
            "192.0.2.1:7898",
        ] {
            let address: std::net::SocketAddr = address.parse().unwrap();
            snap.proxy_listeners.push(ProxyListener {
                process: "arbitrary".into(),
                pid: 5,
                address,
                loopback: address.ip().is_loopback(),
            });
        }
        snap.system_proxy.http = Some(ProxyEndpoint {
            host: "127.0.0.1".into(),
            port: 7898,
        });
        snap.system_proxy.https = snap.system_proxy.http.clone();
        snap.system_proxy.socks = Some(ProxyEndpoint {
            host: "localhost".into(),
            port: 4042,
        });
        snap.process_proxy.all = Some(ProxyEndpoint {
            host: "127.0.0.1".into(),
            port: 4043,
        });
        let inventory = build_inventory(&snap, &OwnResources::default());
        let addresses: Vec<_> = inventory
            .local_proxies
            .iter()
            .map(|proxy| proxy.address.as_str())
            .collect();
        assert_eq!(
            addresses,
            ["127.0.0.1:7898", "[::1]:4042", "127.0.0.1:4043"]
        );
    }

    fn destination_ends_with(route: &InventoryRoute, expected: &str) -> bool {
        route.destination == expected
    }

    #[test]
    fn own_journal_resources_are_attributed_to_muxlayer() {
        let own = OwnResources {
            active_ifname: None,
            journal_ifname: Some("utun99".to_owned()),
            journal_present: true,
            journal_pending: true,
            journal_stage: Some("applying".to_owned()),
            journal_routes: vec![OwnJournalRoute {
                interface: "utun99".to_owned(),
                family: IpFamily::V4,
                destination: "0.0.0.0/1".to_owned(),
                network: v4("0.0.0.0"),
                prefix_len: 1,
                gateway: None,
            }],
        };
        let inventory = build_inventory(&snapshot(), &own);
        assert!(inventory.own.journal_pending);
        assert_eq!(inventory.own.journal_ifname.as_deref(), Some("utun99"));
    }

    #[test]
    fn domain_scoped_and_search_domains_become_preserved_suffixes() {
        let inventory = build_inventory(&snapshot(), &OwnResources::default());
        let lan = inventory
            .preserved_dns
            .iter()
            .find(|item| item.suffix == "lan")
            .unwrap();
        assert_eq!(lan.servers, vec!["223.5.5.5".to_owned()]);
        assert!(inventory
            .dns_resolvers
            .iter()
            .any(|resolver| resolver.role == DnsResolverRole::InterfaceScoped));
        assert_eq!(inventory.fallback_system_dns, vec!["223.5.5.5".to_owned()]);
    }

    #[test]
    fn unreadable_routing_tables_are_marked_not_treated_as_clean() {
        let mut snap = snapshot();
        snap.limitations
            .push("IPv4 routing table could not be read".to_owned());
        snap.limitations
            .push("ifconfig failed; the interface list is incomplete".to_owned());
        snap.limitations
            .push("DNS resolver configuration could not be read".to_owned());
        let inventory = build_inventory(&snap, &OwnResources::default());
        assert!(inventory.routing_table_unreadable);
        assert!(inventory.interface_table_unreadable);
        assert!(inventory.dns_table_unreadable);
    }

    #[test]
    fn prefix_math_handles_both_families() {
        assert!(prefix_overlap(v4("198.18.0.1"), 32, v4("198.18.0.0"), 16));
        assert!(prefix_overlap(v4("198.18.0.0"), 15, v4("198.18.0.0"), 16));
        assert!(!prefix_overlap(v4("198.19.0.1"), 32, v4("198.18.0.0"), 16));
        assert!(address_in_tunnel_space(v4("172.19.0.2")));
        assert!(!address_in_tunnel_space(v4("172.20.0.1")));
        assert!(address_in_fake_ip_space("fc00::1".parse().unwrap()));
        assert!(!address_in_fake_ip_space("fc04::1".parse().unwrap()));
    }
}
