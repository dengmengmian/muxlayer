//! C ABI for native hosts (Apple Network Extension, Android via JNI wrapper).
//!
//! All unsafe pointer handling is confined to this crate and documented in
//! `include/meshvia_ffi.h`. The safe `Engine` API below is also used by the JNI
//! wrapper, so Android and Apple share one lifecycle implementation.

use meshvia_core::{MeshRuntime, RuntimeSnapshot};
use meshvia_platform::{Capabilities, TunnelSettingsLease, VpnPermissionStatus};
use meshvia_types::{
    ErrorCode, IpFamily, MeshError, NetworkChangeKind, PlatformKind, RuntimeEvent,
    RuntimeEventKind, SelfTestReport, VersionSet, CONTROL_PROTOCOL_VERSION, VERSIONS,
};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio::sync::{broadcast, mpsc};

mod config;

pub use config::EngineConfig;

pub const FFI_ABI_VERSION: u32 = 1;
pub const MAX_CONFIG_BYTES: usize = 64 * 1024;
pub const MAX_PACKET_BYTES: usize = 65_535;
pub const MAX_JSON_BYTES: usize = 16 * 1024;
const OUTBOUND_QUEUE_PACKETS: usize = 256;
const INBOUND_QUEUE_PACKETS: usize = 256;

// Return codes for the C ABI. Error detail is available as JSON through
// meshvia_engine_last_error().
pub const FFI_OK: i32 = 0;
pub const FFI_ERR_NULL: i32 = -1;
pub const FFI_ERR_BUFFER: i32 = -2;
pub const FFI_ERR_STATE: i32 = -3;
pub const FFI_ERR_BACKPRESSURE: i32 = -4;
pub const FFI_ERR_CLOSED: i32 = -5;
pub const FFI_ERR_INTERNAL: i32 = -6;
pub const FFI_ERR_INVALID: i32 = -7;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn platform() -> PlatformKind {
    #[cfg(target_os = "macos")]
    {
        PlatformKind::MacOs
    }
    #[cfg(target_os = "ios")]
    {
        PlatformKind::Ios
    }
    #[cfg(target_os = "android")]
    {
        PlatformKind::Android
    }
    #[cfg(target_os = "windows")]
    {
        PlatformKind::Windows
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        target_os = "windows"
    )))]
    {
        PlatformKind::Unknown
    }
}

fn ffi_capabilities(socket_protection: bool) -> Capabilities {
    Capabilities {
        tun: true,
        ipv4: true,
        ipv6: true,
        // Routes/DNS are installed by the host as part of tunnel network
        // settings before the engine starts. The OS removes them with the tunnel.
        route_configuration: true,
        system_dns: true,
        // P0 has no persistent device identity container wired yet.
        secure_key_storage: false,
        network_change_events: true,
        // Android registers a VpnService.protect callback before P1 opens
        // underlay sockets. Until then the capability is false.
        socket_protection,
    }
}

#[derive(Debug, Default)]
struct SecretUnsupported;

#[async_trait::async_trait]
impl meshvia_platform::SecretStore for SecretUnsupported {
    async fn get(
        &self,
        _key: &meshvia_platform::SecretKey,
    ) -> meshvia_platform::PlatformResult<Option<meshvia_platform::SecretValue>> {
        Err(MeshError::new(ErrorCode::SecureStorageUnsupported))
    }

    async fn set(
        &self,
        _key: &meshvia_platform::SecretKey,
        _value: meshvia_platform::SecretValue,
    ) -> meshvia_platform::PlatformResult<()> {
        Err(MeshError::new(ErrorCode::SecureStorageUnsupported))
    }

    async fn delete(
        &self,
        _key: &meshvia_platform::SecretKey,
    ) -> meshvia_platform::PlatformResult<bool> {
        Err(MeshError::new(ErrorCode::SecureStorageUnsupported))
    }
}

#[derive(Debug)]
enum Drain {
    Empty,
    Packet(usize),
    TooSmall,
}

struct SharedHost {
    inbound: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    outbound: Mutex<VecDeque<Vec<u8>>>,
    network_tx: broadcast::Sender<meshvia_platform::NetworkChange>,
    socket_protector: Mutex<Option<Arc<dyn meshvia_platform::SocketProtector>>>,
    closed: AtomicBool,
}

#[derive(Clone)]
struct FfiHost {
    shared: Arc<SharedHost>,
}

impl std::fmt::Debug for FfiHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FfiHost")
    }
}

impl FfiHost {
    fn new() -> Self {
        let (network_tx, _) = broadcast::channel(64);
        Self {
            shared: Arc::new(SharedHost {
                inbound: Mutex::new(None),
                outbound: Mutex::new(VecDeque::new()),
                network_tx,
                socket_protector: Mutex::new(None),
                closed: AtomicBool::new(false),
            }),
        }
    }

    fn push_inbound(&self, packet: Vec<u8>) -> Result<(), MeshError> {
        let sender = lock(&self.shared.inbound).clone();
        let Some(sender) = sender else {
            return Err(MeshError::new(ErrorCode::NotRunning));
        };
        match sender.try_send(packet) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => Err(MeshError::new(ErrorCode::Backpressure)),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                Err(MeshError::new(ErrorCode::PlatformClosed))
            }
        }
    }

    fn drain_outbound(&self, buffer: &mut [u8]) -> Drain {
        let mut outbound = lock(&self.shared.outbound);
        let Some(packet) = outbound.front() else {
            return Drain::Empty;
        };
        if packet.len() > buffer.len() {
            return Drain::TooSmall;
        }
        let len = packet.len();
        buffer[..len].copy_from_slice(packet);
        outbound.pop_front();
        Drain::Packet(len)
    }

    fn set_socket_protector(&self, protector: Arc<dyn meshvia_platform::SocketProtector>) {
        *lock(&self.shared.socket_protector) = Some(protector);
    }

    fn push_network_change(&self, kind: NetworkChangeKind, interface_count: usize) -> bool {
        self.shared
            .network_tx
            .send(meshvia_platform::NetworkChange {
                kind,
                interface_count,
            })
            .is_ok()
    }
}

#[async_trait::async_trait]
impl meshvia_platform::NetworkHost for FfiHost {
    fn platform(&self) -> PlatformKind {
        platform()
    }

    fn capabilities(&self) -> Capabilities {
        ffi_capabilities(lock(&self.shared.socket_protector).is_some())
    }

    fn permission_status(&self) -> VpnPermissionStatus {
        // The OS has already launched this extension/service after explicit
        // user authorization. The provider itself cannot grant more privilege.
        VpnPermissionStatus::Authorized
    }

    async fn open_tun(
        &self,
        config: &meshvia_platform::TunConfig,
    ) -> meshvia_platform::PlatformResult<Box<dyn meshvia_platform::TunDevice>> {
        let (sender, receiver) = mpsc::channel(INBOUND_QUEUE_PACKETS);
        *lock(&self.shared.inbound) = Some(sender);
        lock(&self.shared.outbound).clear();
        self.shared.closed.store(false, Ordering::SeqCst);
        Ok(Box::new(ChannelTun {
            shared: self.shared.clone(),
            receiver,
            mtu: usize::from(config.mtu),
            closed: false,
        }))
    }

    async fn apply_routes(
        &self,
        _routes: &[meshvia_platform::Route],
    ) -> meshvia_platform::PlatformResult<Box<dyn meshvia_platform::PlatformLease>> {
        Ok(Box::new(TunnelSettingsLease))
    }

    async fn apply_dns(
        &self,
        _servers: &[std::net::IpAddr],
    ) -> meshvia_platform::PlatformResult<Box<dyn meshvia_platform::PlatformLease>> {
        Ok(Box::new(TunnelSettingsLease))
    }

    fn network_changes(&self) -> Option<Box<dyn meshvia_platform::NetworkChangeMonitor>> {
        Some(Box::new(ChannelNetworkMonitor {
            receiver: self.shared.network_tx.subscribe(),
        }))
    }

    fn sockets(&self) -> Arc<dyn meshvia_platform::SocketFactory> {
        let protector = lock(&self.shared.socket_protector).clone();
        Arc::new(meshvia_platform::TokioSocketFactory::new(protector))
    }

    fn secrets(&self) -> Arc<dyn meshvia_platform::SecretStore> {
        Arc::new(SecretUnsupported)
    }
}

struct ChannelTun {
    shared: Arc<SharedHost>,
    receiver: mpsc::Receiver<Vec<u8>>,
    mtu: usize,
    closed: bool,
}

impl std::fmt::Debug for ChannelTun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelTun")
            .field("mtu", &self.mtu)
            .field("closed", &self.closed)
            .finish()
    }
}

#[async_trait::async_trait]
impl meshvia_platform::TunDevice for ChannelTun {
    fn mtu(&self) -> usize {
        self.mtu
    }

    async fn read_packet(&mut self, buffer: &mut [u8]) -> meshvia_platform::PlatformResult<usize> {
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

    async fn write_packet(&mut self, packet: &[u8]) -> meshvia_platform::PlatformResult<()> {
        if self.closed {
            return Err(MeshError::new(ErrorCode::PlatformClosed));
        }
        if packet.len() > self.mtu || packet.len() > MAX_PACKET_BYTES {
            return Err(MeshError::new(ErrorCode::PacketTooLong));
        }
        let mut outbound = lock(&self.shared.outbound);
        if outbound.len() >= OUTBOUND_QUEUE_PACKETS {
            return Err(MeshError::new(ErrorCode::Backpressure));
        }
        outbound.push_back(packet.to_vec());
        Ok(())
    }

    async fn close(&mut self) -> meshvia_platform::PlatformResult<()> {
        if !self.closed {
            self.closed = true;
            self.shared.closed.store(true, Ordering::SeqCst);
            lock(&self.shared.inbound).take();
        }
        Ok(())
    }
}

struct ChannelNetworkMonitor {
    receiver: broadcast::Receiver<meshvia_platform::NetworkChange>,
}

impl std::fmt::Debug for ChannelNetworkMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChannelNetworkMonitor")
    }
}

#[async_trait::async_trait]
impl meshvia_platform::NetworkChangeMonitor for ChannelNetworkMonitor {
    async fn next_change(
        &mut self,
    ) -> meshvia_platform::PlatformResult<meshvia_platform::NetworkChange> {
        loop {
            match self.receiver.recv().await {
                Ok(change) => return Ok(change),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => {
                    return Err(MeshError::new(ErrorCode::PlatformClosed));
                }
            }
        }
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct EngineInfo {
    pub abi_version: u32,
    pub platform: PlatformKind,
    pub versions: VersionSet,
    pub capabilities: Capabilities,
    pub permission: VpnPermissionStatus,
}

pub fn engine_info() -> EngineInfo {
    EngineInfo {
        abi_version: FFI_ABI_VERSION,
        platform: platform(),
        versions: VERSIONS,
        capabilities: ffi_capabilities(false),
        permission: VpnPermissionStatus::Authorized,
    }
}

/// Safe engine wrapper used by the C ABI and the JNI bridge.
pub struct Engine {
    runtime: Option<Runtime>,
    instance: Arc<MeshRuntime>,
    host: Arc<FfiHost>,
    events: Mutex<broadcast::Receiver<RuntimeEvent>>,
    last_error: Mutex<Option<MeshError>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("instance_id", &self.instance.instance_id())
            .field("state", &self.instance.state())
            .finish()
    }
}

impl Engine {
    pub fn new(config_json: &[u8]) -> Result<Self, MeshError> {
        if config_json.len() > MAX_CONFIG_BYTES {
            return Err(MeshError::new(ErrorCode::InvalidConfiguration));
        }
        let config: EngineConfig = serde_json::from_slice(config_json).map_err(|error| {
            MeshError::with_context(ErrorCode::InvalidConfiguration, error.to_string())
        })?;
        let instance_config = config.into_instance_config()?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("meshvia-core")
            .enable_all()
            .build()
            .map_err(|error| {
                MeshError::with_context(ErrorCode::InternalError, error.to_string())
            })?;
        let instance = Arc::new(MeshRuntime::new(instance_config)?);
        let events = instance.subscribe();
        Ok(Self {
            runtime: Some(runtime),
            instance,
            host: Arc::new(FfiHost::new()),
            events: Mutex::new(events),
            last_error: Mutex::new(None),
        })
    }

    fn runtime(&self) -> &Runtime {
        self.runtime
            .as_ref()
            .expect("engine runtime is present until Drop")
    }

    pub fn start(&self) -> Result<u64, MeshError> {
        let result = self
            .runtime()
            .block_on(self.instance.start(self.host.clone()));
        self.record(&result);
        result
    }

    pub fn stop(&self) -> Result<(), MeshError> {
        let result = self.runtime().block_on(self.instance.stop());
        self.record(&result);
        result
    }

    pub fn snapshot(&self) -> RuntimeSnapshot {
        self.instance.snapshot()
    }

    pub fn push_inbound(&self, packet: &[u8]) -> Result<(), MeshError> {
        if packet.is_empty() || packet.len() > MAX_PACKET_BYTES {
            return Err(MeshError::new(ErrorCode::InvalidLength));
        }
        self.host.push_inbound(packet.to_vec())
    }

    /// Copies the oldest outbound packet into `buffer`. `Ok(None)` means empty.
    pub fn drain_outbound(&self, buffer: &mut [u8]) -> Result<Option<usize>, MeshError> {
        match self.host.drain_outbound(buffer) {
            Drain::Empty => Ok(None),
            Drain::Packet(len) => Ok(Some(len)),
            Drain::TooSmall => Err(MeshError::with_context(
                ErrorCode::PacketTooLong,
                "caller buffer is smaller than the queued packet",
            )),
        }
    }

    pub fn next_event(&self) -> Result<Option<RuntimeEvent>, MeshError> {
        let mut receiver = lock(&self.events);
        match receiver.try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(broadcast::error::TryRecvError::Empty) => Ok(None),
            Err(broadcast::error::TryRecvError::Closed) => Ok(None),
            Err(broadcast::error::TryRecvError::Lagged(dropped)) => {
                let snapshot = self.instance.snapshot();
                Ok(Some(RuntimeEvent {
                    protocol: CONTROL_PROTOCOL_VERSION,
                    instance_id: snapshot.instance_id,
                    generation: snapshot.generation,
                    sequence: snapshot.event_sequence.saturating_add(1),
                    kind: RuntimeEventKind::HostWarning {
                        error: MeshError::with_context(
                            ErrorCode::PlatformClosed,
                            format!(
                                "event receiver lagged by {dropped} events; snapshot is authoritative"
                            ),
                        ),
                    },
                }))
            }
        }
    }

    pub fn run_selftest(
        &self,
        family: IpFamily,
        timeout: Duration,
    ) -> Result<SelfTestReport, MeshError> {
        let result = self
            .runtime()
            .block_on(self.instance.run_self_test_with_timeout(family, timeout));
        self.record(&result);
        result
    }

    pub fn set_socket_protector(&self, protector: Arc<dyn meshvia_platform::SocketProtector>) {
        self.host.set_socket_protector(protector);
    }

    pub fn push_network_change(
        &self,
        kind: NetworkChangeKind,
        interface_count: usize,
    ) -> Result<(), MeshError> {
        if self.host.push_network_change(kind, interface_count) {
            Ok(())
        } else {
            Err(MeshError::new(ErrorCode::NotRunning))
        }
    }

    pub fn last_error(&self) -> Option<MeshError> {
        lock(&self.last_error).clone()
    }

    fn record<T>(&self, result: &Result<T, MeshError>) {
        let mut slot = lock(&self.last_error);
        match result {
            Ok(_) => *slot = None,
            Err(error) => *slot = Some(error.clone()),
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let Some(runtime) = self.runtime.take() else {
            return;
        };
        runtime.block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(5), self.instance.stop()).await;
        });
        runtime.shutdown_timeout(Duration::from_secs(2));
    }
}

// ---------------------------------------------------------------------------
// C ABI
// ---------------------------------------------------------------------------

fn write_json<T: serde::Serialize>(buffer: *mut u8, capacity: usize, value: &T) -> i32 {
    if buffer.is_null() || capacity == 0 {
        return FFI_ERR_BUFFER;
    }
    let bytes = match serde_json::to_vec(value) {
        Ok(bytes) => bytes,
        Err(_) => return FFI_ERR_INTERNAL,
    };
    if bytes.len() > capacity {
        return FFI_ERR_BUFFER;
    }
    // SAFETY: the caller guarantees `buffer` is writable for `capacity` bytes.
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, bytes.len());
    }
    i32::try_from(bytes.len()).unwrap_or(FFI_ERR_BUFFER)
}

unsafe fn engine_ref<'a>(engine: *mut Engine) -> Option<&'a Engine> {
    // SAFETY: the caller must pass a live pointer returned by meshvia_engine_new
    // that has not been freed and is not being freed concurrently.
    engine.as_ref()
}

fn ffi_error_code(error: &MeshError) -> i32 {
    match error.code {
        ErrorCode::Backpressure => FFI_ERR_BACKPRESSURE,
        ErrorCode::NotRunning
        | ErrorCode::AlreadyRunning
        | ErrorCode::StartTimeout
        | ErrorCode::StopTimeout
        | ErrorCode::PermissionDenied
        | ErrorCode::PermissionNotDetermined => FFI_ERR_STATE,
        ErrorCode::PlatformClosed => FFI_ERR_CLOSED,
        ErrorCode::InvalidConfiguration
        | ErrorCode::InvalidInstanceId
        | ErrorCode::InvalidNetworkId
        | ErrorCode::InvalidDeviceId
        | ErrorCode::InvalidLength
        | ErrorCode::PacketTooLong
        | ErrorCode::InvalidFrame => FFI_ERR_INVALID,
        _ => FFI_ERR_INTERNAL,
    }
}

fn guard(function: impl FnOnce() -> i32) -> i32 {
    catch_unwind(AssertUnwindSafe(function)).unwrap_or(FFI_ERR_INTERNAL)
}

#[no_mangle]
pub extern "C" fn meshvia_ffi_abi_version() -> u32 {
    FFI_ABI_VERSION
}

#[no_mangle]
pub extern "C" fn meshvia_engine_info(buffer: *mut u8, capacity: usize) -> i32 {
    guard(|| write_json(buffer, capacity, &engine_info()))
}

/// # Safety
/// `config` must point to `config_len` readable bytes. `error_buffer` may be null.
#[no_mangle]
pub unsafe extern "C" fn meshvia_engine_new(
    config: *const u8,
    config_len: usize,
    error_buffer: *mut u8,
    error_capacity: usize,
) -> *mut Engine {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if config.is_null() || config_len == 0 || config_len > MAX_CONFIG_BYTES {
            return Err(MeshError::new(ErrorCode::InvalidConfiguration));
        }
        // SAFETY: validated non-null and bounded above.
        let bytes = unsafe { std::slice::from_raw_parts(config, config_len) };
        Engine::new(bytes).map(Box::new)
    }));
    match result {
        Ok(Ok(engine)) => Box::into_raw(engine),
        Ok(Err(error)) => {
            let _ = write_json(error_buffer, error_capacity, &error);
            ptr::null_mut()
        }
        Err(_) => {
            let error = MeshError::new(ErrorCode::PanicIsolated);
            let _ = write_json(error_buffer, error_capacity, &error);
            ptr::null_mut()
        }
    }
}

/// # Safety
/// `engine` must be null or a live pointer from `meshvia_engine_new` that is no
/// longer used by any other thread.
#[no_mangle]
pub unsafe extern "C" fn meshvia_engine_free(engine: *mut Engine) {
    if engine.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: ownership of the Box is transferred back exactly once.
        drop(unsafe { Box::from_raw(engine) });
    }));
}

/// # Safety
/// `engine` must be a live pointer; it must not be freed concurrently.
#[no_mangle]
pub unsafe extern "C" fn meshvia_engine_start(engine: *mut Engine) -> i32 {
    guard(|| {
        // SAFETY: caller contract above.
        let Some(engine) = (unsafe { engine_ref(engine) }) else {
            return FFI_ERR_NULL;
        };
        match engine.start() {
            Ok(_) => FFI_OK,
            Err(error) => ffi_error_code(&error),
        }
    })
}

/// # Safety
/// Same as `meshvia_engine_start`.
#[no_mangle]
pub unsafe extern "C" fn meshvia_engine_stop(engine: *mut Engine) -> i32 {
    guard(|| {
        // SAFETY: caller contract above.
        let Some(engine) = (unsafe { engine_ref(engine) }) else {
            return FFI_ERR_NULL;
        };
        match engine.stop() {
            Ok(()) => FFI_OK,
            Err(error) => ffi_error_code(&error),
        }
    })
}

/// # Safety
/// `data` must point to `len` readable bytes; the engine must be live.
#[no_mangle]
pub unsafe extern "C" fn meshvia_engine_push_inbound(
    engine: *mut Engine,
    data: *const u8,
    len: usize,
) -> i32 {
    guard(|| {
        // SAFETY: caller contract above.
        let Some(engine) = (unsafe { engine_ref(engine) }) else {
            return FFI_ERR_NULL;
        };
        if data.is_null() || len == 0 || len > MAX_PACKET_BYTES {
            return FFI_ERR_INVALID;
        }
        // SAFETY: validated non-null and bounded.
        let packet = unsafe { std::slice::from_raw_parts(data, len) };
        match engine.push_inbound(packet) {
            Ok(()) => FFI_OK,
            Err(error) => ffi_error_code(&error),
        }
    })
}

/// # Safety
/// `buffer` must be writable for `capacity` bytes; the engine must be live.
#[no_mangle]
pub unsafe extern "C" fn meshvia_engine_drain_outbound(
    engine: *mut Engine,
    buffer: *mut u8,
    capacity: usize,
) -> i32 {
    guard(|| {
        // SAFETY: caller contract above.
        let Some(engine) = (unsafe { engine_ref(engine) }) else {
            return FFI_ERR_NULL;
        };
        if buffer.is_null() || capacity == 0 {
            return FFI_ERR_BUFFER;
        }
        // SAFETY: caller guarantees writable memory.
        let target = unsafe { std::slice::from_raw_parts_mut(buffer, capacity) };
        match engine.drain_outbound(target) {
            Ok(Some(len)) => i32::try_from(len).unwrap_or(FFI_ERR_BUFFER),
            Ok(None) => 0,
            Err(_) => FFI_ERR_BUFFER,
        }
    })
}

/// # Safety
/// `buffer` must be writable for `capacity` bytes; the engine must be live.
#[no_mangle]
pub unsafe extern "C" fn meshvia_engine_next_event(
    engine: *mut Engine,
    buffer: *mut u8,
    capacity: usize,
) -> i32 {
    guard(|| {
        // SAFETY: caller contract above.
        let Some(engine) = (unsafe { engine_ref(engine) }) else {
            return FFI_ERR_NULL;
        };
        match engine.next_event() {
            Ok(Some(event)) => write_json(buffer, capacity, &event),
            Ok(None) => 0,
            Err(_) => FFI_ERR_INTERNAL,
        }
    })
}

/// # Safety
/// `buffer` must be writable for `capacity` bytes; the engine must be live.
#[no_mangle]
pub unsafe extern "C" fn meshvia_engine_snapshot(
    engine: *mut Engine,
    buffer: *mut u8,
    capacity: usize,
) -> i32 {
    guard(|| {
        // SAFETY: caller contract above.
        let Some(engine) = (unsafe { engine_ref(engine) }) else {
            return FFI_ERR_NULL;
        };
        write_json(buffer, capacity, &engine.snapshot())
    })
}

/// `family` is 4 or 6. `timeout_ms` must be 100..=60000.
///
/// # Safety
/// `buffer` must be writable for `capacity` bytes; the engine must be live.
#[no_mangle]
pub unsafe extern "C" fn meshvia_engine_selftest(
    engine: *mut Engine,
    family: u32,
    timeout_ms: u32,
    buffer: *mut u8,
    capacity: usize,
) -> i32 {
    guard(|| {
        // SAFETY: caller contract above.
        let Some(engine) = (unsafe { engine_ref(engine) }) else {
            return FFI_ERR_NULL;
        };
        let family = match family {
            4 => IpFamily::V4,
            6 => IpFamily::V6,
            _ => return FFI_ERR_INVALID,
        };
        match engine.run_selftest(family, Duration::from_millis(u64::from(timeout_ms))) {
            Ok(report) => write_json(buffer, capacity, &report),
            Err(error) => ffi_error_code(&error),
        }
    })
}

/// # Safety
/// Same as `meshvia_engine_start`.
#[no_mangle]
pub unsafe extern "C" fn meshvia_engine_push_network_change(
    engine: *mut Engine,
    kind: u32,
    interface_count: u32,
) -> i32 {
    guard(|| {
        // SAFETY: caller contract above.
        let Some(engine) = (unsafe { engine_ref(engine) }) else {
            return FFI_ERR_NULL;
        };
        let Some(kind) = NetworkChangeKind::from_code(kind) else {
            return FFI_ERR_INVALID;
        };
        match engine
            .push_network_change(kind, usize::try_from(interface_count).unwrap_or(usize::MAX))
        {
            Ok(()) => FFI_OK,
            Err(error) => ffi_error_code(&error),
        }
    })
}

/// # Safety
/// `buffer` must be writable for `capacity` bytes; the engine must be live.
#[no_mangle]
pub unsafe extern "C" fn meshvia_engine_last_error(
    engine: *mut Engine,
    buffer: *mut u8,
    capacity: usize,
) -> i32 {
    guard(|| {
        // SAFETY: caller contract above.
        let Some(engine) = (unsafe { engine_ref(engine) }) else {
            return FFI_ERR_NULL;
        };
        match engine.last_error() {
            Some(error) => write_json(buffer, capacity, &error),
            None => 0,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"{
        "instance_id": "ffi-test",
        "network_id": "01010101010101010101010101010101",
        "device_id": null,
        "display_name": "MeshVia FFI Test",
        "addresses": [
            {"address": "10.88.0.1", "prefix_len": 24},
            {"address": "fd88::1", "prefix_len": 64}
        ],
        "mtu": 1420,
        "routes": [{"destination": "10.88.0.0", "prefix_len": 24}],
        "dns_servers": ["10.88.0.53"],
        "split_tunnel": true
    }"#;

    #[test]
    fn config_defaults_are_typed_and_validated() {
        let config: EngineConfig = serde_json::from_str(CONFIG).unwrap();
        let instance = config.into_instance_config().unwrap();
        assert_eq!(instance.packet_queue_capacity, 256);
        assert_eq!(instance.start_timeout, Duration::from_secs(10));
        assert!(instance.device_id.is_none());
    }

    #[test]
    fn unknown_config_fields_are_rejected() {
        let config = CONFIG.replace("\"mtu\": 1420,", "\"mtu\": 1420, \"surprise\": true,");
        assert!(serde_json::from_str::<EngineConfig>(&config).is_err());
    }

    #[test]
    fn engine_lifecycle_and_snapshot_are_real() {
        let engine = Engine::new(CONFIG.as_bytes()).unwrap();
        assert_eq!(engine.start().unwrap(), 1);
        let snapshot = engine.snapshot();
        assert_eq!(snapshot.state, meshvia_types::RuntimeState::Running);
        assert_eq!(snapshot.generation, 1);

        let event = engine.next_event().unwrap().unwrap();
        assert!(matches!(
            event.kind,
            RuntimeEventKind::StateChanged { .. } | RuntimeEventKind::Started { .. }
        ));

        engine.stop().unwrap();
        assert_eq!(
            engine.snapshot().state,
            meshvia_types::RuntimeState::Stopped
        );
    }

    #[test]
    fn c_abi_validates_null_buffers_and_reports_errors_as_json() {
        assert_eq!(meshvia_ffi_abi_version(), 1);
        let mut error = vec![0u8; 128];
        let engine = unsafe { meshvia_engine_new(ptr::null(), 0, error.as_mut_ptr(), error.len()) };
        assert!(engine.is_null());
        let len = error
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(error.len());
        let error: MeshError = serde_json::from_slice(&error[..len]).unwrap();
        assert_eq!(error.code, ErrorCode::InvalidConfiguration);

        let mut info = vec![0u8; MAX_JSON_BYTES];
        let len = meshvia_engine_info(info.as_mut_ptr(), info.len());
        assert!(len > 0);
        let info: EngineInfo = serde_json::from_slice(&info[..len as usize]).unwrap();
        assert_eq!(info.abi_version, 1);
    }

    #[test]
    fn c_abi_engine_round_trip_with_snapshot_and_selftest_validation() {
        let mut error = vec![0u8; 512];
        let config = CONFIG.as_bytes();
        let engine = unsafe {
            meshvia_engine_new(
                config.as_ptr(),
                config.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        assert!(!engine.is_null());
        assert_eq!(unsafe { meshvia_engine_start(engine) }, FFI_OK);
        let mut snapshot = vec![0u8; MAX_JSON_BYTES];
        let len = unsafe { meshvia_engine_snapshot(engine, snapshot.as_mut_ptr(), snapshot.len()) };
        assert!(len > 0);
        let snapshot: RuntimeSnapshot = serde_json::from_slice(&snapshot[..len as usize]).unwrap();
        assert_eq!(snapshot.state, meshvia_types::RuntimeState::Running);

        // No packet pump exists in this unit test, so a real OS round trip is
        // expected to time out. The API must return a typed failed report, not
        // an error buffer, and must not claim success.
        let mut report = vec![0u8; MAX_JSON_BYTES];
        let len =
            unsafe { meshvia_engine_selftest(engine, 4, 100, report.as_mut_ptr(), report.len()) };
        assert!(len > 0);
        let report: SelfTestReport = serde_json::from_slice(&report[..len as usize]).unwrap();
        assert!(!report.passed);
        assert_eq!(report.error.unwrap().code, ErrorCode::SelfTestTimeout);

        assert_eq!(unsafe { meshvia_engine_stop(engine) }, FFI_OK);
        unsafe { meshvia_engine_free(engine) };
    }
}
