//! IP bridge integration: the runtime owns the TUN and validates every packet
//! before it crosses the authenticated transport boundary.

use async_trait::async_trait;
use meshvia_core::packet;
use meshvia_core::{InstanceConfig, MeshRuntime, PacketPolicy, PacketTransport};
use meshvia_platform::{NetworkHost, TunAddress};
use meshvia_testkit::SimulatedHost;
use meshvia_types::{
    DeviceId, ErrorCode, IpFamily, MeshError, NetworkChangeKind, NetworkId, RuntimeState,
};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};

const NETWORK: [u8; 16] = [0x31; 16];
const PEER: [u8; 32] = [0x42; 32];

type SentPackets = Arc<Mutex<Vec<Vec<u8>>>>;
type InboundSender = mpsc::UnboundedSender<Vec<u8>>;

struct FakeTransport {
    peer: DeviceId,
    network: NetworkId,
    mtu: usize,
    sent: Arc<Mutex<Vec<Vec<u8>>>>,
    inbound: mpsc::UnboundedReceiver<Vec<u8>>,
    closed: Arc<AtomicBool>,
    fail_send: Arc<AtomicBool>,
}

impl FakeTransport {
    fn new() -> (Self, SentPackets, InboundSender) {
        let (inbound_tx, inbound) = mpsc::unbounded_channel();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let fail_send = Arc::new(AtomicBool::new(false));
        (
            Self {
                peer: DeviceId::from_bytes(PEER),
                network: NetworkId::from_bytes(NETWORK),
                mtu: 1300,
                sent: sent.clone(),
                inbound,
                closed,
                fail_send,
            },
            sent,
            inbound_tx,
        )
    }
}

#[async_trait]
impl PacketTransport for FakeTransport {
    fn peer_device(&self) -> DeviceId {
        self.peer
    }

    fn network_id(&self) -> NetworkId {
        self.network
    }

    fn mtu(&self) -> usize {
        self.mtu
    }

    async fn send_packet(&mut self, packet: &[u8]) -> Result<(), MeshError> {
        if self.fail_send.load(Ordering::SeqCst) {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                "injected transport failure",
            ));
        }
        self.sent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(packet.to_vec());
        Ok(())
    }

    async fn recv_packet(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, MeshError> {
        match tokio::time::timeout(Duration::from_millis(20), self.inbound.recv()).await {
            Ok(Some(packet)) => {
                assert!(packet.len() <= buffer.len());
                buffer[..packet.len()].copy_from_slice(&packet);
                Ok(Some(packet.len()))
            }
            Ok(None) | Err(_) => Ok(None),
        }
    }

    async fn close(&mut self) -> Result<(), MeshError> {
        self.closed.store(true, Ordering::SeqCst);
        Ok(())
    }
}

fn config() -> InstanceConfig {
    let mut config = InstanceConfig::new(
        meshvia_types::InstanceId::new("bridge-test").unwrap(),
        NetworkId::from_bytes(NETWORK),
        Some(DeviceId::from_bytes([7; 32])),
        "MeshVia Bridge Test",
    );
    config.addresses = vec![
        TunAddress {
            address: "10.213.77.1".parse().unwrap(),
            prefix_len: 24,
        },
        TunAddress {
            address: "fd7d:213:77::1".parse().unwrap(),
            prefix_len: 64,
        },
    ];
    config.mtu = 1280;
    config.packet_queue_capacity = 8;
    config.start_timeout = Duration::from_secs(1);
    config.stop_timeout = Duration::from_secs(1);
    config
}

fn policy() -> PacketPolicy {
    PacketPolicy::new(
        NetworkId::from_bytes(NETWORK),
        DeviceId::from_bytes(PEER),
        vec![
            "10.213.77.1".parse().unwrap(),
            "fd7d:213:77::1".parse().unwrap(),
        ],
        vec![
            "10.213.77.2".parse().unwrap(),
            "fd7d:213:77::2".parse().unwrap(),
        ],
        1280,
    )
    .unwrap()
}

fn echo(source: &str, destination: &str) -> Vec<u8> {
    let source: IpAddr = source.parse().unwrap();
    let destination: IpAddr = destination.parse().unwrap();
    let family = if source.is_ipv4() {
        meshvia_types::IpFamily::V4
    } else {
        meshvia_types::IpFamily::V6
    };
    packet::build_echo_request(family, source, destination, 3, 1, b"MESHVIA-BRIDGE")
        .unwrap()
        .packet
}

async fn wait_until<F: FnMut() -> bool>(mut predicate: F) {
    for _ in 0..100 {
        if predicate() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("condition was not met in time");
}

async fn wait_for_drop(
    runtime: &MeshRuntime,
    events: &mut broadcast::Receiver<meshvia_types::RuntimeEvent>,
) {
    for _ in 0..100 {
        if runtime.snapshot().metrics.packet_drops > 0 {
            return;
        }
        let _ = tokio::time::timeout(Duration::from_millis(20), events.recv()).await;
    }
    panic!("no packet was dropped");
}

#[tokio::test]
async fn tun_packets_reach_the_authenticated_transport() {
    let host = Arc::new(SimulatedHost::new());
    host.set_echo_responder(false);
    let dynamic: Arc<dyn NetworkHost> = host.clone();
    let (transport, sent, _inbound) = FakeTransport::new();
    let runtime = Arc::new(MeshRuntime::new(config()).unwrap());
    runtime
        .start_with_transport(dynamic, Box::new(transport), policy())
        .await
        .unwrap();
    let packet = echo("10.213.77.1", "10.213.77.2");
    assert!(host.inject_inbound(packet.clone()));
    wait_until(|| !sent.lock().unwrap().is_empty()).await;
    assert_eq!(sent.lock().unwrap()[0], packet);
    wait_until(|| runtime.snapshot().metrics.packets_in == 1).await;
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn peer_packets_are_written_only_after_policy_validation() {
    let host = Arc::new(SimulatedHost::new());
    host.set_echo_responder(false);
    let dynamic: Arc<dyn NetworkHost> = host.clone();
    let (transport, _sent, inbound) = FakeTransport::new();
    let runtime = Arc::new(MeshRuntime::new(config()).unwrap());
    let mut events = runtime.subscribe();
    runtime
        .start_with_transport(dynamic, Box::new(transport), policy())
        .await
        .unwrap();

    let valid = echo("10.213.77.2", "10.213.77.1");
    inbound.send(valid.clone()).unwrap();
    wait_until(|| host.outbound_count() >= 1).await;
    assert_eq!(host.outbound_packets()[0], valid);

    let spoofed = echo("10.213.77.99", "10.213.77.1");
    inbound.send(spoofed).unwrap();
    wait_for_drop(&runtime, &mut events).await;
    assert_eq!(host.outbound_count(), 1);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn spoofed_local_source_is_dropped_before_the_transport() {
    let host = Arc::new(SimulatedHost::new());
    host.set_echo_responder(false);
    let dynamic: Arc<dyn NetworkHost> = host.clone();
    let (transport, sent, _inbound) = FakeTransport::new();
    let runtime = Arc::new(MeshRuntime::new(config()).unwrap());
    let mut events = runtime.subscribe();
    runtime
        .start_with_transport(dynamic, Box::new(transport), policy())
        .await
        .unwrap();
    assert!(host.inject_inbound(echo("10.213.77.99", "10.213.77.2")));
    wait_for_drop(&runtime, &mut events).await;
    assert!(sent.lock().unwrap().is_empty());
    assert_eq!(runtime.snapshot().metrics.packets_in, 0);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn transport_failure_fails_the_runtime() {
    let host = Arc::new(SimulatedHost::new());
    host.set_echo_responder(false);
    let dynamic: Arc<dyn NetworkHost> = host.clone();
    let (transport, _sent, _inbound) = FakeTransport::new();
    transport.fail_send.store(true, Ordering::SeqCst);
    let runtime = Arc::new(MeshRuntime::new(config()).unwrap());
    runtime
        .start_with_transport(dynamic, Box::new(transport), policy())
        .await
        .unwrap();
    assert!(host.inject_inbound(echo("10.213.77.1", "10.213.77.2")));
    wait_until(|| runtime.state() == RuntimeState::Failed).await;
    let error = runtime.snapshot().last_error.unwrap();
    assert_eq!(error.code, ErrorCode::PlatformIo);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn mismatched_identity_or_mtu_fails_before_the_tunnel_opens() {
    let host = Arc::new(SimulatedHost::new());
    let dynamic: Arc<dyn NetworkHost> = host.clone();
    let (transport, _sent, _inbound) = FakeTransport::new();
    let mut wrong = policy();
    wrong.peer_device = DeviceId::from_bytes([8; 32]);
    let runtime = Arc::new(MeshRuntime::new(config()).unwrap());
    let error = runtime
        .start_with_transport(dynamic.clone(), Box::new(transport), wrong)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidConfiguration);
    assert_eq!(runtime.state(), RuntimeState::Created);

    let (transport, _sent, _inbound) = FakeTransport::new();
    let mut too_small = policy();
    too_small.mtu = 1200;
    let runtime = Arc::new(MeshRuntime::new(config()).unwrap());
    let error = runtime
        .start_with_transport(dynamic, Box::new(transport), too_small)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidMtu);
    assert_eq!(host.tun_open_count(), 0);
}

#[tokio::test]
async fn self_test_is_rejected_in_bridge_mode() {
    let host = Arc::new(SimulatedHost::new());
    host.set_echo_responder(false);
    let dynamic: Arc<dyn NetworkHost> = host.clone();
    let (transport, _sent, _inbound) = FakeTransport::new();
    let runtime = Arc::new(MeshRuntime::new(config()).unwrap());
    runtime
        .start_with_transport(dynamic, Box::new(transport), policy())
        .await
        .unwrap();
    let error = runtime.run_self_test(IpFamily::V4).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::UnsupportedPacket);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn bridge_mode_still_reports_network_change_events() {
    let host = Arc::new(SimulatedHost::new());
    host.set_echo_responder(false);
    let dynamic: Arc<dyn NetworkHost> = host.clone();
    let (transport, _sent, _inbound) = FakeTransport::new();
    let runtime = Arc::new(MeshRuntime::new(config()).unwrap());
    let mut events = runtime.subscribe();
    runtime
        .start_with_transport(dynamic, Box::new(transport), policy())
        .await
        .unwrap();
    host.push_network_change(NetworkChangeKind::InterfaceChanged, 3);
    for _ in 0..50 {
        match tokio::time::timeout(Duration::from_millis(50), events.recv()).await {
            Ok(Ok(event)) => {
                if matches!(
                    event.kind,
                    meshvia_types::RuntimeEventKind::NetworkChanged { .. }
                ) {
                    runtime.stop().await.unwrap();
                    return;
                }
            }
            Ok(Err(_)) => break,
            Err(_) => {}
        }
    }
    panic!("network change event was not emitted");
}
