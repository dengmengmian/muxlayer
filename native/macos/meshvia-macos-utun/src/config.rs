//! Development network ranges and the fixed macOS command boundary.
//!
//! The privileged host only ever touches the utun it just created and routes
//! inside the development prefixes below. Commands are executed directly with
//! argument vectors (never through a shell), using absolute macOS tool paths,
//! and every value comes from a parsed `IpAddr`/prefix or the kernel-returned
//! `utunN` name.

use crate::utun::interface_exists;
use meshvia_platform::{Route, TunAddress, TunConfig};
use meshvia_types::{ErrorCode, MeshError};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::process::Command;
use std::sync::Arc;

const IFCONFIG: &str = "/sbin/ifconfig";
const ROUTE: &str = "/sbin/route";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.status == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Net {
    pub network: Ipv4Addr,
    pub prefix: u8,
}

impl Ipv4Net {
    pub fn new(address: Ipv4Addr, prefix: u8) -> Result<Self, MeshError> {
        if prefix > 32 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "IPv4 prefix exceeds 32",
            ));
        }
        let mask = ipv4_mask(prefix);
        Ok(Self {
            network: Ipv4Addr::from(u32::from(address) & u32::from(mask)),
            prefix,
        })
    }

    pub fn contains(&self, address: Ipv4Addr) -> bool {
        let mask = u32::from(ipv4_mask(self.prefix));
        u32::from(address) & mask == u32::from(self.network)
    }

    pub fn contains_route(&self, route: &Route) -> bool {
        match route.destination {
            IpAddr::V4(destination) => {
                route.prefix_len >= self.prefix && self.contains(destination)
            }
            IpAddr::V6(_) => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv6Net {
    pub network: Ipv6Addr,
    pub prefix: u8,
}

impl Ipv6Net {
    pub fn new(address: Ipv6Addr, prefix: u8) -> Result<Self, MeshError> {
        if prefix > 128 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "IPv6 prefix exceeds 128",
            ));
        }
        let mask = ipv6_mask(prefix);
        Ok(Self {
            network: Ipv6Addr::from(u128::from(address) & u128::from(mask)),
            prefix,
        })
    }

    pub fn contains(&self, address: Ipv6Addr) -> bool {
        let mask = u128::from(ipv6_mask(self.prefix));
        u128::from(address) & mask == u128::from(self.network)
    }

    pub fn contains_route(&self, route: &Route) -> bool {
        match route.destination {
            IpAddr::V6(destination) => {
                route.prefix_len >= self.prefix && self.contains(destination)
            }
            IpAddr::V4(_) => false,
        }
    }
}

fn ipv4_mask(prefix: u8) -> Ipv4Addr {
    Ipv4Addr::from(if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    })
}

fn ipv6_mask(prefix: u8) -> Ipv6Addr {
    Ipv6Addr::from(if prefix == 0 {
        0
    } else {
        u128::MAX << (128 - prefix)
    })
}

/// Fixed ranges available to the macOS UTUN development backend.
#[derive(Debug, Clone)]
pub struct DevRanges {
    pub address_v4: Ipv4Net,
    pub address_v6: Ipv6Net,
    pub routes_v4: Vec<Ipv4Net>,
    pub routes_v6: Vec<Ipv6Net>,
}

pub fn default_ranges() -> DevRanges {
    DevRanges {
        // Chosen to avoid common VPN/proxy test ranges and the machine's
        // existing full-tunnel proxy. A full-tunnel proxy may install broader
        // supernet routes; the host may add a more-specific route for these
        // dedicated test prefixes without modifying the proxy's own routes.
        address_v4: Ipv4Net::new("10.213.77.0".parse().expect("static"), 24).expect("static"),
        address_v6: Ipv6Net::new("fd7d:213:77::".parse().expect("static"), 64).expect("static"),
        routes_v4: vec![
            Ipv4Net::new("10.213.77.0".parse().expect("static"), 24).expect("static"),
            Ipv4Net::new("10.213.99.0".parse().expect("static"), 24).expect("static"),
        ],
        routes_v6: vec![
            Ipv6Net::new("fd7d:213:77::".parse().expect("static"), 64).expect("static"),
            Ipv6Net::new("fd7d:213:99::".parse().expect("static"), 64).expect("static"),
        ],
    }
}

impl DevRanges {
    /// The UI's default development tunnel plus the two explicit route-probe
    /// prefixes. Anything outside these ranges is rejected before a socket is
    /// opened.
    pub fn validate_tunnel(&self, config: &TunConfig) -> Result<(), MeshError> {
        config.validate()?;
        if !config.split_tunnel {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "development backend only supports split_tunnel=true",
            ));
        }
        if !config.dns_servers.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "development backend never changes DNS",
            ));
        }
        let mut v4 = 0usize;
        let mut v6 = 0usize;
        for address in &config.addresses {
            match address.address {
                IpAddr::V4(v4_address) => {
                    v4 += 1;
                    if address.prefix_len != self.address_v4.prefix
                        || !self.address_v4.contains(v4_address)
                    {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidConfiguration,
                            format!(
                                "IPv4 address {v4_address}/{} is outside the development range {}/{}",
                                address.prefix_len, self.address_v4.network, self.address_v4.prefix
                            ),
                        ));
                    }
                }
                IpAddr::V6(v6_address) => {
                    v6 += 1;
                    if address.prefix_len != self.address_v6.prefix
                        || !self.address_v6.contains(v6_address)
                    {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidConfiguration,
                            format!(
                                "IPv6 address {v6_address}/{} is outside the development range {}/{}",
                                address.prefix_len, self.address_v6.network, self.address_v6.prefix
                            ),
                        ));
                    }
                }
            }
        }
        if v4 != 1 || v6 != 1 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "development backend requires exactly one IPv4 and one IPv6 address",
            ));
        }
        for route in &config.routes {
            self.validate_route(route)?;
        }
        Ok(())
    }

    pub fn validate_route(&self, route: &Route) -> Result<(), MeshError> {
        let allowed = match route.destination {
            IpAddr::V4(_) => self.routes_v4.iter().any(|net| net.contains_route(route)),
            IpAddr::V6(_) => self.routes_v6.iter().any(|net| net.contains_route(route)),
        };
        if !allowed || route.prefix_len == 0 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                format!(
                    "route {}/{} is outside the development route ranges",
                    route.destination, route.prefix_len
                ),
            ));
        }
        Ok(())
    }

    pub fn route_probe_destinations(&self) -> Vec<IpAddr> {
        let mut destinations = Vec::new();
        for net in &self.routes_v4 {
            // +2 avoids both the network address and the host's own .1
            // address when checking the connected prefix.
            destinations.push(IpAddr::V4(Ipv4Addr::from(
                u32::from(net.network).wrapping_add(2),
            )));
        }
        for net in &self.routes_v6 {
            destinations.push(IpAddr::V6(Ipv6Addr::from(
                u128::from(net.network).wrapping_add(2),
            )));
        }
        destinations
    }
}

/// Low-level command runner. Tests record exact argument vectors; production
/// uses absolute macOS tools and never a shell.
pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[String]) -> Result<CommandOutput, MeshError>;
}

#[derive(Debug, Default)]
pub struct MacCommandRunner;

impl CommandRunner for MacCommandRunner {
    fn run(&self, program: &str, args: &[String]) -> Result<CommandOutput, MeshError> {
        let output = Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .output()
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!("spawning {program} failed: {error}"),
                )
            })?;
        Ok(CommandOutput {
            status: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// A specific route returned by `route -n get`. The default route is `None`:
/// it does not conflict with a dedicated, more-specific test route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteLookup {
    pub interface: String,
    pub destination: IpAddr,
    pub prefix_len: u8,
    /// True when macOS derived this host route from a broader route
    /// (`WASCLONED`). A clone is not an explicit policy for this host: a
    /// full-tunnel proxy's supernet produces a `/32` on every lookup, and
    /// refusing to install this overlay peer's own `/32` because of it would
    /// make MeshVia unusable next to such a proxy.
    pub cloned: bool,
}

/// High-level system operations used by `UtunHost`. A fake implementation lets
/// rollback and conflict logic be tested without changing the real machine.
pub trait SystemConfig: Send + Sync {
    fn configure_interface(
        &self,
        ifname: &str,
        addresses: &[TunAddress],
        mtu: u16,
    ) -> Result<(), MeshError>;
    fn verify_interface(&self, ifname: &str, addresses: &[TunAddress]) -> Result<(), MeshError>;
    fn add_route(&self, ifname: &str, route: &Route) -> Result<(), MeshError>;
    fn delete_route(&self, ifname: &str, route: &Route) -> Result<(), MeshError>;
    /// `Ok(None)` means the default route or no route. A returned route may be
    /// broader than the caller's test prefix; the caller decides whether a
    /// more-specific override is allowed.
    fn route_lookup(&self, destination: IpAddr) -> Result<Option<RouteLookup>, MeshError>;
    fn address_owner(&self, address: IpAddr) -> Result<Option<String>, MeshError>;
    fn interface_exists(&self, ifname: &str) -> bool;
}

#[derive(Clone)]
pub struct MacSystemConfig {
    runner: Arc<dyn CommandRunner>,
}

impl MacSystemConfig {
    pub fn new(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    pub fn system() -> Self {
        Self::new(Arc::new(MacCommandRunner))
    }

    fn run(
        &self,
        program: &str,
        args: &[String],
        code: ErrorCode,
    ) -> Result<CommandOutput, MeshError> {
        let output = self.runner.run(program, args)?;
        if !output.success() {
            return Err(MeshError::with_context(
                code,
                format!(
                    "{program} {} failed ({}): {}",
                    args.join(" "),
                    output.status,
                    output.stderr.trim()
                ),
            ));
        }
        Ok(output)
    }
}

impl SystemConfig for MacSystemConfig {
    fn configure_interface(
        &self,
        ifname: &str,
        addresses: &[TunAddress],
        mtu: u16,
    ) -> Result<(), MeshError> {
        for address in addresses {
            match address.address {
                IpAddr::V4(v4) => {
                    let peer = ipv4_peer(v4, address.prefix_len)?;
                    let args = vec![
                        ifname.to_owned(),
                        "inet".to_owned(),
                        v4.to_string(),
                        peer.to_string(),
                        "netmask".to_owned(),
                        ipv4_mask(address.prefix_len).to_string(),
                    ];
                    self.run(IFCONFIG, &args, ErrorCode::TunOpenFailed)?;
                }
                IpAddr::V6(v6) => {
                    let args = vec![
                        ifname.to_owned(),
                        "inet6".to_owned(),
                        format!("{v6}/{}", address.prefix_len),
                    ];
                    self.run(IFCONFIG, &args, ErrorCode::TunOpenFailed)?;
                }
            }
        }
        let args = vec![
            ifname.to_owned(),
            "mtu".to_owned(),
            mtu.to_string(),
            "up".to_owned(),
        ];
        self.run(IFCONFIG, &args, ErrorCode::TunOpenFailed)?;
        Ok(())
    }

    fn verify_interface(&self, ifname: &str, addresses: &[TunAddress]) -> Result<(), MeshError> {
        let output = self.run(IFCONFIG, &[ifname.to_owned()], ErrorCode::TunOpenFailed)?;
        if !output.stdout.contains("UP") {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("{ifname} is not up: {}", output.stdout.trim()),
            ));
        }
        let present = parse_ifconfig_addresses(&output.stdout);
        for address in addresses {
            if !present.contains(&address.address) {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!(
                        "{} was not assigned to {ifname}; ifconfig={}",
                        address.address,
                        output.stdout.trim()
                    ),
                ));
            }
        }
        Ok(())
    }

    fn add_route(&self, ifname: &str, route: &Route) -> Result<(), MeshError> {
        let args = route_args("add", Some(ifname), route);
        self.run(ROUTE, &args, ErrorCode::RouteApplyFailed)?;
        Ok(())
    }

    fn delete_route(&self, ifname: &str, route: &Route) -> Result<(), MeshError> {
        let args = route_args("delete", Some(ifname), route);
        let output = self.runner.run(ROUTE, &args)?;
        if output.success() {
            return Ok(());
        }
        // The interface may already be gone, the route may have been removed
        // with it, or this macOS version may reject `-interface` on delete.
        // Only act when the route still points at our interface, so a delete
        // without `-interface` can never remove another interface's route.
        let ours = |lookup: &Option<RouteLookup>| {
            lookup
                .as_ref()
                .map(|lookup| lookup.interface == ifname && lookup.prefix_len >= route.prefix_len)
                .unwrap_or(false)
        };
        if !ours(&self.route_lookup(route.destination)?) {
            // The route is already gone, or a broader route (for example a
            // full-tunnel proxy's supernet) now covers the prefix. Never delete
            // that broader route.
            return Ok(());
        }
        let fallback = route_args("delete", None, route);
        let fallback_output = self.runner.run(ROUTE, &fallback)?;
        if fallback_output.success() || !ours(&self.route_lookup(route.destination)?) {
            return Ok(());
        }
        Err(MeshError::with_context(
            ErrorCode::RouteRevertFailed,
            format!(
                "route {}/{} still points at {ifname}: {}",
                route.destination,
                route.prefix_len,
                fallback_output.stderr.trim()
            ),
        ))
    }

    fn route_lookup(&self, destination: IpAddr) -> Result<Option<RouteLookup>, MeshError> {
        let mut args = vec!["-n".to_owned(), "get".to_owned()];
        if destination.is_ipv6() {
            args.push("-inet6".to_owned());
        }
        args.push(destination.to_string());
        let output = self.runner.run(ROUTE, &args)?;
        if !output.success() {
            let no_route = ["not in table", "Network is unreachable", "No route to host"];
            if no_route
                .iter()
                .any(|needle| output.stderr.contains(needle) || output.stdout.contains(needle))
            {
                return Ok(None);
            }
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!(
                    "route get {destination} failed ({}): {}",
                    output.status,
                    output.stderr.trim()
                ),
            ));
        }
        let mut route_destination = None;
        let mut mask = None;
        let mut interface = None;
        let mut cloned = false;
        for line in output.stdout.lines() {
            let line = line.trim();
            if let Some(value) = line.strip_prefix("destination:") {
                route_destination = Some(value.trim().to_owned());
            } else if let Some(value) = line.strip_prefix("mask:") {
                mask = Some(value.trim().to_owned());
            } else if let Some(value) = line.strip_prefix("interface:") {
                interface = Some(value.trim().to_owned());
            } else if let Some(value) = line.strip_prefix("flags:") {
                cloned = value
                    .split(',')
                    .any(|flag| flag.trim().trim_matches(|c| c == '<' || c == '>') == "WASCLONED");
            }
        }
        let Some(route_destination) = route_destination else {
            return Ok(None);
        };
        if route_destination == "default" {
            return Ok(None);
        }
        let destination_address: IpAddr = route_destination.parse().map_err(|_| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("route get {destination} returned an invalid destination"),
            )
        })?;
        // macOS omits `mask:` for a host route (for example the point-to-point
        // peer route of a utun). Treat a missing mask as /32 or /128.
        let mask_address = mask
            .as_deref()
            .map(|mask| {
                mask.parse::<IpAddr>().map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("route get {destination} returned an invalid mask"),
                    )
                })
            })
            .transpose()?;
        let prefix_len = match mask_address {
            Some(IpAddr::V4(mask)) => {
                let bits = u32::from(mask);
                if bits.leading_ones() + bits.trailing_zeros() != 32 {
                    return Err(MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("route get {destination} returned a non-contiguous IPv4 mask"),
                    ));
                }
                bits.leading_ones() as u8
            }
            Some(IpAddr::V6(mask)) => {
                let bits = u128::from(mask);
                if bits.leading_ones() + bits.trailing_zeros() != 128 {
                    return Err(MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("route get {destination} returned a non-contiguous IPv6 mask"),
                    ));
                }
                bits.leading_ones() as u8
            }
            None if destination_address.is_ipv4() => 32,
            None => 128,
        };
        let interface = interface.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("route get {destination} did not report an interface"),
            )
        })?;
        Ok(Some(RouteLookup {
            interface,
            destination: destination_address,
            prefix_len,
            cloned,
        }))
    }

    fn address_owner(&self, address: IpAddr) -> Result<Option<String>, MeshError> {
        Ok(crate::utun::interface_addresses()?
            .into_iter()
            .find(|(_, current)| *current == address)
            .map(|(name, _)| name))
    }

    fn interface_exists(&self, ifname: &str) -> bool {
        interface_exists(ifname)
    }
}

fn route_args(command: &str, ifname: Option<&str>, route: &Route) -> Vec<String> {
    let mut args = vec!["-n".to_owned(), command.to_owned()];
    if route.destination.is_ipv6() {
        args.push("-inet6".to_owned());
    }
    if (route.prefix_len == 32 && route.destination.is_ipv4())
        || (route.prefix_len == 128 && route.destination.is_ipv6())
    {
        args.push("-host".to_owned());
        args.push(route.destination.to_string());
    } else {
        args.push("-net".to_owned());
        args.push(format!("{}/{}", route.destination, route.prefix_len));
    }
    if let Some(ifname) = ifname {
        args.push("-interface".to_owned());
        args.push(ifname.to_owned());
    }
    args
}

pub fn ipv4_peer(address: Ipv4Addr, prefix_len: u8) -> Result<Ipv4Addr, MeshError> {
    let mask = u32::from(ipv4_mask(prefix_len));
    let network = u32::from(address) & mask;
    let broadcast = network | !mask;
    let next = u32::from(address).wrapping_add(1);
    if next != broadcast && next != network {
        return Ok(Ipv4Addr::from(next));
    }
    let previous = u32::from(address).wrapping_sub(1);
    if previous != network {
        return Ok(Ipv4Addr::from(previous));
    }
    Err(MeshError::with_context(
        ErrorCode::InvalidConfiguration,
        "no usable point-to-point peer address in the tunnel subnet",
    ))
}

fn parse_ifconfig_addresses(output: &str) -> Vec<IpAddr> {
    let mut addresses = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let rest = if let Some(rest) = line.strip_prefix("inet ") {
            Some(rest)
        } else {
            line.strip_prefix("inet6 ")
        };
        let Some(rest) = rest else { continue };
        let token = rest
            .split_whitespace()
            .next()
            .unwrap_or("")
            .split('%')
            .next()
            .unwrap_or("");
        if let Ok(address) = token.parse::<IpAddr>() {
            addresses.push(address);
        }
    }
    addresses
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct RecordingRunner {
        calls: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl RecordingRunner {
        fn calls(&self) -> Vec<(String, Vec<String>)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl CommandRunner for RecordingRunner {
        fn run(&self, program: &str, args: &[String]) -> Result<CommandOutput, MeshError> {
            let mut calls = self.calls.lock().unwrap();
            calls.push((program.to_owned(), args.to_vec()));
            if program == IFCONFIG && args.len() == 1 {
                return Ok(CommandOutput {
                    status: 0,
                    stdout: "utun9: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1420\n\tinet 10.213.77.1 --> 10.213.77.2 netmask 0xffffff00\n\tinet6 fd7d:213:77::1 prefixlen 64\n".to_owned(),
                    stderr: String::new(),
                });
            }
            Ok(CommandOutput {
                status: 0,
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    fn tunnel() -> TunConfig {
        TunConfig {
            instance_id: meshvia_types::InstanceId::new("dev").unwrap(),
            network_id: meshvia_types::NetworkId::from_bytes([1; 16]),
            display_name: "MeshVia UTUN Dev".to_owned(),
            addresses: vec![
                TunAddress {
                    address: "10.213.77.1".parse().unwrap(),
                    prefix_len: 24,
                },
                TunAddress {
                    address: "fd7d:213:77::1".parse().unwrap(),
                    prefix_len: 64,
                },
            ],
            mtu: 1420,
            routes: vec![
                Route {
                    destination: "10.213.77.0".parse().unwrap(),
                    prefix_len: 24,
                },
                Route {
                    destination: "fd7d:213:77::".parse().unwrap(),
                    prefix_len: 64,
                },
            ],
            dns_servers: Vec::new(),
            split_tunnel: true,
        }
    }

    #[test]
    fn default_ranges_accept_the_ui_tunnel() {
        default_ranges().validate_tunnel(&tunnel()).unwrap();
    }

    #[test]
    fn ranges_reject_foreign_addresses_routes_dns_and_default_routes() {
        let ranges = default_ranges();
        let mut foreign = tunnel();
        foreign.addresses[0].address = "10.89.0.1".parse().unwrap();
        assert!(ranges.validate_tunnel(&foreign).is_err());

        let mut route = tunnel();
        route.routes.push(Route {
            destination: "0.0.0.0".parse().unwrap(),
            prefix_len: 0,
        });
        assert!(ranges.validate_tunnel(&route).is_err());

        let mut dns = tunnel();
        dns.dns_servers.push("1.1.1.1".parse().unwrap());
        assert!(ranges.validate_tunnel(&dns).is_err());

        let mut full = tunnel();
        full.split_tunnel = false;
        assert!(ranges.validate_tunnel(&full).is_err());
    }

    #[test]
    fn interface_commands_use_fixed_argument_vectors() {
        let runner = Arc::new(RecordingRunner::default());
        let config = MacSystemConfig::new(runner.clone());
        let addresses = tunnel().addresses;
        config
            .configure_interface("utun9", &addresses, 1420)
            .unwrap();
        let calls = runner.calls();
        assert_eq!(calls[0].0, IFCONFIG);
        assert_eq!(
            calls[0].1,
            vec![
                "utun9",
                "inet",
                "10.213.77.1",
                "10.213.77.2",
                "netmask",
                "255.255.255.0"
            ]
        );
        assert_eq!(calls[1].1, vec!["utun9", "inet6", "fd7d:213:77::1/64"]);
        assert_eq!(calls[2].1, vec!["utun9", "mtu", "1420", "up"]);
    }

    #[test]
    fn route_commands_encode_cidr_and_interface() {
        let runner = Arc::new(RecordingRunner::default());
        let config = MacSystemConfig::new(runner.clone());
        config
            .add_route(
                "utun9",
                &Route {
                    destination: "10.213.99.0".parse().unwrap(),
                    prefix_len: 24,
                },
            )
            .unwrap();
        let calls = runner.calls();
        assert_eq!(
            calls[0].1,
            vec!["-n", "add", "-net", "10.213.99.0/24", "-interface", "utun9"]
        );
    }

    #[test]
    fn peer_address_matches_the_core_selftest_rule() {
        assert_eq!(
            ipv4_peer("10.213.77.1".parse().unwrap(), 24).unwrap(),
            "10.213.77.2".parse::<Ipv4Addr>().unwrap()
        );
        assert_eq!(
            ipv4_peer("10.213.77.254".parse().unwrap(), 24).unwrap(),
            "10.213.77.253".parse::<Ipv4Addr>().unwrap()
        );
    }

    #[test]
    fn route_get_parses_specific_and_default_destinations() {
        struct RouteRunner;
        impl CommandRunner for RouteRunner {
            fn run(&self, _program: &str, args: &[String]) -> Result<CommandOutput, MeshError> {
                if args.iter().any(|arg| arg == "10.213.99.1") {
                    Ok(CommandOutput {
                        status: 0,
                        stdout: "   route to: 10.213.99.1\ndestination: 10.213.99.0\nmask: 255.255.255.0\ninterface: utun9\n"
                            .to_owned(),
                        stderr: String::new(),
                    })
                } else {
                    Ok(CommandOutput {
                        status: 0,
                        stdout: "   route to: 1.1.1.1\ndestination: default\ninterface: en0\n"
                            .to_owned(),
                        stderr: String::new(),
                    })
                }
            }
        }
        let config = MacSystemConfig::new(Arc::new(RouteRunner));
        assert_eq!(
            config.route_lookup("10.213.99.1".parse().unwrap()).unwrap(),
            Some(RouteLookup {
                interface: "utun9".to_owned(),
                destination: "10.213.99.0".parse().unwrap(),
                prefix_len: 24,
                cloned: false,
            })
        );
        assert_eq!(
            config.route_lookup("1.1.1.1".parse().unwrap()).unwrap(),
            None
        );
    }

    #[test]
    fn route_get_without_mask_is_a_host_route() {
        struct HostRouteRunner;
        impl CommandRunner for HostRouteRunner {
            fn run(&self, _program: &str, _args: &[String]) -> Result<CommandOutput, MeshError> {
                Ok(CommandOutput {
                    status: 0,
                    stdout:
                        "   route to: 10.213.77.2\ndestination: 10.213.77.2\ninterface: utun9\n"
                            .to_owned(),
                    stderr: String::new(),
                })
            }
        }
        let config = MacSystemConfig::new(Arc::new(HostRouteRunner));
        assert_eq!(
            config.route_lookup("10.213.77.2".parse().unwrap()).unwrap(),
            Some(RouteLookup {
                interface: "utun9".to_owned(),
                destination: "10.213.77.2".parse().unwrap(),
                prefix_len: 32,
                cloned: false,
            })
        );
    }

    #[test]
    fn route_get_marks_wascloned_host_routes() {
        struct ClonedRunner;
        impl CommandRunner for ClonedRunner {
            fn run(&self, _program: &str, _args: &[String]) -> Result<CommandOutput, MeshError> {
                Ok(CommandOutput {
                    status: 0,
                    stdout: "   route to: 10.213.77.2\n\
                             destination: 10.213.77.2\n\
                             gateway: 198.18.0.1\n\
                             interface: utun6\n\
                             flags: <UP,GATEWAY,HOST,DONE,WASCLONED,IFSCOPE,IFREF>\n"
                        .to_owned(),
                    stderr: String::new(),
                })
            }
        }
        let config = MacSystemConfig::new(Arc::new(ClonedRunner));
        let lookup = config
            .route_lookup("10.213.77.2".parse().unwrap())
            .unwrap()
            .expect("route must be found");
        assert_eq!(lookup.interface, "utun6");
        assert_eq!(lookup.prefix_len, 32);
        assert!(
            lookup.cloned,
            "WASCLONED must be preserved for the route guard"
        );
    }

    #[test]
    fn ifconfig_parser_reads_both_families() {
        let addresses = parse_ifconfig_addresses(
            "utun9: flags=8051<UP> mtu 1420\n\tinet 10.213.77.1 --> 10.213.77.2 netmask 0xffffff00\n\tinet6 fd7d:213:77::1%utun9 prefixlen 64\n",
        );
        assert_eq!(
            addresses,
            vec![
                "10.213.77.1".parse::<IpAddr>().unwrap(),
                "fd7d:213:77::1".parse::<IpAddr>().unwrap()
            ]
        );
    }
}
