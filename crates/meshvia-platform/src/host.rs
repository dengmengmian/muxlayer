//! The Host contract. All methods are cancellable by dropping the future; the
//! core additionally enforces timeouts at the lifecycle boundary.

use crate::config::{Capabilities, Route, TunConfig, VpnPermissionStatus};
use crate::secret::SecretStore;
use crate::socket::SocketFactory;
use async_trait::async_trait;
use meshvia_types::{MeshError, NetworkChangeKind, PlatformKind};
use std::net::IpAddr;
use std::sync::Arc;

pub type PlatformResult<T> = Result<T, MeshError>;

/// A single virtual interface. One instance owns exactly one `TunDevice`.
///
/// `read_packet` must return exactly one complete IP packet. It must never
/// return 0, and must fail with `PacketTooLong` if the Host would truncate.
#[async_trait]
pub trait TunDevice: Send {
    fn mtu(&self) -> usize;
    async fn read_packet(&mut self, buffer: &mut [u8]) -> PlatformResult<usize>;
    async fn write_packet(&mut self, packet: &[u8]) -> PlatformResult<()>;
    /// Independent read/write handle for the same interface, when the platform
    /// can support it. A privileged host uses this to run the two directions
    /// in separate tasks; a blocked write must not stop the opposite read.
    /// The default fails closed.
    async fn duplicate(&mut self) -> PlatformResult<Box<dyn TunDevice>> {
        Err(MeshError::with_context(
            meshvia_types::ErrorCode::PlatformUnsupported,
            "this TUN device cannot be duplicated",
        ))
    }
    /// Releases the OS handle. Idempotent. The core calls this before leaving
    /// the packet loop; dropping the object is a fallback, not the contract.
    async fn close(&mut self) -> PlatformResult<()>;
}

/// A reversible system change (routes or DNS). The core holds at most one lease
/// per domain and reverts it during stop, including after a runtime failure.
#[async_trait]
pub trait PlatformLease: Send {
    async fn revert(self: Box<Self>) -> PlatformResult<()>;
}

/// Route and DNS changes are part of tunnel network settings on some platforms
/// (Network Extension, VpnService, a Wintun adapter owned by the service).
/// Those settings are removed together with the tunnel; this lease documents
/// that the OS owns the rollback.
#[derive(Debug, Default)]
pub struct TunnelSettingsLease;

#[async_trait]
impl PlatformLease for TunnelSettingsLease {
    async fn revert(self: Box<Self>) -> PlatformResult<()> {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkChange {
    pub kind: NetworkChangeKind,
    pub interface_count: usize,
}

#[async_trait]
pub trait NetworkChangeMonitor: Send {
    /// Resolves on the next observed change. The core cancels by dropping it.
    async fn next_change(&mut self) -> PlatformResult<NetworkChange>;
}

/// Operating-system resources required by the portable core.
#[async_trait]
pub trait NetworkHost: Send + Sync {
    fn platform(&self) -> PlatformKind;
    fn capabilities(&self) -> Capabilities;
    fn permission_status(&self) -> VpnPermissionStatus;

    async fn open_tun(&self, config: &TunConfig) -> PlatformResult<Box<dyn TunDevice>>;

    /// Apply routes that are not already installed as part of `open_tun`.
    /// Return `TunnelSettingsLease` when they were part of tunnel settings.
    async fn apply_routes(&self, routes: &[Route]) -> PlatformResult<Box<dyn PlatformLease>>;

    /// Apply DNS servers; same lease semantics as routes.
    async fn apply_dns(&self, servers: &[IpAddr]) -> PlatformResult<Box<dyn PlatformLease>>;

    /// `None` means the Host cannot observe network changes; the capability
    /// flag must agree with this answer.
    fn network_changes(&self) -> Option<Box<dyn NetworkChangeMonitor>>;

    /// Underlay socket creation. Android hosts must protect the descriptor
    /// before it can send traffic, otherwise the tunnel loops into itself.
    fn sockets(&self) -> Arc<dyn SocketFactory>;

    fn secrets(&self) -> Arc<dyn SecretStore>;
}
