//! Shared Exit-platform IPC contract between the macOS privileged helper and
//! the desktop agent.
//!
//! These are wire types only: they contain no system operations and no new
//! authorization source. The helper verifies the controller-signed grant; the
//! desktop only displays what the helper actually reports.

use std::net::{IpAddr, Ipv4Addr};

use serde::{Deserialize, Serialize};

use crate::exit_node::RoutePrefix;

pub const EXIT_PLATFORM_IPC_VERSION: u16 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitReleaseMode {
    /// The user explicitly stopped the session: restore the original routes
    /// and DNS.
    Stop,
    /// The desktop is replacing a stale activation after a reconnect, or the
    /// activation failed. Keep the full-tunnel kill switch in place so managed
    /// traffic cannot silently leave through the local default route.
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitRole {
    Provider,
    Consumer,
}

/// Activation request. `grant` is the full signed grant JSON so that the
/// helper is the sole verifier; the IPC layer does not re-type the grant.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExitActivateRequest {
    pub version: u16,
    pub role: ExitRole,
    pub grant: String,
    pub network_id: String,
    pub exit_node_device_id: String,
    pub consumer_device_id: String,
    pub tunnel_ifname: String,
    #[serde(default)]
    pub egress_interface: Option<String>,
    /// Optional explicit consumer test prefixes. Empty means "derive from the
    /// grant scope", excluding any default route.
    #[serde(default)]
    pub routes: Vec<RoutePrefix>,
    /// True when this activation takes over the public IPv4 default path and
    /// installs a kill switch. Must agree with the signed grant's full_ipv4.
    #[serde(default)]
    pub full_tunnel: bool,
    /// Explicit underlay/control/management prefixes that must stay on the
    /// original physical path. The helper also keeps loopback, link-local,
    /// multicast and RFC1918 LAN connected/private paths direct.
    #[serde(default)]
    pub exclude_routes: Vec<RoutePrefix>,
    /// With an IPv4-only exit, block public IPv6 so it cannot bypass the
    /// tunnel through the local default route.
    #[serde(default)]
    pub block_ipv6: bool,
}

/// Extend an existing activation with a freshly signed grant. The grant must
/// keep the same id and bind to the same tunnel, role and devices; only its
/// `grant_generation` and time window may advance.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExitRenewRequest {
    pub version: u16,
    pub role: ExitRole,
    pub grant: String,
    pub network_id: String,
    pub exit_node_device_id: String,
    pub consumer_device_id: String,
    pub tunnel_ifname: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhysicalEgressView {
    pub name: String,
    pub kind: String,
    pub ipv4: Option<Ipv4Addr>,
    pub gateway: Option<Ipv4Addr>,
    pub primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExitCapabilitiesView {
    pub ipc_version: u16,
    pub exit_supported: bool,
    pub controller_trust_configured: bool,
    pub forwarding_enabled: bool,
    pub pf_available: bool,
    pub physical_interfaces: Vec<PhysicalEgressView>,
    pub limitations: Vec<String>,
    /// The helper's observed system resolvers for the primary physical
    /// egress. The provider advertises these so DNS follows the exit path.
    #[serde(default)]
    pub dns_servers: Vec<Ipv4Addr>,
    /// A previous full-tunnel activation is fail-closed. Public traffic is
    /// blocked until the user explicitly stops it.
    #[serde(default)]
    pub blocked: bool,
    #[serde(default)]
    pub blocked_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExitStatusView {
    pub role: ExitRole,
    /// Monotonic per-helper activation identity. A late deactivate from an
    /// older control connection must not release a newer activation that
    /// reuses the same grant id after a tunnel replacement.
    #[serde(default)]
    pub activation_id: u64,
    pub network_id: String,
    pub exit_node_device_id: String,
    pub grantee_device_id: String,
    pub grant_id: String,
    pub generation: u64,
    #[serde(default)]
    pub grant_generation: u64,
    pub expires_at_ms: u64,
    pub tunnel_ifname: String,
    pub overlay_ipv4: Ipv4Addr,
    pub egress_interface: Option<String>,
    pub egress_gateway: Option<Ipv4Addr>,
    pub anchor: String,
    pub routes: Vec<RoutePrefix>,
    pub activated_at_ms: u64,
    pub forwarding_initial: bool,
    pub forwarding_changed: bool,
    /// Full-tunnel fields. They are persisted so a helper restart can keep
    /// the kill switch and restore only on an explicit user stop.
    #[serde(default)]
    pub full_tunnel: bool,
    #[serde(default)]
    pub ipv6_blocked: bool,
    #[serde(default)]
    pub dns_servers: Vec<IpAddr>,
    #[serde(default)]
    pub exclude_routes: Vec<RoutePrefix>,
    #[serde(default)]
    pub default_route_interface: Option<String>,
}

/// Read-only observation of the helper's system resources. Every field is a
/// snapshot from fixed commands; none of them authorizes a change. Diagnostic
/// command failures are reported as text instead of failing the request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExitDiagnosticsView {
    pub captured_at_ms: u64,
    pub forwarding_v4: Option<bool>,
    pub forwarding_v6: Option<bool>,
    pub active_exit: bool,
    pub tunnel_interface: Option<String>,
    pub pf_info: String,
    pub pf_rules: String,
    pub pf_nat_rules: String,
    pub pf_states: String,
    pub route_table: String,
    pub tunnel_interface_dump: String,
}
