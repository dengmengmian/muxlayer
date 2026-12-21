use async_trait::async_trait;
use meshvia_platform::{
    Capabilities, NetworkChange, NetworkChangeKind, NetworkChangeMonitor, NetworkHost,
    PlatformLease, PlatformResult, Route, SecretKey, SecretStore, SecretValue, SocketFactory,
    TokioSocketFactory, TunConfig, TunDevice, VpnPermissionStatus,
};
use meshvia_types::{ErrorCode, MeshError, PlatformKind};
use std::ffi::c_void;
use std::net::IpAddr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{
    CloseHandle, FreeLibrary, GetLastError, ERROR_NO_MORE_ITEMS, ERROR_OBJECT_ALREADY_EXISTS,
    ERROR_SUCCESS, FALSE, HANDLE, HMODULE, TRUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    CreateUnicastIpAddressEntry, GetNumberOfInterfaces, InitializeUnicastIpAddressEntry,
    MIB_UNICASTIPADDRESS_ROW,
};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, IN6_ADDR, IN6_ADDR_0, IN_ADDR, IN_ADDR_0, SOCKADDR_IN, SOCKADDR_IN6,
    SOCKADDR_IN6_0, SOCKADDR_INET,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE,
};

const WINTUN_SESSION_CAPACITY: u32 = 0x40_0000;
const MAX_PACKET: usize = 65_535;

type AdapterHandle = *mut c_void;
type SessionHandle = *mut c_void;
type CreateAdapterFn =
    unsafe extern "system" fn(*const u16, *const u16, *const GUID) -> AdapterHandle;
type OpenAdapterFn = unsafe extern "system" fn(*const u16) -> AdapterHandle;
type CloseAdapterFn = unsafe extern "system" fn(AdapterHandle);
type StartSessionFn = unsafe extern "system" fn(AdapterHandle, u32) -> SessionHandle;
type EndSessionFn = unsafe extern "system" fn(SessionHandle);
type ReceivePacketFn = unsafe extern "system" fn(SessionHandle, *mut u32) -> *mut u8;
type ReleaseReceivePacketFn = unsafe extern "system" fn(SessionHandle, *const u8);
type AllocateSendPacketFn = unsafe extern "system" fn(SessionHandle, u32) -> *mut u8;
type SendPacketFn = unsafe extern "system" fn(SessionHandle, *const u8);
type GetReadWaitEventFn = unsafe extern "system" fn(SessionHandle) -> HANDLE;
type GetAdapterLuidFn = unsafe extern "system" fn(AdapterHandle, *mut u64);

struct WintunApi {
    module: HMODULE,
    create_adapter: CreateAdapterFn,
    open_adapter: OpenAdapterFn,
    close_adapter: CloseAdapterFn,
    start_session: StartSessionFn,
    end_session: EndSessionFn,
    receive_packet: ReceivePacketFn,
    release_receive_packet: ReleaseReceivePacketFn,
    allocate_send_packet: AllocateSendPacketFn,
    send_packet: SendPacketFn,
    get_read_wait_event: GetReadWaitEventFn,
    get_adapter_luid: GetAdapterLuidFn,
}

// SAFETY: the module stays loaded for the process lifetime and every function
// pointer is immutable. Wintun explicitly supports one reader thread and
// concurrent writers on a session.
unsafe impl Send for WintunApi {}
unsafe impl Sync for WintunApi {}

impl Drop for WintunApi {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.module);
        }
    }
}

impl WintunApi {
    fn load() -> Result<Arc<Self>, MeshError> {
        static API: OnceLock<Result<Arc<WintunApi>, MeshError>> = OnceLock::new();
        API.get_or_init(Self::load_inner).clone()
    }

    fn load_inner() -> Result<Arc<WintunApi>, MeshError> {
        let path = std::env::var_os("MESHVIA_WINTUN_DLL")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|path| path.parent().map(|dir| dir.join("wintun.dll")))
            })
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::NativeHostUnavailable,
                    "wintun.dll path could not be resolved",
                )
            })?;
        if !path.is_file() {
            return Err(MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                format!("wintun.dll not found at {}", path.display()),
            ));
        }
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let module = unsafe { LoadLibraryW(wide.as_ptr()) };
        if module.is_null() {
            return Err(MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                format!("LoadLibraryW failed: {}", unsafe { GetLastError() }),
            ));
        }
        unsafe fn symbol<T: Copy>(module: HMODULE, name: &[u8]) -> Result<T, MeshError> {
            let proc = GetProcAddress(module, name.as_ptr()).ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::NativeHostUnavailable,
                    format!(
                        "wintun.dll is missing symbol {}",
                        String::from_utf8_lossy(&name[..name.len().saturating_sub(1)])
                    ),
                )
            })?;
            Ok(std::mem::transmute_copy(&proc))
        }
        let loaded = (|| -> Result<WintunApi, MeshError> {
            unsafe {
                Ok(WintunApi {
                    module,
                    create_adapter: symbol(module, b"WintunCreateAdapter\0")?,
                    open_adapter: symbol(module, b"WintunOpenAdapter\0")?,
                    close_adapter: symbol(module, b"WintunCloseAdapter\0")?,
                    start_session: symbol(module, b"WintunStartSession\0")?,
                    end_session: symbol(module, b"WintunEndSession\0")?,
                    receive_packet: symbol(module, b"WintunReceivePacket\0")?,
                    release_receive_packet: symbol(module, b"WintunReleaseReceivePacket\0")?,
                    allocate_send_packet: symbol(module, b"WintunAllocateSendPacket\0")?,
                    send_packet: symbol(module, b"WintunSendPacket\0")?,
                    get_read_wait_event: symbol(module, b"WintunGetReadWaitEvent\0")?,
                    get_adapter_luid: symbol(module, b"WintunGetAdapterLUID\0")?,
                })
            }
        })();
        match loaded {
            Ok(api) => Ok(Arc::new(api)),
            Err(error) => {
                unsafe { FreeLibrary(module) };
                Err(error)
            }
        }
    }
}

/// Windows Host backed by a Wintun adapter created by the privileged service.
pub struct WintunHost {
    adapter_name: Mutex<Option<String>>,
    on_link_routes: Mutex<Vec<Route>>,
}

impl WintunHost {
    pub fn new() -> Self {
        Self {
            adapter_name: Mutex::new(None),
            on_link_routes: Mutex::new(Vec::new()),
        }
    }

    pub fn available() -> bool {
        WintunApi::load().is_ok()
    }

    fn adapter_name(&self) -> Result<String, MeshError> {
        self.adapter_name
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .ok_or_else(|| MeshError::new(ErrorCode::NotRunning))
    }
}

impl Default for WintunHost {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for WintunHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WintunHost").finish_non_exhaustive()
    }
}

#[async_trait]
impl NetworkHost for WintunHost {
    fn platform(&self) -> PlatformKind {
        PlatformKind::Windows
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            tun: true,
            ipv4: true,
            ipv6: true,
            route_configuration: true,
            system_dns: true,
            // Windows Credential Manager is not wired in P0.
            secure_key_storage: false,
            network_change_events: true,
            // The service's underlay sockets are not created by the core yet.
            socket_protection: false,
        }
    }

    fn permission_status(&self) -> VpnPermissionStatus {
        VpnPermissionStatus::Authorized
    }

    async fn open_tun(&self, config: &TunConfig) -> PlatformResult<Box<dyn TunDevice>> {
        let api = WintunApi::load()?;
        let adapter_name = format!("MeshVia-{}", config.instance_id);
        let name: Vec<u16> = adapter_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let tunnel_type: Vec<u16> = "MeshVia\0".encode_utf16().collect();
        let mut adapter =
            unsafe { (api.create_adapter)(name.as_ptr(), tunnel_type.as_ptr(), std::ptr::null()) };
        if adapter.is_null() {
            // A previous service crash can leave the adapter behind. Reopen the
            // named adapter instead of failing permanently; addresses/routes are
            // reapplied idempotently below.
            let create_error = unsafe { GetLastError() };
            adapter = unsafe { (api.open_adapter)(name.as_ptr()) };
            if adapter.is_null() {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!(
                        "WintunCreateAdapter failed ({create_error}) and WintunOpenAdapter failed ({})",
                        unsafe { GetLastError() }
                    ),
                ));
            }
        }
        let session = unsafe { (api.start_session)(adapter, WINTUN_SESSION_CAPACITY) };
        if session.is_null() {
            unsafe { (api.close_adapter)(adapter) };
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("WintunStartSession failed: {}", unsafe { GetLastError() }),
            ));
        }
        let read_event = unsafe { (api.get_read_wait_event)(session) };
        if read_event.is_null() {
            unsafe {
                (api.end_session)(session);
                (api.close_adapter)(adapter);
            }
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                "WintunGetReadWaitEvent returned null",
            ));
        }
        let stop_event = unsafe { CreateEventW(std::ptr::null(), TRUE, FALSE, std::ptr::null()) };
        if stop_event.is_null() {
            unsafe {
                (api.end_session)(session);
                (api.close_adapter)(adapter);
            }
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                "CreateEventW failed",
            ));
        }

        let (sender, receiver) = mpsc::channel(256);
        let context = Arc::new(SessionContext {
            api: api.clone(),
            session,
        });
        let reader = {
            let context = context.clone();
            let handles = SendHandles {
                read_event: SendHandle(read_event),
                stop_event: SendHandle(stop_event),
            };
            std::thread::Builder::new()
                .name("meshvia-wintun-read".into())
                .spawn(move || reader_loop(context, handles, sender))
                .map_err(|error| {
                    MeshError::with_context(ErrorCode::TunOpenFailed, error.to_string())
                })?
        };

        let configure_api = api.clone();
        let mut tun = WintunTun {
            api,
            adapter,
            session,
            stop_event,
            read_event,
            reader: Some(reader),
            receiver,
            mtu: usize::from(config.mtu),
            closed: false,
        };
        if let Err(error) = configure_interface(&configure_api, adapter, &adapter_name, config) {
            tun.close_blocking();
            return Err(error);
        }
        *self
            .adapter_name
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(adapter_name);
        *self
            .on_link_routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            config.addresses.iter().filter_map(on_link_route).collect();
        Ok(Box::new(tun))
    }

    async fn apply_routes(&self, routes: &[Route]) -> PlatformResult<Box<dyn PlatformLease>> {
        let name = self.adapter_name()?;
        let on_link = self
            .on_link_routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let mut added: Vec<Vec<String>> = Vec::new();
        let mut deletes: Vec<Vec<String>> = Vec::new();
        for route in routes {
            // Windows creates an on-link route for every assigned interface
            // prefix. Re-adding it fails with an unclear netsh error and the OS
            // already removes it with the adapter.
            if on_link
                .iter()
                .any(|existing| route_matches(existing, route))
            {
                continue;
            }
            let family = if route.destination.is_ipv4() {
                "ipv4"
            } else {
                "ipv6"
            };
            let destination = format!("{}/{}", route.destination, route.prefix_len);
            let add = vec![
                "interface".into(),
                family.into(),
                "add".into(),
                "route".into(),
                destination.clone(),
                name.clone(),
                "store=active".into(),
            ];
            if let Err(error) = run_netsh(&add) {
                for args in added.iter().rev() {
                    let _ = run_netsh(args);
                }
                return Err(error);
            }
            added.push(add);
            deletes.push(vec![
                "interface".into(),
                family.into(),
                "delete".into(),
                "route".into(),
                destination.clone(),
                name.clone(),
                "store=active".into(),
            ]);
        }
        Ok(Box::new(NetshLease { commands: deletes }))
    }

    async fn apply_dns(&self, servers: &[IpAddr]) -> PlatformResult<Box<dyn PlatformLease>> {
        let name = self.adapter_name()?;
        let mut revert = Vec::new();
        for (index, server) in servers.iter().enumerate() {
            let family = if server.is_ipv4() { "ipv4" } else { "ipv6" };
            let args = if index == 0 {
                vec![
                    "interface".into(),
                    family.into(),
                    "set".into(),
                    "dnsservers".into(),
                    format!("name={name}"),
                    "source=static".into(),
                    format!("address={server}"),
                    "register=primary".into(),
                ]
            } else {
                vec![
                    "interface".into(),
                    family.into(),
                    "add".into(),
                    "dnsservers".into(),
                    format!("name={name}"),
                    format!("address={server}"),
                    format!("index={}", index + 1),
                ]
            };
            run_netsh(&args)?;
            if !revert
                .iter()
                .any(|existing: &Vec<String>| existing[1] == family)
            {
                revert.push(vec![
                    "interface".into(),
                    family.into(),
                    "set".into(),
                    "dnsservers".into(),
                    format!("name={name}"),
                    "source=dhcp".into(),
                ]);
            }
        }
        Ok(Box::new(NetshLease { commands: revert }))
    }

    fn network_changes(&self) -> Option<Box<dyn NetworkChangeMonitor>> {
        Some(Box::new(PollingMonitor::new()))
    }

    fn sockets(&self) -> Arc<dyn SocketFactory> {
        Arc::new(TokioSocketFactory::new(None))
    }

    fn secrets(&self) -> Arc<dyn SecretStore> {
        Arc::new(UnsupportedSecrets)
    }
}

struct SessionContext {
    api: Arc<WintunApi>,
    session: SessionHandle,
}

unsafe impl Send for SessionContext {}
unsafe impl Sync for SessionContext {}

struct SendHandle(HANDLE);
unsafe impl Send for SendHandle {}

struct SendHandles {
    read_event: SendHandle,
    stop_event: SendHandle,
}

unsafe impl Send for SendHandles {}

fn reader_loop(context: Arc<SessionContext>, handles: SendHandles, sender: mpsc::Sender<Vec<u8>>) {
    let handles = [handles.read_event.0, handles.stop_event.0];
    loop {
        let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), FALSE, INFINITE) };
        if wait == WAIT_OBJECT_0 + 1 {
            return;
        }
        if wait != WAIT_OBJECT_0 {
            return;
        }
        let mut size = 0u32;
        let packet = unsafe { (context.api.receive_packet)(context.session, &mut size) };
        if packet.is_null() {
            if unsafe { GetLastError() } == ERROR_NO_MORE_ITEMS {
                continue;
            }
            return;
        }
        let bytes = unsafe { std::slice::from_raw_parts(packet, size as usize).to_vec() };
        unsafe { (context.api.release_receive_packet)(context.session, packet) };
        if sender.blocking_send(bytes).is_err() {
            return;
        }
    }
}

struct WintunTun {
    api: Arc<WintunApi>,
    adapter: AdapterHandle,
    session: SessionHandle,
    stop_event: HANDLE,
    read_event: HANDLE,
    reader: Option<std::thread::JoinHandle<()>>,
    receiver: mpsc::Receiver<Vec<u8>>,
    mtu: usize,
    closed: bool,
}

unsafe impl Send for WintunTun {}

impl std::fmt::Debug for WintunTun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WintunTun")
            .field("mtu", &self.mtu)
            .field("closed", &self.closed)
            .finish()
    }
}

impl WintunTun {
    fn close_blocking(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        unsafe {
            SetEvent(self.stop_event);
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        unsafe {
            (self.api.end_session)(self.session);
            (self.api.close_adapter)(self.adapter);
            CloseHandle(self.stop_event);
            CloseHandle(self.read_event);
        }
    }
}

impl Drop for WintunTun {
    fn drop(&mut self) {
        self.close_blocking();
    }
}

#[async_trait]
impl TunDevice for WintunTun {
    fn mtu(&self) -> usize {
        self.mtu
    }

    async fn read_packet(&mut self, buffer: &mut [u8]) -> PlatformResult<usize> {
        if self.closed {
            return Err(MeshError::new(ErrorCode::PlatformClosed));
        }
        let packet = self
            .receiver
            .recv()
            .await
            .ok_or_else(|| MeshError::new(ErrorCode::PlatformClosed))?;
        if packet.len() > buffer.len() {
            return Err(MeshError::new(ErrorCode::PacketTooLong));
        }
        buffer[..packet.len()].copy_from_slice(&packet);
        Ok(packet.len())
    }

    async fn write_packet(&mut self, packet: &[u8]) -> PlatformResult<()> {
        if self.closed {
            return Err(MeshError::new(ErrorCode::PlatformClosed));
        }
        if packet.is_empty() || packet.len() > self.mtu || packet.len() > MAX_PACKET {
            return Err(MeshError::new(ErrorCode::PacketTooLong));
        }
        let size =
            u32::try_from(packet.len()).map_err(|_| MeshError::new(ErrorCode::PacketTooLong))?;
        let target = unsafe { (self.api.allocate_send_packet)(self.session, size) };
        if target.is_null() {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                "WintunAllocateSendPacket failed",
            ));
        }
        unsafe {
            std::ptr::copy_nonoverlapping(packet.as_ptr(), target, packet.len());
            (self.api.send_packet)(self.session, target);
        }
        Ok(())
    }

    async fn close(&mut self) -> PlatformResult<()> {
        self.close_blocking();
        Ok(())
    }
}

struct NetshLease {
    commands: Vec<Vec<String>>,
}

impl std::fmt::Debug for NetshLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NetshLease")
    }
}

#[async_trait]
impl PlatformLease for NetshLease {
    async fn revert(self: Box<Self>) -> PlatformResult<()> {
        for command in self.commands {
            run_netsh(&command)?;
        }
        Ok(())
    }
}

struct PollingMonitor {
    interval: tokio::time::Interval,
    last_count: u32,
}

impl PollingMonitor {
    fn new() -> Self {
        let mut count = 0u32;
        let _ = unsafe { GetNumberOfInterfaces(&mut count) };
        Self {
            interval: tokio::time::interval(Duration::from_secs(2)),
            last_count: count,
        }
    }
}

impl std::fmt::Debug for PollingMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PollingMonitor")
    }
}

#[async_trait]
impl NetworkChangeMonitor for PollingMonitor {
    async fn next_change(&mut self) -> PlatformResult<NetworkChange> {
        loop {
            self.interval.tick().await;
            let mut count = 0u32;
            let status = unsafe { GetNumberOfInterfaces(&mut count) };
            if status != 0 {
                return Err(MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("GetNumberOfInterfaces failed: {status}"),
                ));
            }
            if count != self.last_count {
                let kind = if count > self.last_count {
                    NetworkChangeKind::InterfaceAdded
                } else {
                    NetworkChangeKind::InterfaceRemoved
                };
                self.last_count = count;
                return Ok(NetworkChange {
                    kind,
                    interface_count: usize::try_from(count).unwrap_or(usize::MAX),
                });
            }
        }
    }
}

struct UnsupportedSecrets;

impl std::fmt::Debug for UnsupportedSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnsupportedSecrets")
    }
}

#[async_trait]
impl SecretStore for UnsupportedSecrets {
    async fn get(&self, _key: &SecretKey) -> PlatformResult<Option<SecretValue>> {
        Err(MeshError::new(ErrorCode::SecureStorageUnsupported))
    }

    async fn set(&self, _key: &SecretKey, _value: SecretValue) -> PlatformResult<()> {
        Err(MeshError::new(ErrorCode::SecureStorageUnsupported))
    }

    async fn delete(&self, _key: &SecretKey) -> PlatformResult<bool> {
        Err(MeshError::new(ErrorCode::SecureStorageUnsupported))
    }
}

fn on_link_route(address: &meshvia_platform::TunAddress) -> Option<Route> {
    match address.address {
        IpAddr::V4(v4) => {
            let prefix = address.prefix_len.min(32);
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - u32::from(prefix))
            };
            let network = u32::from(v4) & mask;
            Some(Route {
                destination: IpAddr::V4(network.into()),
                prefix_len: prefix,
            })
        }
        IpAddr::V6(v6) => {
            let prefix = address.prefix_len.min(128);
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - u32::from(prefix))
            };
            let network = u128::from(v6) & mask;
            Some(Route {
                destination: IpAddr::V6(network.into()),
                prefix_len: prefix,
            })
        }
    }
}

fn route_matches(existing: &Route, candidate: &Route) -> bool {
    match (existing.destination, candidate.destination) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let prefix = existing.prefix_len.min(32);
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - u32::from(prefix))
            };
            existing.prefix_len == candidate.prefix_len
                && (u32::from(a) & mask) == (u32::from(b) & mask)
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let prefix = existing.prefix_len.min(128);
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - u32::from(prefix))
            };
            existing.prefix_len == candidate.prefix_len
                && (u128::from(a) & mask) == (u128::from(b) & mask)
        }
        _ => false,
    }
}

fn configure_interface(
    api: &WintunApi,
    adapter: AdapterHandle,
    name: &str,
    config: &TunConfig,
) -> PlatformResult<()> {
    // Wintun adapters can be created in a down state; explicitly enable this
    // adapter (never another interface) before applying addresses.
    run_netsh(&[
        "interface".into(),
        "set".into(),
        "interface".into(),
        format!("name={name}"),
        "admin=enable".into(),
    ])?;
    assign_unicast_addresses(api, adapter, config)?;
    for family in ["ipv4", "ipv6"] {
        run_netsh(&[
            "interface".into(),
            family.into(),
            "set".into(),
            "subinterface".into(),
            format!("interface={name}"),
            format!("mtu={}", config.mtu),
            "store=active".into(),
        ])?;
    }
    Ok(())
}

/// Configure addresses through the IP Helper API. `netsh ... set address`
/// exits 0 on a Wintun adapter without creating the address, so the OS stack
/// never owns the virtual IP and cannot answer ICMP.
fn assign_unicast_addresses(
    api: &WintunApi,
    adapter: AdapterHandle,
    config: &TunConfig,
) -> PlatformResult<()> {
    let mut luid = 0u64;
    unsafe { (api.get_adapter_luid)(adapter, &mut luid) };
    if luid == 0 {
        return Err(MeshError::with_context(
            ErrorCode::TunOpenFailed,
            "WintunGetAdapterLUID returned zero",
        ));
    }
    for address in &config.addresses {
        let mut row = MIB_UNICASTIPADDRESS_ROW::default();
        unsafe { InitializeUnicastIpAddressEntry(&mut row) };
        row.InterfaceLuid.Value = luid;
        row.InterfaceIndex = 0;
        row.PrefixOrigin = windows_sys::Win32::Networking::WinSock::IpPrefixOriginManual;
        row.SuffixOrigin = windows_sys::Win32::Networking::WinSock::IpSuffixOriginManual;
        row.ValidLifetime = u32::MAX;
        row.PreferredLifetime = u32::MAX;
        row.OnLinkPrefixLength = address.prefix_len;
        row.SkipAsSource = false;
        row.DadState = windows_sys::Win32::Networking::WinSock::IpDadStatePreferred;
        row.Address = match address.address {
            IpAddr::V4(v4) => {
                let octets = v4.octets();
                SOCKADDR_INET {
                    Ipv4: SOCKADDR_IN {
                        sin_family: AF_INET,
                        sin_port: 0,
                        sin_addr: IN_ADDR {
                            S_un: IN_ADDR_0 {
                                S_addr: u32::from_ne_bytes(octets),
                            },
                        },
                        sin_zero: [0; 8],
                    },
                }
            }
            IpAddr::V6(v6) => SOCKADDR_INET {
                Ipv6: SOCKADDR_IN6 {
                    sin6_family: AF_INET6,
                    sin6_port: 0,
                    sin6_flowinfo: 0,
                    sin6_addr: IN6_ADDR {
                        u: IN6_ADDR_0 { Byte: v6.octets() },
                    },
                    Anonymous: SOCKADDR_IN6_0 { sin6_scope_id: 0 },
                },
            },
        };
        let status = unsafe { CreateUnicastIpAddressEntry(&row) };
        if status != ERROR_SUCCESS && status != ERROR_OBJECT_ALREADY_EXISTS {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!(
                    "CreateUnicastIpAddressEntry({}) failed: {status}",
                    address.address
                ),
            ));
        }
    }
    Ok(())
}

fn run_netsh(args: &[String]) -> PlatformResult<()> {
    let output = Command::new(r"C:\Windows\System32\netsh.exe")
        .args(args)
        .output()
        .map_err(|error| MeshError::with_context(ErrorCode::PlatformIo, error.to_string()))?;
    if !output.status.success() {
        return Err(MeshError::with_context(
            ErrorCode::PlatformIo,
            format!(
                "netsh {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn address(address: IpAddr, prefix_len: u8) -> meshvia_platform::TunAddress {
        meshvia_platform::TunAddress {
            address,
            prefix_len,
        }
    }

    #[test]
    fn interface_prefixes_become_on_link_routes() {
        let v4 = on_link_route(&address(IpAddr::V4(Ipv4Addr::new(10, 88, 0, 1)), 24))
            .expect("IPv4 on-link route");
        assert_eq!(v4.destination, IpAddr::V4(Ipv4Addr::new(10, 88, 0, 0)));
        assert_eq!(v4.prefix_len, 24);

        let v6 =
            on_link_route(&address("fd88::1".parse().unwrap(), 64)).expect("IPv6 on-link route");
        assert_eq!(v6.destination, IpAddr::V6("fd88::".parse().unwrap()));
        assert_eq!(v6.prefix_len, 64);
    }

    #[test]
    fn duplicate_on_link_routes_are_matched_by_family_and_prefix() {
        let existing = Route {
            destination: IpAddr::V4(Ipv4Addr::new(10, 88, 0, 0)),
            prefix_len: 24,
        };
        assert!(route_matches(
            &existing,
            &Route {
                destination: IpAddr::V4(Ipv4Addr::new(10, 88, 0, 99)),
                prefix_len: 24,
            }
        ));
        assert!(!route_matches(
            &existing,
            &Route {
                destination: IpAddr::V4(Ipv4Addr::new(10, 88, 0, 0)),
                prefix_len: 25,
            }
        ));
        assert!(!route_matches(
            &existing,
            &Route {
                destination: IpAddr::V6("fd88::".parse().unwrap()),
                prefix_len: 64,
            }
        ));
    }

    #[test]
    fn ipv6_address_masks_do_not_overflow() {
        let route =
            on_link_route(&address("2001:db8::1".parse().unwrap(), 128)).expect("host route");
        assert_eq!(
            route.destination,
            IpAddr::V6("2001:db8::1".parse::<Ipv6Addr>().unwrap())
        );
        let route =
            on_link_route(&address("2001:db8::1".parse().unwrap(), 0)).expect("default route");
        assert_eq!(route.prefix_len, 0);
    }
}
