//! Simulated Host for core unit/integration tests.
//!
//! This crate is a development dependency only. It is never linked into a
//! production binary and it never provides evidence for real-device acceptance.
//! The simulated OS echo responder exists so lifecycle and selftest plumbing can
//! be tested deterministically before real tunnel hardware is available.

use async_trait::async_trait;
use meshvia_platform::{
    Capabilities, NetworkChange, NetworkChangeKind, NetworkChangeMonitor, NetworkHost,
    PlatformLease, PlatformResult, Route, SecretKey, SecretStore, SecretValue, SocketFactory,
    TokioSocketFactory, TunConfig, TunDevice, VpnPermissionStatus,
};
use meshvia_types::{ErrorCode, MeshError, PlatformKind};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

#[derive(Debug, Clone)]
pub struct SimulatedOptions {
    pub capabilities: Capabilities,
    pub permission: VpnPermissionStatus,
    pub open_tun_error: Option<ErrorCode>,
    pub open_tun_delay: Duration,
    pub fail_read_after: Option<usize>,
    pub echo_responder: bool,
    pub write_delay: Duration,
    pub fail_lease_revert: bool,
}

impl Default for SimulatedOptions {
    fn default() -> Self {
        Self {
            capabilities: Capabilities {
                tun: true,
                ipv4: true,
                ipv6: true,
                route_configuration: true,
                system_dns: true,
                secure_key_storage: true,
                network_change_events: true,
                socket_protection: false,
            },
            permission: VpnPermissionStatus::Authorized,
            open_tun_error: None,
            open_tun_delay: Duration::ZERO,
            fail_read_after: None,
            echo_responder: true,
            write_delay: Duration::ZERO,
            fail_lease_revert: false,
        }
    }
}

#[derive(Debug)]
struct Shared {
    options: Mutex<SimulatedOptions>,
    inbound: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    outbound: Mutex<Vec<Vec<u8>>>,
    outbound_count: watch::Sender<usize>,
    write_started: watch::Sender<usize>,
    network_tx: mpsc::UnboundedSender<NetworkChange>,
    network_rx: Mutex<Option<mpsc::UnboundedReceiver<NetworkChange>>>,
    secrets: Mutex<HashMap<String, Vec<u8>>>,
    closed: AtomicUsize,
    tun_opens: AtomicUsize,
    route_reverts: AtomicUsize,
    dns_reverts: AtomicUsize,
    lifecycle_order: Mutex<Vec<&'static str>>,
}

/// Test-only Host. All packet traffic is memory-based.
#[derive(Clone, Debug)]
pub struct SimulatedHost {
    shared: Arc<Shared>,
}

impl Default for SimulatedHost {
    fn default() -> Self {
        Self::new()
    }
}

impl SimulatedHost {
    pub fn new() -> Self {
        let (outbound_count, _) = watch::channel(0);
        let (write_started, _) = watch::channel(0);
        let (network_tx, network_rx) = mpsc::unbounded_channel();
        Self {
            shared: Arc::new(Shared {
                options: Mutex::new(SimulatedOptions::default()),
                inbound: Mutex::new(None),
                outbound: Mutex::new(Vec::new()),
                outbound_count,
                write_started,
                network_tx,
                network_rx: Mutex::new(Some(network_rx)),
                secrets: Mutex::new(HashMap::new()),
                closed: AtomicUsize::new(0),
                tun_opens: AtomicUsize::new(0),
                route_reverts: AtomicUsize::new(0),
                dns_reverts: AtomicUsize::new(0),
                lifecycle_order: Mutex::new(Vec::new()),
            }),
        }
    }

    pub fn set_open_tun_error(&self, code: Option<ErrorCode>) {
        self.options().open_tun_error = code;
    }

    pub fn set_permission(&self, permission: VpnPermissionStatus) {
        self.options().permission = permission;
    }

    pub fn set_echo_responder(&self, enabled: bool) {
        self.options().echo_responder = enabled;
    }

    pub fn set_write_delay(&self, delay: Duration) {
        self.options().write_delay = delay;
    }

    pub fn set_fail_read_after(&self, count: Option<usize>) {
        self.options().fail_read_after = count;
    }

    pub fn set_fail_lease_revert(&self, fail: bool) {
        self.options().fail_lease_revert = fail;
    }

    pub fn set_capabilities(&self, capabilities: Capabilities) {
        self.options().capabilities = capabilities;
    }

    pub fn options(&self) -> std::sync::MutexGuard<'_, SimulatedOptions> {
        self.shared
            .options
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Injects a packet as if the OS stack had emitted it towards the tunnel.
    pub fn inject_inbound(&self, packet: Vec<u8>) -> bool {
        self.shared
            .inbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .is_some_and(|sender| sender.try_send(packet).is_ok())
    }

    pub fn push_network_change(&self, kind: NetworkChangeKind, interface_count: usize) {
        let _ = self.shared.network_tx.send(NetworkChange {
            kind,
            interface_count,
        });
    }

    pub fn outbound_packets(&self) -> Vec<Vec<u8>> {
        self.shared
            .outbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn outbound_count(&self) -> usize {
        self.shared.outbound_count.borrow().to_owned()
    }

    pub async fn wait_for_outbound(&self, count: usize) {
        let mut receiver = self.shared.outbound_count.subscribe();
        loop {
            if *receiver.borrow_and_update() >= count {
                return;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }

    pub async fn wait_for_write_started(&self, count: usize) {
        let mut receiver = self.shared.write_started.subscribe();
        loop {
            if *receiver.borrow_and_update() >= count {
                return;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }

    pub fn closed_count(&self) -> usize {
        self.shared.closed.load(Ordering::SeqCst)
    }

    pub fn tun_open_count(&self) -> usize {
        self.shared.tun_opens.load(Ordering::SeqCst)
    }

    pub fn route_revert_count(&self) -> usize {
        self.shared.route_reverts.load(Ordering::SeqCst)
    }

    pub fn dns_revert_count(&self) -> usize {
        self.shared.dns_reverts.load(Ordering::SeqCst)
    }

    /// Records the order of teardown facts so tests can prove leases are
    /// reverted before the tunnel closes.
    pub fn lifecycle_order(&self) -> Vec<&'static str> {
        self.shared
            .lifecycle_order
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[async_trait]
impl NetworkHost for SimulatedHost {
    fn platform(&self) -> PlatformKind {
        PlatformKind::Test
    }

    fn capabilities(&self) -> Capabilities {
        self.options().capabilities
    }

    fn permission_status(&self) -> VpnPermissionStatus {
        self.options().permission
    }

    async fn open_tun(&self, config: &TunConfig) -> PlatformResult<Box<dyn TunDevice>> {
        let (open_error, delay, echo, write_delay, fail_read_after) = {
            let options = self.options();
            (
                options.open_tun_error,
                options.open_tun_delay,
                options.echo_responder,
                options.write_delay,
                options.fail_read_after,
            )
        };
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        if let Some(code) = open_error {
            return Err(MeshError::new(code));
        }
        self.shared.tun_opens.fetch_add(1, Ordering::SeqCst);
        self.shared
            .outbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        let (inbound_tx, inbound_rx) = mpsc::channel(64);
        *self
            .shared
            .inbound
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(inbound_tx.clone());
        Ok(Box::new(SimulatedTun {
            shared: self.shared.clone(),
            inbound_rx,
            inbound_tx,
            mtu: usize::from(config.mtu),
            reads: 0,
            fail_read_after,
            echo,
            write_delay,
            closed: false,
        }))
    }

    async fn apply_routes(&self, _routes: &[Route]) -> PlatformResult<Box<dyn PlatformLease>> {
        let fail = self.options().fail_lease_revert;
        Ok(Box::new(SimulatedLease {
            shared: self.shared.clone(),
            dns: false,
            fail,
        }))
    }

    async fn apply_dns(&self, _servers: &[IpAddr]) -> PlatformResult<Box<dyn PlatformLease>> {
        let fail = self.options().fail_lease_revert;
        Ok(Box::new(SimulatedLease {
            shared: self.shared.clone(),
            dns: true,
            fail,
        }))
    }

    fn network_changes(&self) -> Option<Box<dyn NetworkChangeMonitor>> {
        if !self.capabilities().network_change_events {
            return None;
        }
        let receiver = self
            .shared
            .network_rx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()?;
        Some(Box::new(SimulatedMonitor { receiver }))
    }

    fn sockets(&self) -> Arc<dyn SocketFactory> {
        Arc::new(TokioSocketFactory::new(None))
    }

    fn secrets(&self) -> Arc<dyn SecretStore> {
        Arc::new(SimulatedSecretStore {
            shared: self.shared.clone(),
        })
    }
}

struct SimulatedLease {
    shared: Arc<Shared>,
    dns: bool,
    fail: bool,
}

impl std::fmt::Debug for SimulatedLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimulatedLease")
            .field("fail", &self.fail)
            .finish()
    }
}

#[async_trait]
impl PlatformLease for SimulatedLease {
    async fn revert(self: Box<Self>) -> PlatformResult<()> {
        if self.fail {
            return Err(MeshError::new(ErrorCode::RouteRevertFailed));
        }
        let counter = if self.dns {
            &self.shared.dns_reverts
        } else {
            &self.shared.route_reverts
        };
        counter.fetch_add(1, Ordering::SeqCst);
        self.shared
            .lifecycle_order
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push("lease_revert");
        Ok(())
    }
}

struct SimulatedMonitor {
    receiver: mpsc::UnboundedReceiver<NetworkChange>,
}

impl std::fmt::Debug for SimulatedMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SimulatedMonitor")
    }
}

#[async_trait]
impl NetworkChangeMonitor for SimulatedMonitor {
    async fn next_change(&mut self) -> PlatformResult<NetworkChange> {
        self.receiver
            .recv()
            .await
            .ok_or_else(|| MeshError::new(ErrorCode::PlatformClosed))
    }
}

struct SimulatedTun {
    shared: Arc<Shared>,
    inbound_rx: mpsc::Receiver<Vec<u8>>,
    inbound_tx: mpsc::Sender<Vec<u8>>,
    mtu: usize,
    reads: usize,
    fail_read_after: Option<usize>,
    echo: bool,
    write_delay: Duration,
    closed: bool,
}

impl std::fmt::Debug for SimulatedTun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimulatedTun")
            .field("mtu", &self.mtu)
            .field("closed", &self.closed)
            .finish()
    }
}

#[async_trait]
impl TunDevice for SimulatedTun {
    fn mtu(&self) -> usize {
        self.mtu
    }

    async fn read_packet(&mut self, buffer: &mut [u8]) -> PlatformResult<usize> {
        if self.closed {
            return Err(MeshError::new(ErrorCode::PlatformClosed));
        }
        if self
            .fail_read_after
            .is_some_and(|limit| self.reads >= limit)
        {
            return Err(MeshError::new(ErrorCode::PlatformIo));
        }
        let packet = self
            .inbound_rx
            .recv()
            .await
            .ok_or_else(|| MeshError::new(ErrorCode::PlatformClosed))?;
        if packet.len() > buffer.len() {
            return Err(MeshError::new(ErrorCode::PacketTooLong));
        }
        buffer[..packet.len()].copy_from_slice(&packet);
        self.reads += 1;
        Ok(packet.len())
    }

    async fn write_packet(&mut self, packet: &[u8]) -> PlatformResult<()> {
        if self.closed {
            return Err(MeshError::new(ErrorCode::PlatformClosed));
        }
        if packet.len() > self.mtu {
            return Err(MeshError::new(ErrorCode::PacketTooLong));
        }
        self.shared.write_started.send_modify(|value| *value += 1);
        if !self.write_delay.is_zero() {
            tokio::time::sleep(self.write_delay).await;
        }
        {
            let mut outbound = self
                .shared
                .outbound
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            outbound.push(packet.to_vec());
            let count = outbound.len();
            drop(outbound);
            self.shared.outbound_count.send_replace(count);
        }
        if self.echo {
            if let Some(reply) = build_echo_reply(packet) {
                let _ = self.inbound_tx.try_send(reply);
            }
        }
        Ok(())
    }

    async fn close(&mut self) -> PlatformResult<()> {
        if !self.closed {
            self.closed = true;
            self.shared.closed.fetch_add(1, Ordering::SeqCst);
            self.shared
                .lifecycle_order
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push("tun_close");
        }
        Ok(())
    }
}

struct SimulatedSecretStore {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for SimulatedSecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SimulatedSecretStore")
    }
}

#[async_trait]
impl SecretStore for SimulatedSecretStore {
    async fn get(&self, key: &SecretKey) -> PlatformResult<Option<SecretValue>> {
        Ok(self
            .shared
            .secrets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(key.as_str())
            .map(|value| SecretValue::new(value.clone())))
    }

    async fn set(&self, key: &SecretKey, value: SecretValue) -> PlatformResult<()> {
        self.shared
            .secrets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key.as_str().to_owned(), value.expose_secret().to_vec());
        Ok(())
    }

    async fn delete(&self, key: &SecretKey) -> PlatformResult<bool> {
        Ok(self
            .shared
            .secrets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(key.as_str())
            .is_some())
    }
}

/// Test-only OS echo: swap addresses, flip ICMP request to reply and recompute
/// checksums. This does not prove that a real OS responds.
fn build_echo_reply(packet: &[u8]) -> Option<Vec<u8>> {
    if packet.len() < 21 {
        return None;
    }
    match packet[0] >> 4 {
        4 => {
            let header_len = usize::from(packet[0] & 0x0f) * 4;
            if header_len < 20 || packet.len() < header_len + 8 || packet[9] != 1 {
                return None;
            }
            if packet[header_len] != 8 {
                return None;
            }
            let mut reply = packet.to_vec();
            reply[header_len] = 0;
            reply[header_len + 2..header_len + 4].fill(0);
            let checksum = internet_checksum(&reply[header_len..]);
            reply[header_len + 2..header_len + 4].copy_from_slice(&checksum.to_be_bytes());
            let source = reply[12..16].to_vec();
            let destination = reply[16..20].to_vec();
            reply[12..16].copy_from_slice(&destination);
            reply[16..20].copy_from_slice(&source);
            reply[10..12].fill(0);
            let checksum = internet_checksum(&reply[..header_len]);
            reply[10..12].copy_from_slice(&checksum.to_be_bytes());
            Some(reply)
        }
        6 => {
            if packet.len() < 40 + 8 || packet[6] != 58 || packet[40] != 128 {
                return None;
            }
            let mut reply = packet.to_vec();
            reply[40] = 129;
            reply[42..44].fill(0);
            let mut source = [0u8; 16];
            source.copy_from_slice(&packet[8..24]);
            let mut destination = [0u8; 16];
            destination.copy_from_slice(&packet[24..40]);
            reply[8..24].copy_from_slice(&destination);
            reply[24..40].copy_from_slice(&source);
            let checksum = icmpv6_checksum(destination, source, &reply[40..]);
            reply[42..44].copy_from_slice(&checksum.to_be_bytes());
            Some(reply)
        }
        _ => None,
    }
}

fn internet_checksum(data: &[u8]) -> u16 {
    let mut sum = 0u32;
    let mut chunks = data.chunks_exact(2);
    for chunk in &mut chunks {
        sum += u32::from(u16::from_be_bytes([chunk[0], chunk[1]]));
    }
    if let [last] = chunks.remainder() {
        sum += u32::from(*last) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn icmpv6_checksum(source: [u8; 16], destination: [u8; 16], payload: &[u8]) -> u16 {
    let mut sum = 0u32;
    for chunk in source.chunks_exact(2).chain(destination.chunks_exact(2)) {
        sum += u32::from(u16::from_be_bytes([chunk[0], chunk[1]]));
    }
    let length = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    sum += (length >> 16) & 0xffff;
    sum += length & 0xffff;
    sum += 58;
    let mut chunks = payload.chunks_exact(2);
    for chunk in &mut chunks {
        sum += u32::from(u16::from_be_bytes([chunk[0], chunk[1]]));
    }
    if let [last] = chunks.remainder() {
        sum += u32::from(*last) << 8;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulated_echo_builder_handles_ipv4_and_ipv6_requests() {
        let v4 = vec![
            0x45, 0x00, 0x00, 0x3c, 0x00, 0x00, 0x40, 0x00, 0x40, 0x01, 0x00, 0x00, 10, 88, 0, 1,
            10, 88, 0, 1, 0x08, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        let mut v4 = v4;
        v4[10..12].fill(0);
        let checksum = internet_checksum(&v4[..20]);
        v4[10..12].copy_from_slice(&checksum.to_be_bytes());
        v4[22..24].fill(0);
        let checksum = internet_checksum(&v4[20..]);
        v4[22..24].copy_from_slice(&checksum.to_be_bytes());
        let reply = build_echo_reply(&v4).unwrap();
        assert_eq!(reply[20], 0);
        assert_eq!(internet_checksum(&reply[..20]), 0);
        assert_eq!(internet_checksum(&reply[20..]), 0);

        let mut v6 = vec![0u8; 40 + 16];
        v6[0] = 0x60;
        v6[5] = 16;
        v6[6] = 58;
        v6[7] = 64;
        v6[8..24].fill(1);
        v6[24..40].fill(1);
        v6[40] = 128;
        v6[44..46].copy_from_slice(&1u16.to_be_bytes());
        v6[46..48].copy_from_slice(&1u16.to_be_bytes());
        let mut source = [0u8; 16];
        source.copy_from_slice(&v6[8..24]);
        let mut destination = [0u8; 16];
        destination.copy_from_slice(&v6[24..40]);
        let checksum = icmpv6_checksum(source, destination, &v6[40..]);
        v6[42..44].copy_from_slice(&checksum.to_be_bytes());
        let reply = build_echo_reply(&v6).unwrap();
        assert_eq!(reply[40], 129);
        let mut payload = reply[40..].to_vec();
        payload[2..4].fill(0);
        let checksum = icmpv6_checksum(destination, source, &payload);
        assert_eq!(u16::from_be_bytes([reply[42], reply[43]]), checksum);
    }
}
