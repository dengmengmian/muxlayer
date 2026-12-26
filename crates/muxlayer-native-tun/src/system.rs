//! System-operation boundary for the native TUN helper.
//!
//! The helper needs a very small set of privileged operations: create/verify
//! interface addresses and MTU, discover the physical default route, inspect a
//! route, add a route owned by this session and conditionally remove it. The
//! trait keeps these operations injectable so all transaction, conflict and
//! cleanup rules are exercised deterministically without touching the host.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};

use crate::config::NativeTunAddress;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    V4,
    V6,
}

impl Family {
    pub fn of(address: IpAddr) -> Self {
        if address.is_ipv4() {
            Self::V4
        } else {
            Self::V6
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultRoute {
    /// Physical interface that currently owns the operating-system default
    /// route for this address family.
    pub interface: String,
    pub gateway: Option<IpAddr>,
}

impl DefaultRoute {
    /// A default route owned by any utun is a third-party VPN / another tunnel
    /// stack. The helper must never fight it.
    pub fn is_external_tunnel(&self) -> bool {
        let lower = self.interface.to_ascii_lowercase();
        self.interface == "lo0"
            || self.interface.is_empty()
            || ["utun", "tun", "tap", "ppp", "ipsec", "gif", "stf", "wg"]
                .iter()
                .any(|prefix| lower.starts_with(prefix))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteSpec {
    pub destination: IpAddr,
    pub prefix_len: u8,
    /// Physical gateway for a bypass host route; `None` for an interface
    /// route into the TUN (`interface` = utunN).
    pub gateway: Option<IpAddr>,
    /// Interface this route is expected to use.
    pub interface: String,
    /// Optional interface scope (`route -ifscope`) for a physical bypass
    /// mirror route. Scoped routes are used only by sockets bound to this
    /// interface (`IP_BOUND_IF`), so they never take traffic away from the TUN.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ifscope: Option<String>,
}

impl RouteSpec {
    pub fn tunnel_route(destination: IpAddr, prefix_len: u8, ifname: &str) -> Self {
        Self {
            destination,
            prefix_len,
            gateway: None,
            interface: ifname.to_owned(),
            ifscope: None,
        }
    }

    pub fn bypass_route(destination: IpAddr, gateway: IpAddr, physical_interface: &str) -> Self {
        let prefix_len = if destination.is_ipv4() { 32 } else { 128 };
        Self {
            destination,
            prefix_len,
            gateway: Some(gateway),
            interface: physical_interface.to_owned(),
            ifscope: None,
        }
    }

    /// Physical, interface-scoped mirror of a tunnel capture prefix. The
    /// mirror shares the capture prefix but is only visible to sockets bound
    /// to the physical interface (for example the gateway's anti-recursion
    /// `IP_BOUND_IF` sockets), so top-level traffic still follows the TUN.
    pub fn mirror_route(
        destination: IpAddr,
        prefix_len: u8,
        gateway: IpAddr,
        physical_interface: &str,
    ) -> Self {
        Self {
            destination,
            prefix_len,
            gateway: Some(gateway),
            interface: physical_interface.to_owned(),
            ifscope: Some(physical_interface.to_owned()),
        }
    }

    pub fn validate(&self) -> Result<(), MeshError> {
        if self.interface.is_empty()
            || self.interface.len() > 64
            || self
                .interface
                .chars()
                .any(|character| character.is_whitespace() || character.is_control())
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                "route interface must be a non-empty, whitespace-free name",
            ));
        }
        let max_prefix = if self.destination.is_ipv4() { 32 } else { 128 };
        if self.prefix_len > max_prefix {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                format!("route prefix /{} exceeds /{max_prefix}", self.prefix_len),
            ));
        }
        if let Some(scope) = &self.ifscope {
            if scope.is_empty()
                || scope.len() > 64
                || scope
                    .chars()
                    .any(|character| character.is_whitespace() || character.is_control())
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "route ifscope must be a non-empty, whitespace-free interface name",
                ));
            }
            if scope != &self.interface {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "route ifscope must match its physical interface",
                ));
            }
            let lower = scope.to_ascii_lowercase();
            if scope == "lo0"
                || ["utun", "tun", "tap", "ppp", "ipsec", "gif", "stf", "wg"]
                    .iter()
                    .any(|prefix| lower.starts_with(prefix))
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "route ifscope must belong to a physical interface, not a tunnel or loopback",
                ));
            }
        }
        if let Some(gateway) = self.gateway {
            if gateway.is_ipv4() != self.destination.is_ipv4() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "route gateway and destination use different address families",
                ));
            }
            let max = if gateway.is_ipv4() { 32 } else { 128 };
            if self.prefix_len != max && self.ifscope.is_none() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "a gateway bypass route must be a host route",
                ));
            }
        }
        Ok(())
    }

    /// A representative unicast address inside the prefix used to read the
    /// kernel's current route (`route -n get`). Host routes probe themselves.
    pub fn probe_address(&self) -> IpAddr {
        match (self.destination, self.prefix_len) {
            (IpAddr::V4(destination), 32) => IpAddr::V4(destination),
            (IpAddr::V4(destination), prefix) => {
                let mask = if prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - u32::from(prefix))
                };
                let network = u32::from(destination) & mask;
                IpAddr::V4(std::net::Ipv4Addr::from(network | 1))
            }
            (IpAddr::V6(destination), 128) => IpAddr::V6(destination),
            (IpAddr::V6(destination), 1) if destination.is_unspecified() => {
                // ::/1 contains the unspecified/loopback space; probe a normal
                // global address inside the prefix.
                IpAddr::V6("2000::1".parse().expect("static probe"))
            }
            (IpAddr::V6(_), 1) => IpAddr::V6("f000::1".parse().expect("static probe")),
            (IpAddr::V6(destination), prefix) => {
                let octets = destination.octets();
                let mut value = u128::from_be_bytes(octets);
                let mask = u128::MAX << (128 - u32::from(prefix));
                value = (value & mask) | 1;
                IpAddr::V6(std::net::Ipv6Addr::from(value))
            }
        }
    }

    /// Several deterministic probe addresses inside the prefix. A single probe
    /// can be shadowed by a more specific third-party route (for example an
    /// enterprise IPv6 2000::/3 route inside ::/1); ownership verification tries
    /// all of them before concluding the route is absent or replaced.
    pub fn probe_addresses(&self) -> Vec<IpAddr> {
        let single = self.probe_address();
        if self.prefix_len >= (if self.destination.is_ipv4() { 32 } else { 128 }) {
            return vec![single];
        }
        match (self.destination, self.prefix_len) {
            (IpAddr::V4(address), 1) if address == Ipv4Addr::new(0, 0, 0, 0) => vec![
                single,
                IpAddr::V4(Ipv4Addr::new(64, 0, 0, 1)),
                IpAddr::V4(Ipv4Addr::new(100, 64, 0, 2)),
                IpAddr::V4(Ipv4Addr::new(126, 0, 0, 1)),
            ],
            (IpAddr::V4(address), 1) if address == Ipv4Addr::new(128, 0, 0, 0) => vec![
                single,
                IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
                IpAddr::V4(Ipv4Addr::new(198, 51, 100, 1)),
                IpAddr::V4(Ipv4Addr::new(203, 0, 113, 1)),
            ],
            (IpAddr::V6(address), 1) if address.is_unspecified() => vec![
                single,
                "2001:db8::1".parse().expect("static probe"),
                "2400::1".parse().expect("static probe"),
                "3fff::1".parse().expect("static probe"),
            ],
            (IpAddr::V6(address), 1)
                if address == std::net::Ipv6Addr::new(0x8000, 0, 0, 0, 0, 0, 0, 0) =>
            {
                vec![
                    single,
                    "a000::1".parse().expect("static probe"),
                    "c000::1".parse().expect("static probe"),
                    "f000::1".parse().expect("static probe"),
                ]
            }
            (IpAddr::V4(destination), prefix) => {
                let mask = u32::MAX << (32 - u32::from(prefix.min(32)));
                let network = u32::from(destination) & mask;
                let last = network | !mask;
                let mut probes = vec![single];
                if prefix <= 30 && last > network + 1 {
                    probes.push(IpAddr::V4(Ipv4Addr::from(last - 1)));
                }
                probes
            }
            (IpAddr::V6(destination), prefix) => {
                let mask = u128::MAX << (128 - u32::from(prefix.min(128)));
                let network = u128::from(destination) & mask;
                let last = network | !mask;
                let mut probes = vec![single];
                if prefix <= 126 && last > network + 1 {
                    probes.push(IpAddr::V6(Ipv6Addr::from(last - 1)));
                }
                probes
            }
        }
    }

    pub fn describe(&self) -> String {
        let mut text = format!("{}/{}", self.destination, self.prefix_len);
        if let Some(gateway) = self.gateway {
            text.push_str(&format!(" via {gateway} dev {}", self.interface));
        } else {
            text.push_str(&format!(" dev {}", self.interface));
        }
        if let Some(scope) = &self.ifscope {
            text.push_str(&format!(" ifscope {scope}"));
        }
        text
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteLookup {
    pub destination: Option<IpAddr>,
    pub prefix_len: Option<u8>,
    pub interface: String,
    pub gateway: Option<IpAddr>,
    /// macOS derived this host route from a broader route (WASCLONED). A
    /// cloned route is not an explicit foreign policy for the destination.
    pub cloned: bool,
}

impl RouteLookup {
    /// True when the kernel route for `route` is exactly owned by the expected
    /// interface (and gateway, when applicable).
    pub fn matches(&self, route: &RouteSpec) -> bool {
        // A kernel-derived WASCLONED route (for example a host route cloned
        // from the physical default) is never our explicit route.
        if self.cloned || self.interface != route.interface {
            return false;
        }
        self.prefix_len == Some(route.prefix_len)
            && self.gateway == route.gateway
            && self.destination == Some(route.destination)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteDeleteOutcome {
    Removed,
    AlreadyAbsent,
    Conflict(String),
}

pub(crate) enum RouteOwnership {
    Owned,
    Absent,
    Conflict(String),
}

/// Use the same scoped probes before and after a conditional route deletion.
/// If all lookups hit more specific routes, the original may still be present.
pub(crate) fn route_ownership(
    system: &dyn NativeSystem,
    route: &RouteSpec,
) -> Result<RouteOwnership, MeshError> {
    route_ownership_with_peers(system, route, &[])
}

/// Same ownership check, with the other still-owned routes of this same
/// transaction (for example the interface-scoped mirror of a capture route).
/// A probe that lands on one of those companions proves only that the route
/// being checked is gone; it is not a third-party takeover. Routes outside
/// `owned_peers` keep the strict conflict classification.
pub(crate) fn route_ownership_with_peers(
    system: &dyn NativeSystem,
    route: &RouteSpec,
    owned_peers: &[RouteSpec],
) -> Result<RouteOwnership, MeshError> {
    let mut owned = false;
    let mut shadowed = true;
    for probe in route.probe_addresses() {
        let Some(lookup) = system.route_lookup_for(route, probe)? else {
            shadowed = false;
            continue;
        };
        let Some(prefix) = lookup.prefix_len else {
            return Ok(RouteOwnership::Conflict(
                "route lookup returned no prefix; absence is not provable".to_owned(),
            ));
        };
        if lookup.matches(route) {
            owned = true;
        } else if owned_peers
            .iter()
            .any(|peer| peer != route && lookup.matches(peer))
        {
            // Our own companion route (a scoped mirror) is still present.
        } else if !lookup.cloned && prefix == route.prefix_len {
            return Ok(RouteOwnership::Conflict(format!(
                "route now belongs to {} (gateway {:?})",
                lookup.interface, lookup.gateway
            )));
        }
        // A WASCLONED host can hide its parent prefix just like an explicit host.
        shadowed &= prefix > route.prefix_len;
    }
    if owned {
        Ok(RouteOwnership::Owned)
    } else if shadowed {
        Ok(RouteOwnership::Conflict(
            "every probe is shadowed by a more specific route; route absence is not provable"
                .to_owned(),
        ))
    } else {
        Ok(RouteOwnership::Absent)
    }
}

pub trait NativeSystem: Send + Sync {
    fn default_route(&self, family: Family) -> Result<Option<DefaultRoute>, MeshError>;
    fn interface_exists(&self, ifname: &str) -> bool;
    fn interface_addresses(&self) -> Result<Vec<(String, IpAddr)>, MeshError>;
    fn configure_interface(
        &self,
        ifname: &str,
        addresses: &[NativeTunAddress],
        mtu: u16,
    ) -> Result<(), MeshError>;
    fn verify_interface(
        &self,
        ifname: &str,
        addresses: &[NativeTunAddress],
        mtu: u16,
    ) -> Result<(), MeshError>;
    fn add_route(&self, route: &RouteSpec) -> Result<(), MeshError>;
    /// Deletes the route only when the kernel still shows it as owned by this
    /// route spec. A route now pointing elsewhere is a conflict and is kept.
    fn delete_route_if_owned(
        &self,
        route: &RouteSpec,
        owned_peers: &[RouteSpec],
    ) -> Result<RouteDeleteOutcome, MeshError>;
    fn route_lookup(&self, destination: IpAddr) -> Result<Option<RouteLookup>, MeshError>;
    /// Scoped lookup used for interface-scoped physical mirror routes.
    fn route_lookup_scoped(
        &self,
        destination: IpAddr,
        ifscope: &str,
    ) -> Result<Option<RouteLookup>, MeshError> {
        let _ = ifscope;
        self.route_lookup(destination)
    }
    /// Looks up the kernel route corresponding to `route`, honoring ifscope.
    fn route_lookup_for(
        &self,
        route: &RouteSpec,
        destination: IpAddr,
    ) -> Result<Option<RouteLookup>, MeshError> {
        match route.ifscope.as_deref() {
            Some(scope) => self.route_lookup_scoped(destination, scope),
            None => self.route_lookup(destination),
        }
    }
}

/// Command-line arguments for `route`. Kept pure so tests can assert the exact
/// argument vectors without executing anything.
pub fn route_command_args(verb: &str, route: &RouteSpec) -> Vec<String> {
    let mut args = vec!["-n".to_owned(), verb.to_owned()];
    if route.destination.is_ipv6() {
        args.push("-inet6".to_owned());
    }
    if let Some(gateway) = route.gateway {
        let max = if route.destination.is_ipv4() { 32 } else { 128 };
        if route.prefix_len == max {
            args.push("-host".to_owned());
            args.push(route.destination.to_string());
        } else {
            args.push("-net".to_owned());
            args.push(format!("{}/{}", route.destination, route.prefix_len));
        }
        if let IpAddr::V6(v6) = gateway {
            // Link-local IPv6 gateways require a scope; the physical default
            // gateway is normally global, but carrying the scope keeps the
            // command correct if a router advertises a link-local next hop.
            if (v6.segments()[0] & 0xffc0) == 0xfe80 {
                args.push(format!("{gateway}%{}", route.interface));
            } else {
                args.push(gateway.to_string());
            }
        } else {
            args.push(gateway.to_string());
        }
    } else {
        if (route.prefix_len == 32 && route.destination.is_ipv4())
            || (route.prefix_len == 128 && route.destination.is_ipv6())
        {
            args.push("-host".to_owned());
            args.push(route.destination.to_string());
        } else {
            args.push("-net".to_owned());
            args.push(format!("{}/{}", route.destination, route.prefix_len));
        }
        args.push("-interface".to_owned());
        args.push(route.interface.clone());
    }
    if let Some(scope) = &route.ifscope {
        args.push("-ifscope".to_owned());
        args.push(scope.clone());
    }
    args
}

/// Argument vector for `ifconfig <ifname> inet|inet6 ...` while configuring
/// the newly created utun. Kept pure for tests.
pub fn interface_config_args(ifname: &str, address: &NativeTunAddress) -> Vec<String> {
    match address.address {
        IpAddr::V4(v4) => {
            let mask = u32::MAX << (32 - u32::from(address.prefix_len));
            let peer = match address.prefix_len {
                32 => v4,
                0 => v4,
                _prefix => {
                    let network = u32::from(v4) & mask;
                    let broadcast = network | !mask;
                    let next = u32::from(v4).wrapping_add(1);
                    if next != network && next != broadcast {
                        std::net::Ipv4Addr::from(next)
                    } else {
                        std::net::Ipv4Addr::from(u32::from(v4).wrapping_sub(1))
                    }
                }
            };
            vec![
                ifname.to_owned(),
                "inet".to_owned(),
                v4.to_string(),
                peer.to_string(),
                "netmask".to_owned(),
                std::net::Ipv4Addr::from(mask).to_string(),
            ]
        }
        IpAddr::V6(v6) => vec![
            ifname.to_owned(),
            "inet6".to_owned(),
            format!("{v6}/{}", address.prefix_len),
        ],
    }
}

#[cfg(test)]
pub mod fake {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use super::*;

    #[derive(Debug, Default)]
    pub struct FakeSystem {
        pub default_v4: Mutex<Option<DefaultRoute>>,
        pub default_v6: Mutex<Option<DefaultRoute>>,
        pub interfaces: Mutex<BTreeMap<String, Vec<IpAddr>>>,
        pub routes: Mutex<Vec<RouteSpec>>,
        pub lookups: Mutex<BTreeMap<IpAddr, RouteLookup>>,
        pub configured: Mutex<Vec<(String, Vec<NativeTunAddress>, u16)>>,
        pub calls: Mutex<Vec<String>>,
        pub fail_configure: Mutex<bool>,
        pub fail_route_add: Mutex<Option<usize>>,
        pub conflicting_route_adds: Mutex<usize>,
    }

    impl FakeSystem {
        pub fn with_physical_default(interface: &str, v4: &str, v6: Option<&str>) -> Self {
            let system = Self::default();
            *system.default_v4.lock().unwrap() = Some(DefaultRoute {
                interface: interface.to_owned(),
                gateway: Some(v4.parse().unwrap()),
            });
            *system.default_v6.lock().unwrap() = v6.map(|gateway| DefaultRoute {
                interface: interface.to_owned(),
                gateway: Some(gateway.parse().unwrap()),
            });
            *system.interfaces.lock().unwrap() =
                BTreeMap::from([(interface.to_owned(), vec![v4.parse().unwrap()])]);
            system
        }

        pub fn add_existing_route(&self, route: RouteSpec) {
            self.routes.lock().unwrap().push(route);
        }

        pub fn route_strings(&self) -> Vec<String> {
            let mut routes: Vec<String> = self
                .routes
                .lock()
                .unwrap()
                .iter()
                .map(RouteSpec::describe)
                .collect();
            routes.sort();
            routes
        }

        pub fn call_log(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn index_of(&self, route: &RouteSpec) -> Option<usize> {
            self.routes
                .lock()
                .unwrap()
                .iter()
                .position(|current| current == route)
        }
    }

    impl NativeSystem for FakeSystem {
        fn default_route(&self, family: Family) -> Result<Option<DefaultRoute>, MeshError> {
            Ok(match family {
                Family::V4 => self.default_v4.lock().unwrap().clone(),
                Family::V6 => self.default_v6.lock().unwrap().clone(),
            })
        }

        fn interface_exists(&self, ifname: &str) -> bool {
            self.interfaces.lock().unwrap().contains_key(ifname)
        }

        fn interface_addresses(&self) -> Result<Vec<(String, IpAddr)>, MeshError> {
            let mut addresses = Vec::new();
            for (name, list) in self.interfaces.lock().unwrap().iter() {
                for address in list {
                    addresses.push((name.clone(), *address));
                }
            }
            Ok(addresses)
        }

        fn configure_interface(
            &self,
            ifname: &str,
            addresses: &[NativeTunAddress],
            mtu: u16,
        ) -> Result<(), MeshError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("configure {ifname} mtu={mtu}"));
            if *self.fail_configure.lock().unwrap() {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    "injected configure failure",
                ));
            }
            self.configured
                .lock()
                .unwrap()
                .push((ifname.to_owned(), addresses.to_vec(), mtu));
            self.interfaces.lock().unwrap().insert(
                ifname.to_owned(),
                addresses.iter().map(|address| address.address).collect(),
            );
            Ok(())
        }

        fn verify_interface(
            &self,
            ifname: &str,
            addresses: &[NativeTunAddress],
            mtu: u16,
        ) -> Result<(), MeshError> {
            self.calls.lock().unwrap().push(format!("verify {ifname}"));
            let interfaces = self.interfaces.lock().unwrap();
            let Some(current) = interfaces.get(ifname) else {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!("{ifname} is missing after configure"),
                ));
            };
            for address in addresses {
                if !current.contains(&address.address) {
                    return Err(MeshError::with_context(
                        ErrorCode::TunOpenFailed,
                        format!("{} was not assigned to {ifname}", address.address),
                    ));
                }
            }
            let _ = mtu;
            Ok(())
        }

        fn add_route(&self, route: &RouteSpec) -> Result<(), MeshError> {
            route.validate()?;
            self.calls
                .lock()
                .unwrap()
                .push(format!("add {}", route.describe()));
            if let Some(index) = *self.fail_route_add.lock().unwrap() {
                let failures = *self.conflicting_route_adds.lock().unwrap();
                *self.conflicting_route_adds.lock().unwrap() = failures + 1;
                if failures == index {
                    return Err(MeshError::with_context(
                        ErrorCode::RouteApplyFailed,
                        format!("injected route failure for {}", route.describe()),
                    ));
                }
            }
            if self.index_of(route).is_some() {
                return Err(MeshError::with_context(
                    ErrorCode::RouteApplyFailed,
                    "route already exists",
                ));
            }
            self.routes.lock().unwrap().push(route.clone());
            Ok(())
        }

        fn delete_route_if_owned(
            &self,
            route: &RouteSpec,
            owned_peers: &[RouteSpec],
        ) -> Result<RouteDeleteOutcome, MeshError> {
            match route_ownership_with_peers(self, route, owned_peers)? {
                RouteOwnership::Owned => {}
                RouteOwnership::Absent => return Ok(RouteDeleteOutcome::AlreadyAbsent),
                RouteOwnership::Conflict(reason) => {
                    return Ok(RouteDeleteOutcome::Conflict(reason))
                }
            }
            self.calls
                .lock()
                .unwrap()
                .push(format!("delete {}", route.describe()));
            let Some(index) = self.index_of(route) else {
                return Ok(RouteDeleteOutcome::AlreadyAbsent);
            };
            self.routes.lock().unwrap().remove(index);
            Ok(RouteDeleteOutcome::Removed)
        }

        fn route_lookup(&self, destination: IpAddr) -> Result<Option<RouteLookup>, MeshError> {
            if let Some(lookup) = self.lookups.lock().unwrap().get(&destination) {
                return Ok(Some(lookup.clone()));
            }
            if let Ok(Some(lookup)) = self.lookup_existing(destination, None) {
                return Ok(Some(lookup));
            }
            Ok(None)
        }

        fn route_lookup_scoped(
            &self,
            destination: IpAddr,
            ifscope: &str,
        ) -> Result<Option<RouteLookup>, MeshError> {
            self.lookup_existing(destination, Some(ifscope))
        }
    }

    impl FakeSystem {
        fn lookup_existing(
            &self,
            destination: IpAddr,
            ifscope: Option<&str>,
        ) -> Result<Option<RouteLookup>, MeshError> {
            let routes = self.routes.lock().unwrap();
            // Most specific route that covers the destination for this scope.
            // Interface-scoped routes are invisible to the global lookup and
            // only match a lookup scoped to the same interface.
            let mut best: Option<&RouteSpec> = None;
            for route in routes.iter() {
                if route.ifscope.as_deref() != ifscope {
                    continue;
                }
                if covers(route, destination) {
                    let replace = match best {
                        None => true,
                        Some(current) => route.prefix_len >= current.prefix_len,
                    };
                    if replace {
                        best = Some(route);
                    }
                }
            }
            if let Some(route) = best {
                return Ok(Some(RouteLookup {
                    destination: Some(route.destination),
                    prefix_len: Some(route.prefix_len),
                    interface: route.interface.clone(),
                    gateway: route.gateway,
                    cloned: false,
                }));
            }
            let default = if destination.is_ipv4() {
                self.default_v4.lock().unwrap().clone()
            } else {
                self.default_v6.lock().unwrap().clone()
            };
            Ok(default.map(|default| RouteLookup {
                destination: None,
                prefix_len: Some(0),
                interface: default.interface,
                gateway: default.gateway,
                cloned: true,
            }))
        }
    }

    fn covers(route: &RouteSpec, destination: IpAddr) -> bool {
        if route.destination.is_ipv4() != destination.is_ipv4() {
            return false;
        }
        match (route.destination, destination) {
            (IpAddr::V4(network), IpAddr::V4(address)) => {
                let mask = if route.prefix_len == 0 {
                    0
                } else {
                    u32::MAX << (32 - u32::from(route.prefix_len))
                };
                u32::from(network) & mask == u32::from(address) & mask
            }
            (IpAddr::V6(network), IpAddr::V6(address)) => {
                let mask = if route.prefix_len == 0 {
                    0
                } else {
                    u128::MAX << (128 - u32::from(route.prefix_len))
                };
                u128::from(network) & mask == u128::from(address) & mask
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_commands_are_exact_and_never_shell_out() {
        let tunnel = RouteSpec::tunnel_route("0.0.0.0".parse().unwrap(), 1, "utun7");
        assert_eq!(
            route_command_args("add", &tunnel),
            vec!["-n", "add", "-net", "0.0.0.0/1", "-interface", "utun7"]
        );
        let bypass = RouteSpec::bypass_route(
            "203.0.113.7".parse().unwrap(),
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        assert_eq!(
            route_command_args("add", &bypass),
            vec!["-n", "add", "-host", "203.0.113.7", "10.9.9.1"]
        );
        let v6 = RouteSpec::tunnel_route("::".parse().unwrap(), 1, "utun7");
        assert_eq!(
            route_command_args("delete", &v6),
            vec![
                "-n",
                "delete",
                "-inet6",
                "-net",
                "::/1",
                "-interface",
                "utun7"
            ]
        );
    }

    #[test]
    fn scoped_mirror_route_commands_and_validation() {
        let mirror = RouteSpec::mirror_route(
            "0.0.0.0".parse().unwrap(),
            1,
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        assert_eq!(
            route_command_args("add", &mirror),
            vec![
                "-n",
                "add",
                "-net",
                "0.0.0.0/1",
                "10.9.9.1",
                "-ifscope",
                "en1"
            ]
        );
        assert_eq!(
            route_command_args("delete", &mirror),
            vec![
                "-n",
                "delete",
                "-net",
                "0.0.0.0/1",
                "10.9.9.1",
                "-ifscope",
                "en1"
            ]
        );
        assert!(mirror.validate().is_ok());
        assert_eq!(
            mirror.describe(),
            "0.0.0.0/1 via 10.9.9.1 dev en1 ifscope en1"
        );
        let mismatch = RouteSpec {
            ifscope: Some("en0".to_owned()),
            ..mirror.clone()
        };
        assert!(mismatch.validate().is_err());
        let tunnel_scope = RouteSpec {
            interface: "utun7".to_owned(),
            ifscope: Some("utun7".to_owned()),
            ..mirror
        };
        assert!(tunnel_scope.validate().is_err());
    }

    #[test]
    fn route_spec_validation_rejects_mixed_family_and_bad_interface() {
        let bad_gateway = RouteSpec {
            destination: "203.0.113.7".parse().unwrap(),
            prefix_len: 32,
            gateway: Some("2001:db8::1".parse().unwrap()),
            interface: "en1".to_owned(),
            ifscope: None,
        };
        assert!(bad_gateway.validate().is_err());
        let bad_prefix = RouteSpec {
            destination: "203.0.113.7".parse().unwrap(),
            prefix_len: 24,
            gateway: Some("10.9.9.1".parse().unwrap()),
            interface: "en1".to_owned(),
            ifscope: None,
        };
        assert!(bad_prefix.validate().is_err());
        let bad_name = RouteSpec {
            destination: "0.0.0.0".parse().unwrap(),
            prefix_len: 1,
            gateway: None,
            interface: "utun 7".to_owned(),
            ifscope: None,
        };
        assert!(bad_name.validate().is_err());
    }

    #[test]
    fn probe_addresses_land_inside_their_prefixes() {
        let routes = [
            RouteSpec::tunnel_route("0.0.0.0".parse().unwrap(), 1, "utun1"),
            RouteSpec::tunnel_route("128.0.0.0".parse().unwrap(), 1, "utun1"),
            RouteSpec::tunnel_route("::".parse().unwrap(), 1, "utun1"),
            RouteSpec::tunnel_route("8000::".parse().unwrap(), 1, "utun1"),
        ];
        assert_eq!(
            routes[0].probe_address(),
            "0.0.0.1".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            routes[1].probe_address(),
            "128.0.0.1".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            routes[2].probe_address(),
            "2000::1".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            routes[3].probe_address(),
            "f000::1".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn interface_command_vectors_match_point_to_point_semantics() {
        assert_eq!(
            interface_config_args("utun7", &NativeTunAddress::v4()),
            vec![
                "utun7",
                "inet",
                "172.19.0.1",
                "172.19.0.2",
                "netmask",
                "255.255.255.252"
            ]
        );
        assert_eq!(
            interface_config_args("utun7", &NativeTunAddress::v6()),
            vec!["utun7", "inet6", "fdfe:dcba:9876::1/126"]
        );
    }

    #[test]
    fn route_lookup_match_requires_owned_interface_and_gateway() {
        let route = RouteSpec::tunnel_route("0.0.0.0".parse().unwrap(), 1, "utun7");
        let lookup = RouteLookup {
            destination: Some("0.0.0.0".parse().unwrap()),
            prefix_len: Some(1),
            interface: "utun7".to_owned(),
            gateway: None,
            cloned: false,
        };
        assert!(lookup.matches(&route));
        let foreign = RouteLookup {
            interface: "utun9".to_owned(),
            ..lookup.clone()
        };
        assert!(!foreign.matches(&route));

        let bypass = RouteSpec::bypass_route(
            "203.0.113.7".parse().unwrap(),
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        let lookup = RouteLookup {
            destination: Some("203.0.113.7".parse().unwrap()),
            prefix_len: Some(32),
            interface: "en1".to_owned(),
            gateway: Some("10.9.9.1".parse().unwrap()),
            cloned: false,
        };
        assert!(lookup.matches(&bypass));
        for destination in [None, Some("203.0.113.8".parse().unwrap())] {
            let other = RouteLookup {
                destination,
                ..lookup.clone()
            };
            assert!(!other.matches(&bypass), "unproven destination: {other:?}");
        }
        let cloned_default = RouteLookup {
            cloned: true,
            ..lookup.clone()
        };
        assert!(
            !cloned_default.matches(&bypass),
            "a WASCLONED route derived from the physical default is not our explicit bypass"
        );
        let wrong_gateway = RouteLookup {
            gateway: Some("10.9.9.2".parse().unwrap()),
            ..lookup.clone()
        };
        assert!(!wrong_gateway.matches(&bypass));
    }

    #[test]
    fn own_mirror_peer_is_not_a_third_party_conflict_after_capture_route_removal() {
        // Real kernel observation: after the utun capture route is deleted
        // while its interface-scoped mirror is still installed, an unscoped
        // route lookup falls through to that mirror route (flags include
        // IFSCOPE,GLOBAL). It must not be classified as a foreign takeover.
        let system = crate::system::fake::FakeSystem::default();
        let tunnel = RouteSpec::tunnel_route("0.0.0.0".parse().unwrap(), 1, "utun7");
        let mirror = RouteSpec::mirror_route(
            "0.0.0.0".parse().unwrap(),
            1,
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        system.lookups.lock().unwrap().insert(
            "0.0.0.1".parse().unwrap(),
            RouteLookup {
                destination: Some("0.0.0.0".parse().unwrap()),
                prefix_len: Some(1),
                interface: "en1".to_owned(),
                gateway: Some("10.9.9.1".parse().unwrap()),
                cloned: false,
            },
        );
        assert!(matches!(
            route_ownership(&system, &tunnel),
            Ok(RouteOwnership::Conflict(_))
        ));
        assert!(matches!(
            route_ownership_with_peers(&system, &tunnel, std::slice::from_ref(&mirror)),
            Ok(RouteOwnership::Absent)
        ));
        let foreign = RouteSpec::mirror_route(
            "0.0.0.0".parse().unwrap(),
            1,
            "10.9.9.2".parse().unwrap(),
            "en1",
        );
        assert!(matches!(
            route_ownership_with_peers(&system, &tunnel, &[foreign]),
            Ok(RouteOwnership::Conflict(_))
        ));
    }
}
