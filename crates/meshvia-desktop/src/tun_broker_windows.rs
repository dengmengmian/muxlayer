//! Non-Unix placeholder for the macOS UTUN broker client and host adapter.

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use meshvia_platform::{
    Capabilities, NetworkChangeMonitor, NetworkHost, PlatformLease, PlatformResult, Route,
    SecretKey, SecretStore, SecretValue, SocketFactory, TokioSocketFactory, TunConfig, TunDevice,
    VpnPermissionStatus,
};
use meshvia_types::{ErrorCode, MeshError, PlatformKind};

pub fn default_socket_path() -> PathBuf {
    std::env::var_os("MESHVIA_UTUN_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/run/meshvia/utun.sock"))
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct HelperStatus {
    pub socket: String,
    pub available: bool,
    pub detail: String,
}

fn unsupported() -> MeshError {
    MeshError::with_context(
        ErrorCode::PlatformUnsupported,
        "the desktop UTUN helper is only available on macOS",
    )
}

pub struct HelperTun {
    ifname: String,
    mtu: usize,
}

impl HelperTun {
    pub fn ifname(&self) -> &str {
        &self.ifname
    }
}

#[async_trait]
impl TunDevice for HelperTun {
    fn mtu(&self) -> usize {
        self.mtu
    }

    async fn read_packet(&mut self, _buffer: &mut [u8]) -> PlatformResult<usize> {
        Err(unsupported())
    }

    async fn write_packet(&mut self, _packet: &[u8]) -> PlatformResult<()> {
        Err(unsupported())
    }

    async fn close(&mut self) -> PlatformResult<()> {
        Ok(())
    }
}

#[derive(Clone)]
pub struct HelperClient {
    socket: PathBuf,
}

impl HelperClient {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
        }
    }

    pub fn from_env() -> Self {
        Self::new(default_socket_path())
    }

    pub fn socket_path(&self) -> &std::path::Path {
        &self.socket
    }

    pub async fn status(&self) -> HelperStatus {
        HelperStatus {
            socket: self.socket.display().to_string(),
            available: false,
            detail: "the desktop UTUN helper is only available on macOS".to_owned(),
        }
    }

    pub async fn open_tun(&self, _config: &TunConfig) -> Result<(HelperTun, String), MeshError> {
        Err(unsupported())
    }
}

pub struct HelperHost {
    _client: HelperClient,
    interface: Mutex<Option<String>>,
}

impl HelperHost {
    pub fn new(client: HelperClient) -> Self {
        Self {
            _client: client,
            interface: Mutex::new(None),
        }
    }

    pub fn interface_name(&self) -> Option<String> {
        self.interface
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[async_trait]
impl NetworkHost for HelperHost {
    fn platform(&self) -> PlatformKind {
        PlatformKind::Unknown
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            tun: false,
            ipv4: false,
            ipv6: false,
            route_configuration: false,
            system_dns: false,
            secure_key_storage: false,
            network_change_events: false,
            socket_protection: false,
        }
    }

    fn permission_status(&self) -> VpnPermissionStatus {
        VpnPermissionStatus::NotRequired
    }

    async fn open_tun(&self, _config: &TunConfig) -> PlatformResult<Box<dyn TunDevice>> {
        Err(unsupported())
    }

    async fn apply_routes(&self, _routes: &[Route]) -> PlatformResult<Box<dyn PlatformLease>> {
        Err(unsupported())
    }

    async fn apply_dns(&self, _servers: &[IpAddr]) -> PlatformResult<Box<dyn PlatformLease>> {
        Err(unsupported())
    }

    fn network_changes(&self) -> Option<Box<dyn NetworkChangeMonitor>> {
        None
    }

    fn sockets(&self) -> Arc<dyn SocketFactory> {
        Arc::new(TokioSocketFactory::new(None))
    }

    fn secrets(&self) -> Arc<dyn SecretStore> {
        Arc::new(UnusedSecretStore)
    }
}

struct UnusedSecretStore;

#[async_trait]
impl SecretStore for UnusedSecretStore {
    async fn get(&self, _key: &SecretKey) -> PlatformResult<Option<SecretValue>> {
        Ok(None)
    }

    async fn set(&self, _key: &SecretKey, _value: SecretValue) -> PlatformResult<()> {
        Err(unsupported())
    }

    async fn delete(&self, _key: &SecretKey) -> PlatformResult<bool> {
        Ok(false)
    }
}
