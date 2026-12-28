//! Platform-independent network observation model.
//!
//! The macOS adapter parses real system output into these types. Command text
//! is never stored as a route or proxy model: each field has a typed meaning,
//! and observations that cannot be attributed are marked unknown.

use std::net::{IpAddr, SocketAddr};

use meshvia_types::IpFamily;
use serde::{Deserialize, Serialize};

/// Monotonic observation generation. Consumers compare generations instead of
/// guessing whether two snapshots describe the same system state.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Hash,
)]
#[serde(transparent)]
pub struct SnapshotGeneration(pub u64);

impl SnapshotGeneration {
    pub fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceKind {
    Loopback,
    Ethernet,
    Wifi,
    Utun,
    Bridge,
    Other,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterfaceAddress {
    pub address: IpAddr,
    pub prefix_len: u8,
    pub family: IpFamily,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterfaceInfo {
    pub name: String,
    pub kind: InterfaceKind,
    pub up: bool,
    pub running: bool,
    pub mtu: Option<u32>,
    pub addresses: Vec<InterfaceAddress>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RouteDestination {
    Default,
    Prefix {
        address: IpAddr,
        prefix_len: u8,
    },
    Host {
        address: IpAddr,
    },
    /// The platform printed a destination that could not be parsed without
    /// guessing. Kept visible so conflict detection never silently drops it.
    Unparsed {
        display: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteEntry {
    pub destination: RouteDestination,
    pub gateway: Option<String>,
    pub interface: String,
    pub flags: Vec<String>,
    pub family: IpFamily,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultRoute {
    pub family: IpFamily,
    pub gateway: Option<String>,
    pub interface: String,
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsResolver {
    /// Resolver index from the system configuration.
    pub id: String,
    /// Empty means the resolver applies to all domains.
    pub domains: Vec<String>,
    pub nameservers: Vec<IpAddr>,
    /// Interface scope when the resolver is scoped to one link.
    pub interface: Option<String>,
    pub reachable: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyEndpoint {
    pub host: String,
    pub port: u16,
}

impl ProxyEndpoint {
    /// A stable, credential-free representation. Never include userinfo.
    pub fn label(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub fn is_loopback(&self) -> bool {
        self.host == "localhost"
            || self
                .host
                .parse::<std::net::IpAddr>()
                .map(|address| address.is_loopback())
                .unwrap_or(false)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemProxyConfig {
    pub http: Option<ProxyEndpoint>,
    pub https: Option<ProxyEndpoint>,
    pub socks: Option<ProxyEndpoint>,
    pub pac_url: Option<String>,
    pub bypass: Vec<String>,
    /// True only when the platform actually reported proxy settings.
    pub observed: bool,
}

impl SystemProxyConfig {
    pub fn endpoints(&self) -> impl Iterator<Item = (&'static str, &ProxyEndpoint)> {
        [
            self.http.as_ref().map(|endpoint| ("http", endpoint)),
            self.https.as_ref().map(|endpoint| ("https", endpoint)),
            self.socks.as_ref().map(|endpoint| ("socks", endpoint)),
        ]
        .into_iter()
        .flatten()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyScheme {
    Http,
    Https,
    Socks5,
    Socks5h,
}

/// Proxy environment of **this MeshVia process only**. Other processes'
/// environments are not readable without special privileges and are never
/// guessed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyEnvironment {
    pub http: Option<ProxyEndpoint>,
    pub https: Option<ProxyEndpoint>,
    pub all: Option<ProxyEndpoint>,
    pub all_scheme: Option<ProxyScheme>,
    pub no_proxy: Vec<String>,
    /// Variable names observed, without values. Values may contain credentials.
    pub variables: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyListener {
    pub pid: u32,
    pub process: String,
    pub address: SocketAddr,
    /// Loopback-only listeners are the only P0 discovery candidates. A public
    /// or LAN listener is shown but never auto-probed as a local proxy.
    pub loopback: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderOwnership {
    /// No reliable mapping from the service to an interface is available.
    Unknown,
    /// A platform API explicitly attributes a resource to the provider.
    Observed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VpnProvider {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub running: bool,
    pub pids: Vec<u32>,
    pub ownership: ProviderOwnership,
    /// Interface explicitly reported for this connected system service.
    #[serde(default)]
    pub interface: Option<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeshObservation {
    /// Interface the Mesh underlay is configured to bind, when known.
    pub underlay_interface: Option<String>,
    /// Controller hosts configured by the user (hostnames only, no URLs with
    /// credentials). Used only for route/conflict diagnostics.
    pub controller_hosts: Vec<String>,
    /// Policy label from the control plane (`direct`, `environment`, ...).
    pub control_plane_policy: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSnapshot {
    pub generation: SnapshotGeneration,
    pub observed_at_ms: u64,
    pub platform: String,
    pub interfaces: Vec<InterfaceInfo>,
    pub routes: Vec<RouteEntry>,
    pub default_routes: Vec<DefaultRoute>,
    pub dns_resolvers: Vec<DnsResolver>,
    pub system_proxy: SystemProxyConfig,
    pub process_proxy: ProxyEnvironment,
    pub proxy_listeners: Vec<ProxyListener>,
    pub vpn_providers: Vec<VpnProvider>,
    pub mesh: Option<MeshObservation>,
    /// Explicit gaps in the observation. A missing interface or unreadable
    /// system setting must be visible, not treated as "nothing there".
    pub limitations: Vec<String>,
}

impl NetworkSnapshot {
    pub fn interface(&self, name: &str) -> Option<&InterfaceInfo> {
        self.interfaces
            .iter()
            .find(|interface| interface.name == name)
    }

    pub fn default_route(&self, family: IpFamily) -> Option<&DefaultRoute> {
        self.default_routes
            .iter()
            .find(|route| route.family == family)
    }

    pub fn interface_kind(&self, name: &str) -> InterfaceKind {
        self.interface(name)
            .map(|interface| interface.kind)
            .unwrap_or(InterfaceKind::Unknown)
    }

    pub fn utun_interfaces(&self) -> impl Iterator<Item = &InterfaceInfo> {
        self.interfaces
            .iter()
            .filter(|interface| interface.kind == InterfaceKind::Utun)
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn bounded_push<T>(values: &mut Vec<T>, value: T, limit: usize) {
    if values.len() < limit {
        values.push(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generations_are_monotonic_and_saturating() {
        assert_eq!(SnapshotGeneration(4).next(), SnapshotGeneration(5));
        assert_eq!(
            SnapshotGeneration(u64::MAX).next(),
            SnapshotGeneration(u64::MAX)
        );
    }

    #[test]
    fn proxy_endpoint_labels_never_include_credentials() {
        let endpoint = ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 7898,
        };
        assert_eq!(endpoint.label(), "127.0.0.1:7898");
        assert!(endpoint.is_loopback());
        assert!(!ProxyEndpoint {
            host: "10.0.0.1".to_owned(),
            port: 80
        }
        .is_loopback());
    }
}
