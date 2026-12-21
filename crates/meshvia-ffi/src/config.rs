use meshvia_core::InstanceConfig;
use meshvia_platform::{Route, TunAddress};
use meshvia_types::{DeviceId, ErrorCode, InstanceId, MeshError, NetworkId};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::time::Duration;

/// JSON configuration accepted by the C ABI and JNI bridge. Fields that belong
/// to P1 identity are optional and stay `None`; they are never fabricated.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineConfig {
    pub instance_id: String,
    pub network_id: String,
    #[serde(default)]
    pub device_id: Option<String>,
    pub display_name: String,
    pub addresses: Vec<TunAddress>,
    pub mtu: u16,
    #[serde(default)]
    pub routes: Vec<Route>,
    #[serde(default)]
    pub dns_servers: Vec<IpAddr>,
    #[serde(default = "default_true")]
    pub split_tunnel: bool,
    #[serde(default = "default_queue_capacity")]
    pub packet_queue_capacity: usize,
    #[serde(default = "default_start_timeout")]
    pub start_timeout_ms: u64,
    #[serde(default = "default_stop_timeout")]
    pub stop_timeout_ms: u64,
    #[serde(default = "default_selftest_timeout")]
    pub selftest_timeout_ms: u64,
}

const fn default_true() -> bool {
    true
}

const fn default_queue_capacity() -> usize {
    256
}

const fn default_start_timeout() -> u64 {
    10_000
}

const fn default_stop_timeout() -> u64 {
    5_000
}

const fn default_selftest_timeout() -> u64 {
    4_000
}

impl EngineConfig {
    pub fn into_instance_config(self) -> Result<InstanceConfig, MeshError> {
        let instance_id = InstanceId::new(self.instance_id).map_err(|error| {
            MeshError::with_context(ErrorCode::InvalidInstanceId, error.to_string())
        })?;
        let network_id = NetworkId::from_hex(&self.network_id).map_err(|error| {
            MeshError::with_context(ErrorCode::InvalidNetworkId, error.to_string())
        })?;
        let device_id = match self.device_id {
            Some(value) => Some(DeviceId::from_hex(&value).map_err(|error| {
                MeshError::with_context(ErrorCode::InvalidDeviceId, error.to_string())
            })?),
            None => None,
        };
        let mut config = InstanceConfig::new(instance_id, network_id, device_id, self.display_name);
        config.addresses = self.addresses;
        config.mtu = self.mtu;
        config.routes = self.routes;
        config.dns_servers = self.dns_servers;
        config.split_tunnel = self.split_tunnel;
        config.packet_queue_capacity = self.packet_queue_capacity;
        config.start_timeout = Duration::from_millis(self.start_timeout_ms);
        config.stop_timeout = Duration::from_millis(self.stop_timeout_ms);
        config.selftest_timeout = Duration::from_millis(self.selftest_timeout_ms);
        config.validate()?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> EngineConfig {
        EngineConfig {
            instance_id: "ffi-test".into(),
            network_id: "01".repeat(16),
            device_id: None,
            display_name: "MeshVia FFI Test".into(),
            addresses: vec![TunAddress {
                address: "10.88.0.1".parse().unwrap(),
                prefix_len: 24,
            }],
            mtu: 1420,
            routes: vec![],
            dns_servers: vec![],
            split_tunnel: true,
            packet_queue_capacity: 256,
            start_timeout_ms: 10_000,
            stop_timeout_ms: 5_000,
            selftest_timeout_ms: 4_000,
        }
    }

    #[test]
    fn missing_identity_is_a_truthful_none() {
        assert!(config().into_instance_config().unwrap().device_id.is_none());
    }

    #[test]
    fn malformed_ids_are_rejected_with_typed_codes() {
        let mut value = config();
        value.instance_id = "bad id".into();
        assert_eq!(
            value.into_instance_config().unwrap_err().code,
            ErrorCode::InvalidInstanceId
        );

        let mut value = config();
        value.network_id = "zz".into();
        assert_eq!(
            value.into_instance_config().unwrap_err().code,
            ErrorCode::InvalidNetworkId
        );

        let mut value = config();
        value.device_id = Some("not-hex".into());
        assert_eq!(
            value.into_instance_config().unwrap_err().code,
            ErrorCode::InvalidDeviceId
        );
    }

    #[test]
    fn out_of_range_timeouts_and_mtu_are_rejected() {
        let mut value = config();
        value.start_timeout_ms = 1;
        assert!(value.into_instance_config().is_err());

        let mut value = config();
        value.mtu = 100;
        assert!(value.into_instance_config().is_err());
    }
}
