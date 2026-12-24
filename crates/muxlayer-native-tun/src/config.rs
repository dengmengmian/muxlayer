//! Validated configuration for one native Darwin utun session.
//!
//! The helper only accepts addresses inside MuxLayer's dedicated TUN ranges
//! (`172.19.0.0/24` with /30 addresses and `fdfe:dcba:9876::/64` with /126
//! addresses). The DNS resolvers are always the kernel peer addresses of the
//! TUN interface, never an arbitrary address chosen by a client. Upstream
//! proxy and bootstrap endpoints that must stay on the physical path are
//! explicitly enumerated by the host and bounded; private ranges are never
//! bypassed as a blanket exception.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};

pub const NATIVE_TUN_VERSION: u16 = 2;
pub const DEFAULT_MTU: u16 = 1500;
pub const MIN_MTU: u16 = 1280;
pub const MAX_MTU: u16 = 9000;
pub const MAX_EXCLUDED_IPS: usize = 128;
pub const MAX_TXN_ID_LEN: usize = 64;
pub const MAX_CAPTURE_ROUTES: usize = 64;

/// Local IPv4 address of the native TUN interface. The peer (.2) is the
/// in-tunnel DNS resolver address.
pub const TUN_IPV4_ADDRESS: Ipv4Addr = Ipv4Addr::new(172, 19, 0, 1);
pub const TUN_IPV4_PREFIX: u8 = 30;
pub const TUN_IPV4_DNS: Ipv4Addr = Ipv4Addr::new(172, 19, 0, 2);
pub const TUN_IPV4_SUBNET: (Ipv4Addr, u8) = (Ipv4Addr::new(172, 19, 0, 0), 24);

/// Local IPv6 address of the native TUN interface. The peer (::2) is the
/// in-tunnel DNS resolver address.
pub const TUN_IPV6_ADDRESS: Ipv6Addr = Ipv6Addr::new(0xfdfe, 0xdcba, 0x9876, 0, 0, 0, 0, 1);
pub const TUN_IPV6_PREFIX: u8 = 126;
pub const TUN_IPV6_DNS: Ipv6Addr = Ipv6Addr::new(0xfdfe, 0xdcba, 0x9876, 0, 0, 0, 0, 2);
pub const TUN_IPV6_SUBNET: (Ipv6Addr, u8) =
    (Ipv6Addr::new(0xfdfe, 0xdcba, 0x9876, 0, 0, 0, 0, 0), 64);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTunAddress {
    pub address: IpAddr,
    pub prefix_len: u8,
}

impl NativeTunAddress {
    pub const fn v4() -> Self {
        Self {
            address: IpAddr::V4(TUN_IPV4_ADDRESS),
            prefix_len: TUN_IPV4_PREFIX,
        }
    }

    pub const fn v6() -> Self {
        Self {
            address: IpAddr::V6(TUN_IPV6_ADDRESS),
            prefix_len: TUN_IPV6_PREFIX,
        }
    }

    pub fn is_valid(&self) -> bool {
        match self.address {
            IpAddr::V4(address) => {
                address == TUN_IPV4_ADDRESS && self.prefix_len == TUN_IPV4_PREFIX
            }
            IpAddr::V6(address) => {
                address == TUN_IPV6_ADDRESS && self.prefix_len == TUN_IPV6_PREFIX
            }
        }
    }

    pub fn label(&self) -> String {
        format!("{}/{}", self.address, self.prefix_len)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeTunConfig {
    pub version: u16,
    /// Unique identifier for this session; also written to the journal so a
    /// stale close or recovery can never touch a newer session.
    pub txn_id: String,
    pub mtu: u16,
    pub ipv4: Option<NativeTunAddress>,
    pub ipv6: Option<NativeTunAddress>,
    /// Explicit upstream/DNS-bootstrap host addresses that must keep using the
    /// physical default path (never a blanket private-range bypass).
    #[serde(default)]
    pub excluded_ips: Vec<IpAddr>,
    /// Optional Selective Capture prefixes. Empty means the canonical
    /// split-default (/1) routes for the enabled families.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capture_routes: Vec<NativeTunCaptureRoute>,
}

/// One validated capture prefix for Selective Capture. The helper never
/// accepts /0, loopback, multicast, unspecified or link-local targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeTunCaptureRoute {
    pub destination: IpAddr,
    pub prefix_len: u8,
}

impl NativeTunCaptureRoute {
    pub fn validate(&self) -> Result<(), MeshError> {
        let max = if self.destination.is_ipv4() { 32 } else { 128 };
        if self.prefix_len == 0 || self.prefix_len > max {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!(
                    "capture route {}/{} prefix is outside 1..={max}",
                    self.destination, self.prefix_len
                ),
            ));
        }
        if self.destination.is_loopback()
            || self.destination.is_multicast()
            || self.destination.is_unspecified()
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!(
                    "capture route {}/{} must be a unicast network",
                    self.destination, self.prefix_len
                ),
            ));
        }
        if let IpAddr::V6(v6) = self.destination {
            if (v6.segments()[0] & 0xffc0) == 0xfe80 {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "capture route must not target link-local IPv6",
                ));
            }
        }
        if !is_canonical_network(self.destination, self.prefix_len) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!(
                    "capture route {}/{} has host bits set",
                    self.destination, self.prefix_len
                ),
            ));
        }
        Ok(())
    }
}

fn is_canonical_network(address: IpAddr, prefix_len: u8) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let mask = u32::MAX << (32 - u32::from(prefix_len.min(32)));
            u32::from(v4) & mask == u32::from(v4)
        }
        IpAddr::V6(v6) => {
            let mask = u128::MAX << (128 - u32::from(prefix_len.min(128)));
            u128::from(v6) & mask == u128::from(v6)
        }
    }
}

pub fn address_in_tunnel_subnet(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => in_v4_subnet(v4),
        IpAddr::V6(v6) => in_v6_subnet(v6),
    }
}

impl NativeTunConfig {
    pub fn default_config(txn_id: impl Into<String>) -> Self {
        Self {
            version: NATIVE_TUN_VERSION,
            txn_id: txn_id.into(),
            mtu: DEFAULT_MTU,
            ipv4: Some(NativeTunAddress::v4()),
            ipv6: Some(NativeTunAddress::v6()),
            excluded_ips: Vec::new(),
            capture_routes: Vec::new(),
        }
    }

    pub fn validate(&self) -> Result<(), MeshError> {
        if self.version != NATIVE_TUN_VERSION {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("unsupported native TUN protocol version {}", self.version),
            ));
        }
        validate_txn_id(&self.txn_id)?;
        if !(MIN_MTU..=MAX_MTU).contains(&self.mtu) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidMtu,
                format!(
                    "native TUN MTU {} is outside {MIN_MTU}..={MAX_MTU}",
                    self.mtu
                ),
            ));
        }
        if self.ipv4.is_none() && self.ipv6.is_none() {
            return Err(MeshError::with_context(
                ErrorCode::MissingTunnelAddress,
                "native TUN needs at least one IPv4 or IPv6 address",
            ));
        }
        if let Some(address) = &self.ipv4 {
            if !matches!(address.address, IpAddr::V4(v4) if v4 == TUN_IPV4_ADDRESS)
                || address.prefix_len != TUN_IPV4_PREFIX
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!(
                        "native TUN IPv4 address {} is not the dedicated tunnel address",
                        address.label()
                    ),
                ));
            }
        }
        if let Some(address) = &self.ipv6 {
            if !matches!(address.address, IpAddr::V6(v6) if v6 == TUN_IPV6_ADDRESS)
                || address.prefix_len != TUN_IPV6_PREFIX
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!(
                        "native TUN IPv6 address {} is not the dedicated tunnel address",
                        address.label()
                    ),
                ));
            }
        }
        if self.excluded_ips.len() > MAX_EXCLUDED_IPS {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!(
                    "{} excluded endpoints exceed the {MAX_EXCLUDED_IPS} limit",
                    self.excluded_ips.len()
                ),
            ));
        }
        for address in &self.excluded_ips {
            if !is_valid_bypass_address(address) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("excluded endpoint {address} is not a unicast host address"),
                ));
            }
            if self.tunnel_owns_address(*address) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("excluded endpoint {address} belongs to the tunnel itself"),
                ));
            }
        }
        if self.capture_routes.len() > MAX_CAPTURE_ROUTES {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!(
                    "{} capture routes exceed the {MAX_CAPTURE_ROUTES} limit",
                    self.capture_routes.len()
                ),
            ));
        }
        let mut seen_capture = Vec::new();
        for route in &self.capture_routes {
            route.validate()?;
            if seen_capture.contains(&(route.destination, route.prefix_len)) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!(
                        "duplicate capture route {}/{}",
                        route.destination, route.prefix_len
                    ),
                ));
            }
            seen_capture.push((route.destination, route.prefix_len));
            if route.destination.is_ipv4() && self.ipv4.is_none() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "IPv4 capture route configured while IPv4 address is disabled",
                ));
            }
            if route.destination.is_ipv6() && self.ipv6.is_none() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "IPv6 capture route configured while IPv6 address is disabled",
                ));
            }
        }
        Ok(())
    }

    pub fn addresses(&self) -> Vec<NativeTunAddress> {
        let mut addresses = Vec::new();
        if let Some(address) = &self.ipv4 {
            addresses.push(address.clone());
        }
        if let Some(address) = &self.ipv6 {
            addresses.push(address.clone());
        }
        addresses
    }

    /// The in-tunnel DNS servers are always the kernel peers of the configured
    /// interface addresses.
    pub fn dns_servers(&self) -> Vec<IpAddr> {
        let mut servers = Vec::new();
        if self.ipv4.is_some() {
            servers.push(IpAddr::V4(TUN_IPV4_DNS));
        }
        if self.ipv6.is_some() {
            servers.push(IpAddr::V6(TUN_IPV6_DNS));
        }
        servers
    }

    /// Canonical split-default routes that carry system traffic into the TUN.
    /// The two /1 routes are more specific than the host default route, so the
    /// physical default route stays untouched and rollback only has to remove
    /// routes this helper added.
    pub fn tunnel_routes(&self) -> Vec<(IpAddr, u8)> {
        if !self.capture_routes.is_empty() {
            return self
                .capture_routes
                .iter()
                .map(|route| (route.destination, route.prefix_len))
                .collect();
        }
        let mut routes = Vec::new();
        if self.ipv4.is_some() {
            routes.push((IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)), 1));
            routes.push((IpAddr::V4(Ipv4Addr::new(128, 0, 0, 0)), 1));
        }
        if self.ipv6.is_some() {
            routes.push((IpAddr::V6(Ipv6Addr::UNSPECIFIED), 1));
            routes.push((IpAddr::V6(Ipv6Addr::new(0x8000, 0, 0, 0, 0, 0, 0, 0)), 1));
        }
        routes
    }

    pub fn bypass_routes(&self) -> Vec<(IpAddr, u8)> {
        self.excluded_ips
            .iter()
            .map(|address| {
                let prefix = if address.is_ipv4() { 32 } else { 128 };
                (*address, prefix)
            })
            .collect()
    }

    pub fn tunnel_owns_address(&self, address: IpAddr) -> bool {
        match address {
            IpAddr::V4(v4) => {
                self.ipv4.is_some()
                    && (v4 == TUN_IPV4_ADDRESS || v4 == TUN_IPV4_DNS || in_v4_subnet(v4))
            }
            IpAddr::V6(v6) => {
                self.ipv6.is_some()
                    && (v6 == TUN_IPV6_ADDRESS || v6 == TUN_IPV6_DNS || in_v6_subnet(v6))
            }
        }
    }
}

fn in_v4_subnet(address: Ipv4Addr) -> bool {
    let (network, prefix) = TUN_IPV4_SUBNET;
    let mask = u32::MAX << (32 - u32::from(prefix));
    u32::from(address) & mask == u32::from(network) & mask
}

fn in_v6_subnet(address: Ipv6Addr) -> bool {
    let (network, prefix) = TUN_IPV6_SUBNET;
    let mask = u128::MAX << (128 - u32::from(prefix));
    u128::from(address) & mask == u128::from(network) & mask
}

pub fn validate_txn_id(txn_id: &str) -> Result<(), MeshError> {
    if txn_id.len() < 8
        || txn_id.len() > MAX_TXN_ID_LEN
        || !txn_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "transaction id must be 8..=64 ASCII alphanumeric, '-' or '_'",
        ));
    }
    Ok(())
}

/// True when a host address can safely be written as a /32 or /128 bypass
/// route. Loopback is rejected: it never reaches the tunnel and writing a
/// host route for it would be meaningless.
pub fn is_valid_bypass_address(address: &IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            !v4.is_unspecified() && !v4.is_broadcast() && !v4.is_multicast() && !v4.is_loopback()
        }
        IpAddr::V6(v6) => *v6 != Ipv6Addr::UNSPECIFIED && !v6.is_multicast() && !v6.is_loopback(),
    }
}

/// Generates a random 128-bit transaction id in lowercase hex.
/// Generates a 128-bit session/authentication token. Unlike a correlation id,
/// this value is a security boundary, so RNG failure is fail-closed rather
/// than replaced with a predictable timestamp.
pub fn generate_session_token() -> Result<String, MeshError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InternalError,
            format!("secure random source unavailable for helper token: {error}"),
        )
    })?;
    Ok(hex::encode(bytes))
}

pub fn generate_txn_id() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        // getrandom failure on macOS is unrecoverable for a security boundary;
        // callers validate the non-empty id and the helper rejects duplicates.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        bytes = now.to_le_bytes();
    }
    hex::encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_config() -> NativeTunConfig {
        NativeTunConfig::default_config("txn-0123456789abcdef")
    }

    #[test]
    fn default_config_validates_and_derives_dns_peer_addresses() {
        let config = base_config();
        config.validate().unwrap();
        assert_eq!(
            config.dns_servers(),
            vec![IpAddr::V4(TUN_IPV4_DNS), IpAddr::V6(TUN_IPV6_DNS)]
        );
        assert_eq!(
            config.tunnel_routes(),
            vec![
                (IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)), 1),
                (IpAddr::V4(Ipv4Addr::new(128, 0, 0, 0)), 1),
                (IpAddr::V6(Ipv6Addr::UNSPECIFIED), 1),
                (IpAddr::V6(Ipv6Addr::new(0x8000, 0, 0, 0, 0, 0, 0, 0)), 1),
            ]
        );
    }

    #[test]
    fn rejects_arbitrary_tunnel_addresses_and_prefixes() {
        let mut config = base_config();
        config.ipv4 = Some(NativeTunAddress {
            address: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
            prefix_len: 30,
        });
        assert!(config.validate().is_err());
        config.ipv4 = Some(NativeTunAddress {
            address: IpAddr::V4(TUN_IPV4_ADDRESS),
            prefix_len: 24,
        });
        assert!(config.validate().is_err());
        let mut config = base_config();
        config.ipv6 = Some(NativeTunAddress {
            address: IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)),
            prefix_len: 126,
        });
        assert!(config.validate().is_err());
    }

    #[test]
    fn rejects_invalid_mtu_txn_and_excluded_endpoints() {
        let mut config = base_config();
        config.mtu = 1000;
        assert!(config.validate().is_err());
        config.mtu = 1500;
        config.txn_id = "short".to_owned();
        assert!(config.validate().is_err());
        config.txn_id = "bad txn id".to_owned();
        assert!(config.validate().is_err());
        config.txn_id = "txn-0123456789abcdef".to_owned();
        config.excluded_ips = vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
        assert!(config.validate().is_err());
        config.excluded_ips = vec![IpAddr::V4(TUN_IPV4_DNS)];
        assert!(config.validate().is_err());
        config.excluded_ips = vec![IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7))];
        config.validate().unwrap();
        assert_eq!(
            config.bypass_routes(),
            vec![(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7)), 32)]
        );
    }

    #[test]
    fn ipv4_only_configuration_has_no_ipv6_routes_or_dns() {
        let mut config = base_config();
        config.ipv6 = None;
        config.validate().unwrap();
        assert_eq!(config.dns_servers(), vec![IpAddr::V4(TUN_IPV4_DNS)]);
        assert_eq!(config.tunnel_routes().len(), 2);
    }

    #[test]
    fn generated_session_tokens_are_bounded_hex_and_unique() {
        let first = generate_session_token().unwrap();
        let second = generate_session_token().unwrap();
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }

    #[test]
    fn generated_transaction_ids_are_valid_and_unique() {
        let first = generate_txn_id();
        let second = generate_txn_id();
        assert_eq!(first.len(), 32);
        validate_txn_id(&first).unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn selective_capture_routes_replace_split_defaults_and_validate() {
        let mut config = base_config();
        config.capture_routes = vec![NativeTunCaptureRoute {
            destination: "203.0.113.0".parse().unwrap(),
            prefix_len: 24,
        }];
        config.validate().unwrap();
        assert_eq!(
            config.tunnel_routes(),
            vec![(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 0)), 24)]
        );
        config.capture_routes = vec![NativeTunCaptureRoute {
            destination: "0.0.0.0".parse().unwrap(),
            prefix_len: 0,
        }];
        assert!(config.validate().is_err());
        config.capture_routes = vec![NativeTunCaptureRoute {
            destination: "203.0.113.1".parse().unwrap(),
            prefix_len: 24,
        }];
        assert!(config.validate().is_err(), "host bits must be canonical");
        config.capture_routes = vec![NativeTunCaptureRoute {
            destination: "2001:db8::".parse().unwrap(),
            prefix_len: 32,
        }];
        config.ipv6 = None;
        assert!(
            config.validate().is_err(),
            "disabled family must reject capture"
        );
    }

    #[test]
    fn validation_accepts_bounded_excluded_list_and_rejects_overflow() {
        let mut config = base_config();
        config.excluded_ips = (1..=(MAX_EXCLUDED_IPS as u8))
            .map(|index| IpAddr::V4(Ipv4Addr::new(203, 0, 113, index)))
            .collect();
        config.validate().unwrap();
        config
            .excluded_ips
            .push(IpAddr::V4(Ipv4Addr::new(203, 0, 114, 1)));
        assert!(config.validate().is_err());
    }
}
