//! Client for the privileged UTUN broker and the `NetworkHost` adapter used by
//! the desktop session bridge.
//!
//! The desktop process never creates a utun and never runs as root. It asks the
//! root LaunchDaemon for one interface inside the fixed development ranges and
//! exchanges length-prefixed IP packets over the authenticated Unix socket. The
//! broker holds no device identity and performs no crypto.

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use meshvia_platform::utun_frame::{write_frame, FrameReader, MAX_FRAME_LEN};
use meshvia_platform::{
    Capabilities, NetworkChangeMonitor, NetworkHost, PlatformLease, PlatformResult, Route,
    SecretKey, SecretStore, SecretValue, SocketFactory, TokioSocketFactory, TunConfig, TunDevice,
    TunnelSettingsLease, VpnPermissionStatus,
};
use meshvia_types::{ErrorCode, MeshError, PlatformKind};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio::time::timeout;

/// Bounded hand-off between the packet loop and the helper socket writer.
/// A full queue is an explicit counted drop, never a blocking write that would
/// stop the read direction and deadlock both pipes under sustained load.
const WRITE_QUEUE_CAPACITY: usize = 256;
/// A helper socket write that cannot complete in this window means the helper
/// is wedged; close the tunnel so the supervisor can recover it.
const WRITE_STALL_TIMEOUT: Duration = Duration::from_secs(5);
/// The helper owns exactly one tunnel slot and clears it only when the old
/// tunnel task finishes. A replacement starts its bridge immediately after the
/// old bridge is cancelled, so the slot can still be held for a few seconds
/// (`stop_timeout` plus route cleanup). Wait for that handoff instead of
/// failing a replacement that already completed its authenticated handshake.
const OPEN_SLOT_RETRY_WINDOW: Duration = Duration::from_secs(8);
const OPEN_SLOT_RETRY_INTERVAL: Duration = Duration::from_millis(100);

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

#[derive(Debug, Deserialize)]
struct Reply {
    ok: bool,
    ifname: Option<String>,
    #[serde(default)]
    active: Option<bool>,
    error: Option<MeshError>,
}

pub struct HelperTun {
    frames: FrameReader<tokio::net::unix::OwnedReadHalf>,
    /// Packets are handed to a dedicated writer task. `write_packet` never
    /// awaits the socket, so a helper that stops reading cannot stop this
    /// process from reading the peer→agent direction.
    outbound: Option<mpsc::Sender<Vec<u8>>>,
    writer_task: Option<tokio::task::JoinHandle<()>>,
    ifname: String,
    mtu: usize,
    closed: bool,
}

impl Drop for HelperTun {
    fn drop(&mut self) {
        self.outbound.take();
        if let Some(task) = self.writer_task.take() {
            task.abort();
        }
    }
}

impl HelperTun {
    pub fn ifname(&self) -> &str {
        &self.ifname
    }

    fn spawn(
        reader: tokio::net::unix::OwnedReadHalf,
        mut writer: tokio::net::unix::OwnedWriteHalf,
        ifname: String,
        mtu: usize,
    ) -> Self {
        let (outbound, mut queue) = mpsc::channel::<Vec<u8>>(WRITE_QUEUE_CAPACITY);
        let writer_task = tokio::spawn(async move {
            while let Some(packet) = queue.recv().await {
                match timeout(WRITE_STALL_TIMEOUT, write_frame(&mut writer, &packet)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_error)) => break,
                    Err(_) => break,
                }
            }
            // A zero-length frame is the explicit close request; EOF is the
            // fallback when the process exits.
            let _ = timeout(Duration::from_secs(1), writer.write_all(&[0u8, 0u8])).await;
            let _ = timeout(Duration::from_secs(1), writer.shutdown()).await;
        });
        Self {
            frames: FrameReader::new(reader, MAX_FRAME_LEN),
            outbound: Some(outbound),
            writer_task: Some(writer_task),
            ifname,
            mtu,
            closed: false,
        }
    }
}

#[async_trait]
impl TunDevice for HelperTun {
    fn mtu(&self) -> usize {
        self.mtu
    }

    async fn read_packet(&mut self, buffer: &mut [u8]) -> PlatformResult<usize> {
        if self.closed {
            return Err(MeshError::new(ErrorCode::PlatformClosed));
        }
        // `read_frame` retains partial header/payload state across polls. The
        // runtime may poll this future in a select, but it never cancels it;
        // even if the whole task is stopped, no payload byte is ever decoded
        // as the next length.
        let Some(packet) = self.frames.read_frame().await? else {
            self.closed = true;
            return Err(MeshError::new(ErrorCode::PlatformClosed));
        };
        if packet.len() > buffer.len() {
            return Err(MeshError::with_context(
                ErrorCode::PacketTooLong,
                "helper packet exceeds the supplied buffer",
            ));
        }
        buffer[..packet.len()].copy_from_slice(packet);
        Ok(packet.len())
    }

    async fn write_packet(&mut self, packet: &[u8]) -> PlatformResult<()> {
        if self.closed {
            return Err(MeshError::new(ErrorCode::PlatformClosed));
        }
        // The bridge MTU is authoritative. An oversized packet here is an
        // upstream bug; the core turns this error into a counted drop instead
        // of a fatal frame that would desynchronize the helper stream.
        if packet.len() > self.mtu {
            return Err(MeshError::with_context(
                ErrorCode::PacketTooLong,
                format!(
                    "tunnel packet {} exceeds interface MTU {}; refusing to write a fatal local frame",
                    packet.len(),
                    self.mtu
                ),
            ));
        }
        let sender = self
            .outbound
            .as_ref()
            .ok_or_else(|| MeshError::new(ErrorCode::PlatformClosed))?;
        match sender.try_send(packet.to_vec()) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => Err(MeshError::with_context(
                ErrorCode::Backpressure,
                "helper write queue is full; dropping the packet instead of blocking the read path",
            )),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                Err(MeshError::new(ErrorCode::PlatformClosed))
            }
        }
    }

    async fn close(&mut self) -> PlatformResult<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        // Dropping the sender lets the writer drain and append the explicit
        // zero-length close frame. A stuck writer is aborted after a bound.
        self.outbound.take();
        if let Some(mut task) = self.writer_task.take() {
            if timeout(Duration::from_secs(2), &mut task).await.is_err() {
                task.abort();
            }
        }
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
        let socket = self.socket.display().to_string();
        let Ok(result) = tokio::time::timeout(Duration::from_secs(1), self.request_status()).await
        else {
            return HelperStatus {
                socket,
                available: false,
                detail: "helper did not answer within 1 s".to_owned(),
            };
        };
        match result {
            Ok(detail) => HelperStatus {
                socket,
                available: true,
                detail,
            },
            Err(error) => HelperStatus {
                socket,
                available: false,
                detail: format!(
                    "{}: {}",
                    error.code.name(),
                    error.context.unwrap_or_default()
                ),
            },
        }
    }

    async fn request_status(&self) -> Result<String, MeshError> {
        let mut stream = UnixStream::connect(&self.socket).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                format!(
                    "connecting to {} failed: {error}; install the MeshVia UTUN helper",
                    self.socket.display()
                ),
            )
        })?;
        stream
            .write_all(b"{\"op\":\"status\"}\n")
            .await
            .map_err(|error| MeshError::with_context(ErrorCode::PlatformIo, error.to_string()))?;
        let reply = read_reply(&mut stream).await?;
        if reply.ok {
            Ok(if reply.active == Some(true) {
                "helper reachable · serving a tunnel".to_owned()
            } else {
                "helper reachable".to_owned()
            })
        } else {
            Err(reply
                .error
                .unwrap_or_else(|| MeshError::new(ErrorCode::NativeHostUnavailable)))
        }
    }

    pub async fn open_tun(&self, config: &TunConfig) -> Result<(HelperTun, String), MeshError> {
        let deadline = tokio::time::Instant::now() + OPEN_SLOT_RETRY_WINDOW;
        loop {
            match self.open_tun_once(config).await {
                Err(error)
                    if error.code == ErrorCode::AlreadyRunning
                        && tokio::time::Instant::now() < deadline =>
                {
                    // The helper still owns the previous tunnel slot. That is
                    // the expected handoff during a replacement, not a reason
                    // to strand the newly established session.
                    tokio::time::sleep(OPEN_SLOT_RETRY_INTERVAL).await;
                }
                result => return result,
            }
        }
    }

    async fn open_tun_once(&self, config: &TunConfig) -> Result<(HelperTun, String), MeshError> {
        let mut stream = UnixStream::connect(&self.socket).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                format!(
                    "connecting to {} failed: {error}; install the MeshVia UTUN helper",
                    self.socket.display()
                ),
            )
        })?;
        let request = serde_json::json!({ "op": "open", "config": config });
        let mut line = serde_json::to_vec(&request).map_err(|error| {
            MeshError::with_context(ErrorCode::InternalError, error.to_string())
        })?;
        line.push(b'\n');
        stream.write_all(&line).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("helper request failed: {error}"),
            )
        })?;
        let reply = read_reply(&mut stream).await?;
        if !reply.ok {
            return Err(reply
                .error
                .unwrap_or_else(|| MeshError::new(ErrorCode::TunOpenFailed)));
        }
        let ifname = reply
            .ifname
            .ok_or_else(|| MeshError::new(ErrorCode::InvalidFrame))?;
        let (reader, writer) = stream.into_split();
        Ok((
            HelperTun::spawn(reader, writer, ifname.clone(), usize::from(config.mtu)),
            ifname,
        ))
    }
}

async fn read_reply(stream: &mut UnixStream) -> Result<Reply, MeshError> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let count = stream.read(&mut byte).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("helper reply failed: {error}"),
            )
        })?;
        if count == 0 {
            return Err(MeshError::with_context(
                ErrorCode::PlatformClosed,
                "helper closed before replying",
            ));
        }
        if byte[0] == b'\n' {
            break;
        }
        buffer.push(byte[0]);
        if buffer.len() > 64 * 1024 {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
    }
    serde_json::from_slice(&buffer)
        .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))
}

pub struct HelperHost {
    client: HelperClient,
    interface: Mutex<Option<String>>,
    /// Routes passed to the helper at open time. The helper installs them
    /// before replying; the runtime still calls `apply_routes`, so this record
    /// prevents a silent mismatch between the two calls.
    routes: Mutex<Vec<Route>>,
}

impl HelperHost {
    pub fn new(client: HelperClient) -> Self {
        Self {
            client,
            interface: Mutex::new(None),
            routes: Mutex::new(Vec::new()),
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
        PlatformKind::MacOs
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            tun: true,
            ipv4: true,
            ipv6: true,
            // The helper installs the validated host routes from the open
            // configuration and reverts them when the tunnel ends.
            route_configuration: true,
            system_dns: false,
            secure_key_storage: false,
            network_change_events: false,
            socket_protection: false,
        }
    }

    fn permission_status(&self) -> VpnPermissionStatus {
        // A raw utun has no system VPN permission object. The broker is the
        // authorization boundary; open_tun returns a typed error when it is
        // missing or rejects the request.
        VpnPermissionStatus::NotRequired
    }

    async fn open_tun(&self, config: &TunConfig) -> PlatformResult<Box<dyn TunDevice>> {
        if !config.dns_servers.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::SystemDnsUnsupported,
                "the desktop UTUN helper never changes DNS",
            ));
        }
        let (tun, ifname) = self.client.open_tun(config).await?;
        *self
            .interface
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ifname);
        *self
            .routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = config.routes.clone();
        Ok(Box::new(tun))
    }

    async fn apply_routes(&self, routes: &[Route]) -> PlatformResult<Box<dyn PlatformLease>> {
        let installed = self
            .routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if installed != routes {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "the desktop helper only installs the routes supplied when the tunnel opened",
            ));
        }
        // The helper already installed these routes and owns their lease. The
        // runtime's lease is therefore a no-op; the helper reverts the routes
        // before it closes the interface.
        Ok(Box::new(TunnelSettingsLease))
    }

    async fn apply_dns(&self, servers: &[IpAddr]) -> PlatformResult<Box<dyn PlatformLease>> {
        if servers.is_empty() {
            return Ok(Box::new(TunnelSettingsLease));
        }
        Err(MeshError::with_context(
            ErrorCode::SystemDnsUnsupported,
            "the desktop helper never changes system DNS",
        ))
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
        Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "the desktop host does not expose a platform secret store to the core",
        ))
    }

    async fn delete(&self, _key: &SecretKey) -> PlatformResult<bool> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::{UnixListener, UnixStream};

    async fn read_request(stream: &mut UnixStream) -> Vec<u8> {
        let mut request = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            let read = stream.read(&mut byte).await.expect("read request");
            if read == 0 || byte[0] == b'\n' {
                return request;
            }
            request.push(byte[0]);
        }
    }

    /// A committed replacement starts its bridge immediately after cancelling
    /// the old one, but the helper releases the single tunnel slot only when
    /// the old tunnel task finishes. The client must wait for that slot: an
    /// immediate `AlreadyRunning` made a successful replacement handshake
    /// start no bridge at all and left the session in `connecting` forever.
    #[tokio::test]
    async fn open_waits_for_the_previous_tunnel_slot_to_be_released() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("meshvia-tun-broker-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("temp dir");
        let socket = directory.join("utun.sock");
        let listener = UnixListener::bind(&socket).expect("bind fake helper");
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.expect("accept");
                let _ = read_request(&mut stream).await;
                let reply = serde_json::json!({
                    "ok": false,
                    "error": { "code": ErrorCode::AlreadyRunning.code() }
                });
                stream
                    .write_all(reply.to_string().as_bytes())
                    .await
                    .unwrap();
                stream.write_all(b"\n").await.unwrap();
            }
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = read_request(&mut stream).await;
            stream
                .write_all(br#"{"ok":true,"ifname":"utun9"}"#)
                .await
                .unwrap();
            stream.write_all(b"\n").await.unwrap();
            let mut discard = [0u8; 512];
            while let Ok(read) = stream.read(&mut discard).await {
                if read == 0 {
                    break;
                }
            }
        });
        let config = TunConfig {
            instance_id: meshvia_types::InstanceId::new("test-broker").unwrap(),
            network_id: meshvia_types::NetworkId::from_bytes([7u8; 16]),
            display_name: "test".to_owned(),
            addresses: vec![meshvia_platform::TunAddress {
                address: "10.213.77.9".parse().unwrap(),
                prefix_len: 32,
            }],
            mtu: 1280,
            routes: Vec::new(),
            dns_servers: Vec::new(),
            split_tunnel: true,
        };
        let client = HelperClient::new(socket);
        let (tun, ifname) = tokio::time::timeout(Duration::from_secs(3), client.open_tun(&config))
            .await
            .expect("open must wait for the helper slot instead of failing")
            .expect("the third open succeeds");
        assert_eq!(ifname, "utun9");
        drop(tun);
        let _ = tokio::time::timeout(Duration::from_secs(2), server).await;
        let _ = std::fs::remove_dir_all(&directory);
    }

    /// A helper that stops reading must turn writes into a bounded
    /// `Backpressure` result, never a blocked write. A blocked write in the
    /// packet loop is what stopped the opposite TUN read during the 100 MiB
    /// upload and left a silent, permanently connected session.
    #[tokio::test]
    async fn a_stalled_helper_reader_turns_writes_into_backpressure() {
        let (agent, peer) = UnixStream::pair().unwrap();
        let (reader, writer) = agent.into_split();
        let mut tun = HelperTun::spawn(reader, writer, "utun-test".to_owned(), 1280);
        let outcome = tokio::time::timeout(Duration::from_secs(2), async {
            for _ in 0..1024 {
                match tun.write_packet(&[0x45; 1280]).await {
                    Ok(()) => {}
                    Err(error) => return Some(error.code),
                }
            }
            None
        })
        .await
        .expect("write_packet must never block the packet loop");
        assert_eq!(
            outcome,
            Some(ErrorCode::Backpressure),
            "a full write queue must be reported as backpressure"
        );
        drop(peer);
        drop(tun);
    }
}
