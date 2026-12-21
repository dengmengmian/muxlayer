use crate::packet;
use meshvia_platform::{Route, TunAddress, TunConfig};
use meshvia_types::{DeviceId, ErrorCode, InstanceId, MeshError, NetworkId};
use std::net::IpAddr;
use std::time::Duration;

/// Complete configuration of one independent Mesh instance.
#[derive(Debug, Clone)]
pub struct InstanceConfig {
    pub instance_id: InstanceId,
    pub network_id: NetworkId,
    /// P1 identity is not implemented. `None` is a truthful P0 state, never a
    /// fabricated device identity.
    pub device_id: Option<DeviceId>,
    pub display_name: String,
    pub addresses: Vec<TunAddress>,
    pub mtu: u16,
    pub routes: Vec<Route>,
    pub dns_servers: Vec<IpAddr>,
    pub split_tunnel: bool,
    /// Bounded outbound command queue. A full queue returns `Backpressure`.
    pub packet_queue_capacity: usize,
    pub start_timeout: Duration,
    pub stop_timeout: Duration,
    pub selftest_timeout: Duration,
}

impl InstanceConfig {
    pub const MAX_QUEUE_CAPACITY: usize = 4096;
    pub const MIN_TIMEOUT: Duration = Duration::from_millis(100);
    pub const MAX_LIFECYCLE_TIMEOUT: Duration = Duration::from_secs(120);
    pub const MAX_SELFTEST_TIMEOUT: Duration = Duration::from_secs(60);

    pub fn new(
        instance_id: InstanceId,
        network_id: NetworkId,
        device_id: Option<DeviceId>,
        display_name: impl Into<String>,
    ) -> Self {
        Self {
            instance_id,
            network_id,
            device_id,
            display_name: display_name.into(),
            addresses: Vec::new(),
            mtu: 1420,
            routes: Vec::new(),
            dns_servers: Vec::new(),
            split_tunnel: true,
            packet_queue_capacity: 256,
            start_timeout: Duration::from_secs(10),
            stop_timeout: Duration::from_secs(5),
            selftest_timeout: Duration::from_secs(4),
        }
    }

    pub fn tun_config(&self) -> TunConfig {
        TunConfig {
            instance_id: self.instance_id.clone(),
            network_id: self.network_id,
            display_name: self.display_name.clone(),
            addresses: self.addresses.clone(),
            mtu: self.mtu,
            routes: self.routes.clone(),
            dns_servers: self.dns_servers.clone(),
            split_tunnel: self.split_tunnel,
        }
    }

    pub fn validate(&self) -> Result<(), MeshError> {
        if self.packet_queue_capacity == 0 || self.packet_queue_capacity > Self::MAX_QUEUE_CAPACITY
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidQueueCapacity,
                format!("queue capacity must be 1..={}", Self::MAX_QUEUE_CAPACITY),
            ));
        }
        for timeout in [self.start_timeout, self.stop_timeout] {
            if timeout < Self::MIN_TIMEOUT || timeout > Self::MAX_LIFECYCLE_TIMEOUT {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "lifecycle timeout out of range",
                ));
            }
        }
        if self.selftest_timeout < Self::MIN_TIMEOUT
            || self.selftest_timeout > Self::MAX_SELFTEST_TIMEOUT
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "selftest timeout out of range",
            ));
        }
        self.tun_config().validate()
    }

    pub(crate) fn validate_packet(&self, packet: &[u8]) -> Result<packet::ParsedPacket, MeshError> {
        if packet.len() > usize::from(self.mtu) {
            return Err(MeshError::with_context(
                ErrorCode::PacketTooLong,
                format!("packet exceeds MTU {}", self.mtu),
            ));
        }
        packet::parse_packet(packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;

    fn base_config() -> InstanceConfig {
        let mut config = InstanceConfig::new(
            InstanceId::new("test").unwrap(),
            NetworkId::from_bytes([1; 16]),
            Some(DeviceId::from_bytes([2; 32])),
            "MeshVia Test",
        );
        config.addresses = vec![TunAddress {
            address: "10.88.0.1".parse().unwrap(),
            prefix_len: 24,
        }];
        config
    }

    #[test]
    fn queue_capacity_and_timeouts_are_bounded() {
        let mut config = base_config();
        assert!(config.validate().is_ok());
        config.packet_queue_capacity = 0;
        assert_eq!(
            config.validate().unwrap_err().code,
            ErrorCode::InvalidQueueCapacity
        );

        let mut config = base_config();
        config.start_timeout = Duration::ZERO;
        assert!(config.validate().is_err());

        let mut config = base_config();
        config.selftest_timeout = Duration::from_secs(61);
        assert!(config.validate().is_err());
    }

    #[test]
    fn tun_config_is_the_single_validated_shape() {
        let config = base_config();
        let tun = config.tun_config();
        assert_eq!(tun.instance_id, config.instance_id);
        assert_eq!(tun.mtu, config.mtu);
        assert_eq!(tun.addresses, config.addresses);
    }

    #[test]
    fn packet_larger_than_mtu_is_rejected_before_parsing() {
        let config = base_config();
        let oversized = vec![0u8; usize::from(config.mtu) + 1];
        assert_eq!(
            config.validate_packet(&oversized).unwrap_err().code,
            ErrorCode::PacketTooLong
        );
    }

    #[test]
    fn dns_configuration_is_carried_through() {
        let mut config = base_config();
        config.dns_servers = vec!["10.88.0.53".parse::<IpAddr>().unwrap()];
        assert!(config.validate().is_ok());
    }
}
