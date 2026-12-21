//! Validated Host configuration. Validation happens before any system resource
//! is opened, so an invalid instance never partially configures an OS adapter.

use meshvia_types::{ErrorCode, InstanceId, IpFamily, MeshError, NetworkId};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Capabilities {
    pub tun: bool,
    pub ipv4: bool,
    pub ipv6: bool,
    /// Host can install the routes supplied in `TunConfig` (possibly as part of
    /// tunnel network settings rather than a separate API call).
    pub route_configuration: bool,
    pub system_dns: bool,
    pub secure_key_storage: bool,
    pub network_change_events: bool,
    pub socket_protection: bool,
}

impl Capabilities {
    pub const NONE: Self = Self {
        tun: false,
        ipv4: false,
        ipv6: false,
        route_configuration: false,
        system_dns: false,
        secure_key_storage: false,
        network_change_events: false,
        socket_protection: false,
    };

    /// Every capability required by this configuration must be explicitly
    /// present. Missing capabilities fail closed instead of being simulated.
    pub fn require_for(&self, config: &TunConfig) -> Result<(), MeshError> {
        if !self.tun {
            return Err(MeshError::new(ErrorCode::TunUnsupported));
        }
        if config.addresses.iter().any(|a| a.family() == IpFamily::V4) && !self.ipv4 {
            return Err(MeshError::new(ErrorCode::Ipv4Unsupported));
        }
        if config.addresses.iter().any(|a| a.family() == IpFamily::V6) && !self.ipv6 {
            return Err(MeshError::new(ErrorCode::Ipv6Unsupported));
        }
        if !config.routes.is_empty() && !self.route_configuration {
            return Err(MeshError::new(ErrorCode::RouteConfigurationUnsupported));
        }
        if !config.dns_servers.is_empty() && !self.system_dns {
            return Err(MeshError::new(ErrorCode::SystemDnsUnsupported));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpnPermissionStatus {
    /// No user-facing VPN permission exists for this host (test only).
    NotRequired,
    NotDetermined,
    Authorized,
    Denied,
    Unsupported,
}

impl VpnPermissionStatus {
    pub const fn is_authorized(self) -> bool {
        matches!(self, Self::Authorized | Self::NotRequired)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunAddress {
    pub address: IpAddr,
    pub prefix_len: u8,
}

impl TunAddress {
    pub const fn family(&self) -> IpFamily {
        match self.address {
            IpAddr::V4(_) => IpFamily::V4,
            IpAddr::V6(_) => IpFamily::V6,
        }
    }

    fn max_prefix(&self) -> u8 {
        match self.address {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        }
    }

    fn is_usable_interface_address(&self) -> bool {
        match self.address {
            IpAddr::V4(address) => {
                !address.is_unspecified()
                    && !address.is_multicast()
                    && !address.is_loopback()
                    && !address.is_broadcast()
            }
            IpAddr::V6(address) => {
                !address.is_unspecified() && !address.is_multicast() && !address.is_loopback()
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub destination: IpAddr,
    pub prefix_len: u8,
}

impl Route {
    pub const fn family(&self) -> IpFamily {
        match self.destination {
            IpAddr::V4(_) => IpFamily::V4,
            IpAddr::V6(_) => IpFamily::V6,
        }
    }

    fn is_default(&self) -> bool {
        self.prefix_len == 0
    }

    fn is_valid(&self) -> bool {
        let max = match self.destination {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        if self.prefix_len > max || self.destination.is_multicast() {
            return false;
        }
        if self.destination.is_unspecified() && self.prefix_len != 0 {
            return false;
        }
        true
    }
}

/// Everything the Host needs to create one virtual interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunConfig {
    pub instance_id: InstanceId,
    pub network_id: NetworkId,
    pub display_name: String,
    pub addresses: Vec<TunAddress>,
    pub mtu: u16,
    pub routes: Vec<Route>,
    pub dns_servers: Vec<IpAddr>,
    /// P0 only implements split tunnel. Full tunnel / exit node is P3 work and
    /// is rejected here rather than silently behaving differently.
    pub split_tunnel: bool,
}

impl TunConfig {
    pub const MIN_MTU_IPV4: u16 = 576;
    pub const MIN_MTU_IPV6: u16 = 1280;
    pub const MAX_MTU: u16 = 9000;
    pub const MAX_ROUTES: usize = 64;
    pub const MAX_DNS_SERVERS: usize = 4;

    /// Return the IPv4 interface address, if configured.
    pub fn ipv4(&self) -> Option<Ipv4Addr> {
        self.addresses
            .iter()
            .find_map(|address| match address.address {
                IpAddr::V4(v4) => Some(v4),
                IpAddr::V6(_) => None,
            })
    }

    /// Return the IPv6 interface address, if configured.
    pub fn ipv6(&self) -> Option<Ipv6Addr> {
        self.addresses
            .iter()
            .find_map(|address| match address.address {
                IpAddr::V6(v6) => Some(v6),
                IpAddr::V4(_) => None,
            })
    }

    pub fn validate(&self) -> Result<(), MeshError> {
        if self.display_name.is_empty() || self.display_name.len() > 128 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "display_name length must be 1..=128",
            ));
        }
        if self
            .display_name
            .chars()
            .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.')))
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "display_name contains unsupported characters",
            ));
        }
        if self.addresses.is_empty() || self.addresses.len() > 2 {
            return Err(MeshError::new(ErrorCode::MissingTunnelAddress));
        }
        let mut has_v4 = false;
        let mut has_v6 = false;
        for address in &self.addresses {
            if !address.is_usable_interface_address() || address.prefix_len > address.max_prefix() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "invalid tunnel interface address",
                ));
            }
            match address.family() {
                IpFamily::V4 if has_v4 => {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "duplicate IPv4 tunnel address",
                    ));
                }
                IpFamily::V4 => has_v4 = true,
                IpFamily::V6 if has_v6 => {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "duplicate IPv6 tunnel address",
                    ));
                }
                IpFamily::V6 => has_v6 = true,
            }
        }
        let min_mtu = if has_v6 {
            Self::MIN_MTU_IPV6
        } else {
            Self::MIN_MTU_IPV4
        };
        if self.mtu < min_mtu || self.mtu > Self::MAX_MTU {
            return Err(MeshError::with_context(
                ErrorCode::InvalidMtu,
                format!("mtu must be {min_mtu}..={}", Self::MAX_MTU),
            ));
        }
        if !self.split_tunnel {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "full tunnel is not implemented in P0",
            ));
        }
        if self.routes.len() > Self::MAX_ROUTES {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                "too many routes",
            ));
        }
        for route in &self.routes {
            if !route.is_valid() || route.is_default() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "invalid or default route",
                ));
            }
            if (route.family() == IpFamily::V4 && !has_v4)
                || (route.family() == IpFamily::V6 && !has_v6)
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "route family has no tunnel address",
                ));
            }
        }
        if self.dns_servers.len() > Self::MAX_DNS_SERVERS {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "too many DNS servers",
            ));
        }
        for server in &self.dns_servers {
            let valid = match server {
                IpAddr::V4(address) => {
                    !address.is_unspecified() && !address.is_multicast() && !address.is_broadcast()
                }
                IpAddr::V6(address) => !address.is_unspecified() && !address.is_multicast(),
            };
            if !valid {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "invalid DNS server address",
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn valid_config() -> TunConfig {
        TunConfig {
            instance_id: InstanceId::new("test-instance").unwrap(),
            network_id: NetworkId::from_bytes([3; 16]),
            display_name: "MeshVia Test".into(),
            addresses: vec![TunAddress {
                address: IpAddr::V4(Ipv4Addr::new(10, 88, 0, 1)),
                prefix_len: 24,
            }],
            mtu: 1420,
            routes: vec![Route {
                destination: IpAddr::V4(Ipv4Addr::new(10, 88, 0, 0)),
                prefix_len: 24,
            }],
            dns_servers: vec![IpAddr::V4(Ipv4Addr::new(10, 88, 0, 53))],
            split_tunnel: true,
        }
    }

    #[test]
    fn valid_split_tunnel_config_is_accepted() {
        assert_eq!(valid_config().validate(), Ok(()));
    }

    #[test]
    fn missing_capability_fails_closed() {
        let config = valid_config();
        let caps = Capabilities {
            tun: true,
            ipv4: true,
            route_configuration: true,
            system_dns: true,
            ..Capabilities::default()
        };
        assert_eq!(caps.require_for(&config), Ok(()));
        assert_eq!(
            Capabilities { tun: false, ..caps }.require_for(&config),
            Err(MeshError::new(ErrorCode::TunUnsupported))
        );
        assert_eq!(
            Capabilities {
                ipv4: false,
                ..caps
            }
            .require_for(&config),
            Err(MeshError::new(ErrorCode::Ipv4Unsupported))
        );
        assert_eq!(
            Capabilities {
                system_dns: false,
                ..caps
            }
            .require_for(&config),
            Err(MeshError::new(ErrorCode::SystemDnsUnsupported))
        );
    }

    #[test]
    fn ipv6_requires_ipv6_capability_and_minimum_mtu() {
        let mut config = valid_config();
        config.addresses.push(TunAddress {
            address: IpAddr::V6("fd00::1".parse().unwrap()),
            prefix_len: 64,
        });
        let caps = Capabilities {
            tun: true,
            ipv4: true,
            route_configuration: true,
            system_dns: true,
            ..Capabilities::default()
        };
        assert_eq!(
            caps.require_for(&config),
            Err(MeshError::new(ErrorCode::Ipv6Unsupported))
        );
        config.mtu = 1200;
        assert_eq!(
            config.validate(),
            Err(MeshError::with_context(
                ErrorCode::InvalidMtu,
                "mtu must be 1280..=9000"
            ))
        );
    }

    #[test]
    fn default_route_and_full_tunnel_are_not_silently_accepted() {
        let mut config = valid_config();
        config.routes = vec![Route {
            destination: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            prefix_len: 0,
        }];
        assert!(config.validate().is_err());

        let mut config = valid_config();
        config.split_tunnel = false;
        assert!(config.validate().is_err());
    }

    #[test]
    fn invalid_addresses_and_duplicate_families_are_rejected() {
        let mut config = valid_config();
        config.addresses = vec![TunAddress {
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            prefix_len: 8,
        }];
        assert!(config.validate().is_err());

        let mut config = valid_config();
        config.addresses.push(TunAddress {
            address: IpAddr::V4(Ipv4Addr::new(10, 88, 0, 2)),
            prefix_len: 24,
        });
        assert!(config.validate().is_err());
    }

    #[test]
    fn permission_status_distinguishes_not_determined() {
        assert!(VpnPermissionStatus::Authorized.is_authorized());
        assert!(!VpnPermissionStatus::NotDetermined.is_authorized());
        assert!(!VpnPermissionStatus::Denied.is_authorized());
    }
}
