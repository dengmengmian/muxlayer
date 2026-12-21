//! The macOS UTUN development Host: a real `utunN` device wired to the
//! portable `MeshRuntime` through the same `NetworkHost` contract used by the
//! Network Extension, Windows service and Android VpnService hosts.

use crate::config::{DevRanges, MacSystemConfig, SystemConfig};
use crate::state::{clear_if_stale, remove_state, write_state, DevState};
use crate::utun::{interface_addresses, open_utun, OpenedUtun, UtunDevice};
use async_trait::async_trait;
use meshvia_platform::{
    Capabilities, NetworkChange, NetworkChangeKind, NetworkChangeMonitor, NetworkHost,
    PlatformLease, PlatformResult, Route, SecretKey, SecretStore, SecretValue, SocketFactory,
    TokioSocketFactory, TunAddress, TunConfig, TunDevice, TunnelSettingsLease, VpnPermissionStatus,
};
use meshvia_types::{ErrorCode, MeshError, PlatformKind};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::net::IpAddr as StdIpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Opens a utun unit. Injected in tests so rollback/state logic can run without
/// root; production always uses `MacUtunOpener`.
pub trait UtunOpener: Send + Sync {
    fn open(&self) -> Result<OpenedUtun, MeshError>;
}

#[derive(Debug, Default)]
pub struct MacUtunOpener;

impl UtunOpener for MacUtunOpener {
    fn open(&self) -> Result<OpenedUtun, MeshError> {
        open_utun()
    }
}

pub struct UtunHost {
    ranges: DevRanges,
    state_path: PathBuf,
    owner: (u32, u32),
    system: Arc<dyn SystemConfig>,
    opener: Arc<dyn UtunOpener>,
    interface: Arc<Mutex<Option<String>>>,
    addresses: Mutex<Vec<TunAddress>>,
    require_root: bool,
    fail_after_address: bool,
}

impl UtunHost {
    pub fn new(ranges: DevRanges, state_path: PathBuf, owner: (u32, u32)) -> Self {
        Self {
            ranges,
            state_path,
            owner,
            system: Arc::new(MacSystemConfig::system()),
            opener: Arc::new(MacUtunOpener),
            interface: Arc::new(Mutex::new(None)),
            addresses: Mutex::new(Vec::new()),
            require_root: true,
            fail_after_address: false,
        }
    }

    #[cfg(test)]
    fn with_test_components(
        ranges: DevRanges,
        state_path: PathBuf,
        owner: (u32, u32),
        system: Arc<dyn SystemConfig>,
        opener: Arc<dyn UtunOpener>,
    ) -> Self {
        Self {
            ranges,
            state_path,
            owner,
            system,
            opener,
            interface: Arc::new(Mutex::new(None)),
            addresses: Mutex::new(Vec::new()),
            require_root: false,
            fail_after_address: false,
        }
    }

    pub fn with_failure_injection(mut self, enabled: bool) -> Self {
        self.fail_after_address = enabled;
        self
    }

    pub fn interface_name(&self) -> Option<String> {
        self.interface
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn connected_prefix(&self, route: &Route) -> bool {
        self.addresses
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .any(|address| {
                if address.family() != route.family() || address.prefix_len != route.prefix_len {
                    return false;
                }
                match (address.address, route.destination) {
                    (StdIpAddr::V4(local), StdIpAddr::V4(destination)) => {
                        let mask = if address.prefix_len == 0 {
                            0
                        } else {
                            u32::MAX << (32 - address.prefix_len)
                        };
                        u32::from(local) & mask == u32::from(destination) & mask
                    }
                    (StdIpAddr::V6(local), StdIpAddr::V6(destination)) => {
                        let mask = if address.prefix_len == 0 {
                            0
                        } else {
                            u128::MAX << (128 - address.prefix_len)
                        };
                        u128::from(local) & mask == u128::from(destination) & mask
                    }
                    _ => false,
                }
            })
    }
}

#[async_trait]
impl NetworkHost for UtunHost {
    fn platform(&self) -> PlatformKind {
        PlatformKind::MacOs
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            tun: true,
            ipv4: true,
            ipv6: true,
            route_configuration: true,
            // The development backend deliberately never changes DNS.
            system_dns: false,
            secure_key_storage: false,
            network_change_events: true,
            socket_protection: false,
        }
    }

    fn permission_status(&self) -> VpnPermissionStatus {
        // No system VPN permission exists for a raw utun. Root is enforced by
        // `open_tun`, where the error can carry an actionable context.
        VpnPermissionStatus::NotRequired
    }

    async fn open_tun(&self, config: &TunConfig) -> PlatformResult<Box<dyn TunDevice>> {
        if self.require_root && unsafe { libc::geteuid() } != 0 {
            return Err(MeshError::with_context(
                ErrorCode::PermissionDenied,
                "the macOS UTUN development backend requires root; run meshvia-dev-host with sudo",
            ));
        }
        self.ranges.validate_tunnel(config)?;
        if let Some(binding) = self
            .interface
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        {
            return Err(MeshError::with_context(
                ErrorCode::AlreadyRunning,
                format!("{binding} is already owned by this host"),
            ));
        }
        if let Some(stale) = clear_if_stale(&self.state_path)? {
            eprintln!(
                "meshvia-utun: removed stale state for {} (pid {}, interface gone)",
                stale.interface, stale.pid
            );
        }
        for address in &config.addresses {
            if let Some(owner) = self.system.address_owner(address.address)? {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!(
                        "refusing to assign {}: already owned by interface {owner}",
                        address.address
                    ),
                ));
            }
        }
        for route in &config.routes {
            if let Some(existing) = self.system.route_lookup(route.destination)? {
                if existing.prefix_len >= route.prefix_len && !existing.cloned {
                    return Err(MeshError::with_context(
                        ErrorCode::RouteApplyFailed,
                        format!(
                            "refusing to add route {}/{}: an existing route {}/{} at least as specific points at {}",
                            route.destination,
                            route.prefix_len,
                            existing.destination,
                            existing.prefix_len,
                            existing.interface
                        ),
                    ));
                }
                // A broader route (for example a full-tunnel proxy's supernet)
                // is left untouched; the dedicated test route below is more
                // specific and is removed on stop. A cloned host route is the
                // proxy supernet's per-destination cache, not an explicit
                // route, so the overlay peer's own host route may replace it.
            }
        }

        let opened = self.opener.open()?;
        let ifname = opened.ifname.clone();
        if let Err(error) = self
            .system
            .configure_interface(&ifname, &config.addresses, config.mtu)
        {
            // Dropping the kernel-control socket destroys this utun unit and
            // every address/connected route the kernel attached to it.
            drop(opened.fd);
            remove_state(&self.state_path);
            return Err(error);
        }
        if let Err(error) = self.system.verify_interface(&ifname, &config.addresses) {
            drop(opened.fd);
            remove_state(&self.state_path);
            return Err(error);
        }
        if self.fail_after_address {
            drop(opened.fd);
            remove_state(&self.state_path);
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                "injected failure after interface address configuration",
            ));
        }
        let state = DevState::new(
            std::process::id(),
            self.owner.0,
            ifname.clone(),
            config
                .addresses
                .iter()
                .map(|address| format!("{}/{}", address.address, address.prefix_len))
                .collect(),
            config
                .routes
                .iter()
                .map(|route| format!("{}/{}", route.destination, route.prefix_len))
                .collect(),
        );
        if let Err(error) = write_state(&self.state_path, &state, Some(self.owner)) {
            drop(opened.fd);
            return Err(error);
        }
        let device = match UtunDevice::new(
            opened.fd,
            ifname.clone(),
            usize::from(config.mtu),
            self.state_path.clone(),
            self.interface.clone(),
        ) {
            Ok(device) => device,
            Err(error) => {
                remove_state(&self.state_path);
                return Err(error);
            }
        };
        *self
            .addresses
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config.addresses.clone();
        *self
            .interface
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ifname);
        Ok(Box::new(device))
    }

    async fn apply_routes(&self, routes: &[Route]) -> PlatformResult<Box<dyn PlatformLease>> {
        let ifname = self.interface_name().ok_or_else(|| {
            MeshError::with_context(ErrorCode::NotRunning, "utun interface is not open")
        })?;
        let mut added = Vec::new();
        for route in routes {
            if self.connected_prefix(route) {
                // The kernel creates this route with the interface address.
                continue;
            }
            if let Some(existing) = self.system.route_lookup(route.destination)? {
                if existing.interface == ifname && existing.prefix_len >= route.prefix_len {
                    // Already installed by this host (for example the
                    // kernel's connected route); do not add a duplicate.
                    continue;
                }
                if existing.prefix_len >= route.prefix_len && !existing.cloned {
                    let error = MeshError::with_context(
                        ErrorCode::RouteApplyFailed,
                        format!(
                            "route {}/{} already points at {} as {}/{} (at least as specific)",
                            route.destination,
                            route.prefix_len,
                            existing.interface,
                            existing.destination,
                            existing.prefix_len
                        ),
                    );
                    rollback_routes(&*self.system, &ifname, &added);
                    return Err(error);
                }
                // A cloned host route comes from a broader route (typically a
                // full-tunnel proxy's supernet). It is not an explicit route
                // for this destination, so the overlay peer's host route may
                // be installed over it.
            }
            if let Err(error) = self.system.add_route(&ifname, route) {
                rollback_routes(&*self.system, &ifname, &added);
                return Err(error);
            }
            added.push(*route);
        }
        Ok(Box::new(UtunRouteLease {
            ifname,
            routes: added,
            system: self.system.clone(),
        }))
    }

    async fn apply_dns(&self, servers: &[StdIpAddr]) -> PlatformResult<Box<dyn PlatformLease>> {
        if servers.is_empty() {
            return Ok(Box::new(TunnelSettingsLease));
        }
        Err(MeshError::with_context(
            ErrorCode::SystemDnsUnsupported,
            "the macOS UTUN development backend never changes system DNS",
        ))
    }

    fn network_changes(&self) -> Option<Box<dyn NetworkChangeMonitor>> {
        Some(Box::new(PollingNetworkMonitor::new()))
    }

    fn sockets(&self) -> Arc<dyn SocketFactory> {
        Arc::new(TokioSocketFactory::new(None))
    }

    fn secrets(&self) -> Arc<dyn SecretStore> {
        Arc::new(MemorySecretStore::default())
    }
}

fn rollback_routes(system: &dyn SystemConfig, ifname: &str, routes: &[Route]) {
    for route in routes.iter().rev() {
        if let Err(error) = system.delete_route(ifname, route) {
            eprintln!(
                "meshvia-utun: rollback delete {}/{} failed: {error}",
                route.destination, route.prefix_len
            );
        }
    }
}

pub struct UtunRouteLease {
    ifname: String,
    routes: Vec<Route>,
    system: Arc<dyn SystemConfig>,
}

#[async_trait]
impl PlatformLease for UtunRouteLease {
    async fn revert(self: Box<Self>) -> PlatformResult<()> {
        let mut failure = None;
        for route in self.routes.iter().rev() {
            if let Err(error) = self.system.delete_route(&self.ifname, route) {
                failure.get_or_insert(error);
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

struct PollingNetworkMonitor {
    interval: tokio::time::Interval,
    last: u64,
}

impl PollingNetworkMonitor {
    fn new() -> Self {
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        Self {
            interval,
            last: interface_signature(),
        }
    }
}

#[async_trait]
impl NetworkChangeMonitor for PollingNetworkMonitor {
    async fn next_change(&mut self) -> PlatformResult<NetworkChange> {
        loop {
            self.interval.tick().await;
            let current = match interface_signature_checked() {
                Ok(current) => current,
                Err(error) => return Err(error),
            };
            if current != self.last {
                self.last = current;
                let count = interface_addresses()
                    .map(|addresses| {
                        addresses
                            .into_iter()
                            .map(|(name, _)| name)
                            .collect::<std::collections::BTreeSet<_>>()
                            .len()
                    })
                    .unwrap_or(0);
                return Ok(NetworkChange {
                    kind: NetworkChangeKind::InterfaceChanged,
                    interface_count: count,
                });
            }
        }
    }
}

fn interface_signature() -> u64 {
    interface_signature_checked().unwrap_or(0)
}

fn interface_signature_checked() -> PlatformResult<u64> {
    let mut entries: Vec<(String, StdIpAddr)> = interface_addresses()?
        .into_iter()
        .filter(|(name, _)| name != "lo0")
        .collect();
    entries.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.to_string().cmp(&right.1.to_string()))
    });
    let mut hasher = DefaultHasher::new();
    entries.hash(&mut hasher);
    Ok(hasher.finish())
}

#[derive(Default)]
struct MemorySecretStore {
    values: Mutex<HashMap<String, Vec<u8>>>,
}

#[async_trait]
impl SecretStore for MemorySecretStore {
    async fn get(&self, key: &SecretKey) -> PlatformResult<Option<SecretValue>> {
        Ok(self
            .values
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(key.as_str())
            .map(|bytes| SecretValue::new(bytes.clone())))
    }

    async fn set(&self, key: &SecretKey, value: SecretValue) -> PlatformResult<()> {
        self.values
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key.as_str().to_owned(), value.expose_secret().to_vec());
        Ok(())
    }

    async fn delete(&self, key: &SecretKey) -> PlatformResult<bool> {
        Ok(self
            .values
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(key.as_str())
            .is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{default_ranges, RouteLookup};
    use meshvia_platform::TunConfig;
    use meshvia_types::{InstanceId, NetworkId};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::sync::Mutex as StdMutex;

    struct FakeSystem {
        fail_configure: bool,
        fail_route_add_at: Option<usize>,
        calls: StdMutex<Vec<String>>,
        route_lookup: StdMutex<Option<RouteLookup>>,
    }

    impl FakeSystem {
        fn new() -> Self {
            Self {
                fail_configure: false,
                fail_route_add_at: None,
                calls: StdMutex::new(Vec::new()),
                route_lookup: StdMutex::new(None),
            }
        }
    }

    impl SystemConfig for FakeSystem {
        fn configure_interface(
            &self,
            _ifname: &str,
            _addresses: &[TunAddress],
            _mtu: u16,
        ) -> Result<(), MeshError> {
            self.calls.lock().unwrap().push("configure".to_owned());
            if self.fail_configure {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    "injected configure failure",
                ));
            }
            Ok(())
        }

        fn verify_interface(
            &self,
            _ifname: &str,
            _addresses: &[TunAddress],
        ) -> Result<(), MeshError> {
            self.calls.lock().unwrap().push("verify".to_owned());
            Ok(())
        }

        fn add_route(&self, _ifname: &str, route: &Route) -> Result<(), MeshError> {
            let mut calls = self.calls.lock().unwrap();
            calls.push(format!("add {}/{}", route.destination, route.prefix_len));
            if self.fail_route_add_at == Some(calls.len()) {
                return Err(MeshError::with_context(
                    ErrorCode::RouteApplyFailed,
                    "injected route failure",
                ));
            }
            Ok(())
        }

        fn delete_route(&self, _ifname: &str, route: &Route) -> Result<(), MeshError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("delete {}/{}", route.destination, route.prefix_len));
            Ok(())
        }

        fn route_lookup(&self, destination: StdIpAddr) -> Result<Option<RouteLookup>, MeshError> {
            let lookup = self.route_lookup.lock().unwrap().clone();
            Ok(lookup.filter(|lookup| route_covers(lookup, destination)))
        }

        fn address_owner(&self, _address: StdIpAddr) -> Result<Option<String>, MeshError> {
            Ok(None)
        }

        fn interface_exists(&self, _ifname: &str) -> bool {
            false
        }
    }

    struct FakeOpener {
        peer: StdMutex<Option<UnixStream>>,
    }

    impl FakeOpener {
        fn new() -> Self {
            Self {
                peer: StdMutex::new(None),
            }
        }
    }

    impl UtunOpener for FakeOpener {
        fn open(&self) -> Result<OpenedUtun, MeshError> {
            let (device, peer) = UnixStream::pair().map_err(|error| {
                MeshError::with_context(ErrorCode::TunOpenFailed, error.to_string())
            })?;
            *self.peer.lock().unwrap() = Some(peer);
            Ok(OpenedUtun {
                fd: OwnedFd::from(device),
                ifname: "utun99".to_owned(),
            })
        }
    }

    fn route_covers(lookup: &RouteLookup, destination: StdIpAddr) -> bool {
        match (lookup.destination, destination) {
            (StdIpAddr::V4(network), StdIpAddr::V4(destination)) => {
                let mask = if lookup.prefix_len == 0 {
                    0
                } else {
                    u32::MAX << (32 - lookup.prefix_len)
                };
                u32::from(network) & mask == u32::from(destination) & mask
            }
            (StdIpAddr::V6(network), StdIpAddr::V6(destination)) => {
                let mask = if lookup.prefix_len == 0 {
                    0
                } else {
                    u128::MAX << (128 - lookup.prefix_len)
                };
                u128::from(network) & mask == u128::from(destination) & mask
            }
            _ => false,
        }
    }

    fn expect_err<T>(result: Result<T, MeshError>) -> MeshError {
        match result {
            Ok(_) => panic!("expected an error"),
            Err(error) => error,
        }
    }

    fn temp_state(tag: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("meshvia-utun-host-{tag}-{}", std::process::id()))
            .join("dev-utun-state.json")
    }

    fn config() -> TunConfig {
        TunConfig {
            instance_id: InstanceId::new("dev").unwrap(),
            network_id: NetworkId::from_bytes([1; 16]),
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
                Route {
                    destination: "10.213.99.0".parse().unwrap(),
                    prefix_len: 24,
                },
                Route {
                    destination: "fd7d:213:99::".parse().unwrap(),
                    prefix_len: 64,
                },
            ],
            dns_servers: Vec::new(),
            split_tunnel: true,
        }
    }

    fn host(tag: &str, system: Arc<FakeSystem>, opener: Arc<FakeOpener>) -> (UtunHost, PathBuf) {
        let state = temp_state(tag);
        (
            UtunHost::with_test_components(default_ranges(), state.clone(), (0, 0), system, opener),
            state,
        )
    }

    #[tokio::test]
    async fn open_tun_without_root_is_permission_denied() {
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let state = temp_state("root-denied");
        let host = UtunHost::new(default_ranges(), state, (0, 0));
        let error = expect_err(host.open_tun(&config()).await);
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert!(error.context.unwrap_or_default().contains("requires root"));
    }

    #[tokio::test]
    async fn open_and_close_manage_state_and_interface_slot() {
        let system = Arc::new(FakeSystem::new());
        let opener = Arc::new(FakeOpener::new());
        let (host, state) = host("open", system, opener);
        let device = host.open_tun(&config()).await.unwrap();
        assert_eq!(host.interface_name().as_deref(), Some("utun99"));
        assert!(state.exists());
        drop(device);
        assert!(host.interface_name().is_none());
        assert!(!state.exists());
        let _ = std::fs::remove_dir_all(state.parent().unwrap());
    }

    #[tokio::test]
    async fn configure_failure_removes_state_and_leaves_no_interface() {
        let system = Arc::new(FakeSystem {
            fail_configure: true,
            ..FakeSystem::new()
        });
        let opener = Arc::new(FakeOpener::new());
        let (host, state) = host("configure-fail", system, opener);
        let error = expect_err(host.open_tun(&config()).await);
        assert_eq!(error.code, ErrorCode::TunOpenFailed);
        assert!(host.interface_name().is_none());
        assert!(!state.exists());
        let _ = std::fs::remove_dir_all(state.parent().unwrap());
    }

    #[tokio::test]
    async fn injected_failure_after_address_cleans_up() {
        let system = Arc::new(FakeSystem::new());
        let opener = Arc::new(FakeOpener::new());
        let (host, state) = host("after-address", system, opener);
        let host = host.with_failure_injection(true);
        let error = expect_err(host.open_tun(&config()).await);
        assert_eq!(error.code, ErrorCode::TunOpenFailed);
        assert!(!state.exists());
        let _ = std::fs::remove_dir_all(state.parent().unwrap());
    }

    #[tokio::test]
    async fn route_failure_rolls_back_previously_added_routes() {
        let system = Arc::new(FakeSystem {
            fail_route_add_at: Some(4),
            ..FakeSystem::new()
        });
        let opener = Arc::new(FakeOpener::new());
        let (host, state) = host("route-fail", system.clone(), opener);
        let device = host.open_tun(&config()).await.unwrap();
        let error = expect_err(host.apply_routes(&config().routes).await);
        assert_eq!(error.code, ErrorCode::RouteApplyFailed);
        let calls = system.calls.lock().unwrap().clone();
        assert!(calls.iter().any(|call| call == "add 10.213.99.0/24"));
        assert!(calls.iter().any(|call| call == "delete 10.213.99.0/24"));
        drop(device);
        let _ = std::fs::remove_dir_all(state.parent().unwrap());
    }

    #[tokio::test]
    async fn connected_routes_are_left_to_the_kernel() {
        let system = Arc::new(FakeSystem::new());
        let opener = Arc::new(FakeOpener::new());
        let (host, state) = host("connected", system.clone(), opener);
        let device = host.open_tun(&config()).await.unwrap();
        let lease = host.apply_routes(&config().routes).await.unwrap();
        let calls = system.calls.lock().unwrap().clone();
        assert!(!calls.iter().any(|call| call == "add 10.213.77.0/24"));
        assert!(!calls.iter().any(|call| call == "add fd7d:213:77::/64"));
        assert!(calls.iter().any(|call| call == "add 10.213.99.0/24"));
        lease.revert().await.unwrap();
        let calls = system.calls.lock().unwrap().clone();
        assert!(calls.iter().any(|call| call == "delete 10.213.99.0/24"));
        drop(device);
        let _ = std::fs::remove_dir_all(state.parent().unwrap());
    }

    #[tokio::test]
    async fn broader_existing_route_is_allowed_and_overridden_by_the_test_prefix() {
        let system = Arc::new(FakeSystem::new());
        *system.route_lookup.lock().unwrap() = Some(RouteLookup {
            interface: "utun6".to_owned(),
            destination: "8.0.0.0".parse().unwrap(),
            prefix_len: 5,
            cloned: false,
        });
        let opener = Arc::new(FakeOpener::new());
        let (host, state) = host("broader-route", system.clone(), opener);
        let device = host.open_tun(&config()).await.unwrap();
        let lease = host.apply_routes(&config().routes).await.unwrap();
        let calls = system.calls.lock().unwrap().clone();
        assert!(calls.iter().any(|call| call == "add 10.213.99.0/24"));
        assert!(calls.iter().any(|call| call == "add fd7d:213:99::/64"));
        drop(lease);
        drop(device);
        let _ = std::fs::remove_dir_all(state.parent().unwrap());
    }

    #[tokio::test]
    async fn cloned_proxy_host_route_is_overridden_by_the_peer_route() {
        let system = Arc::new(FakeSystem::new());
        *system.route_lookup.lock().unwrap() = Some(RouteLookup {
            interface: "utun6".to_owned(),
            destination: "10.213.77.193".parse().unwrap(),
            prefix_len: 32,
            cloned: true,
        });
        let mut cfg = config();
        cfg.routes.push(Route {
            destination: "10.213.77.193".parse().unwrap(),
            prefix_len: 32,
        });
        let opener = Arc::new(FakeOpener::new());
        let (host, state) = host("cloned-route", system.clone(), opener);
        let device = host
            .open_tun(&cfg)
            .await
            .expect("a cloned proxy supernet route must not block the peer host route");
        let lease = host.apply_routes(&cfg.routes).await.unwrap();
        let calls = system.calls.lock().unwrap().clone();
        assert!(calls.iter().any(|call| call == "add 10.213.77.193/32"));
        drop(lease);
        drop(device);
        let _ = std::fs::remove_dir_all(state.parent().unwrap());
    }

    #[tokio::test]
    async fn equally_specific_existing_route_is_rejected_before_opening() {
        let system = Arc::new(FakeSystem::new());
        *system.route_lookup.lock().unwrap() = Some(RouteLookup {
            interface: "en0".to_owned(),
            destination: "10.213.99.0".parse().unwrap(),
            prefix_len: 24,
            cloned: false,
        });
        let opener = Arc::new(FakeOpener::new());
        let (host, state) = host("specific-route", system.clone(), opener);
        let error = expect_err(host.open_tun(&config()).await);
        assert_eq!(error.code, ErrorCode::RouteApplyFailed);
        assert!(system.calls.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(state.parent().unwrap());
    }

    #[tokio::test]
    async fn foreign_route_owner_is_rejected_without_adding() {
        let system = Arc::new(FakeSystem::new());
        let opener = Arc::new(FakeOpener::new());
        let (host, state) = host("foreign-route", system.clone(), opener);
        let device = host.open_tun(&config()).await.unwrap();
        *system.route_lookup.lock().unwrap() = Some(RouteLookup {
            interface: "en0".to_owned(),
            destination: "10.213.99.0".parse().unwrap(),
            prefix_len: 24,
            cloned: false,
        });
        let error = expect_err(host.apply_routes(&config().routes).await);
        assert_eq!(error.code, ErrorCode::RouteApplyFailed);
        assert!(!system
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|call| call.starts_with("add ")));
        drop(device);
        let _ = std::fs::remove_dir_all(state.parent().unwrap());
    }
}
