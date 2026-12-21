use meshvia_core::packet;
use meshvia_core::{InstanceConfig, InstanceManager, MeshRuntime};
use meshvia_platform::{Capabilities, NetworkHost, Route, TunAddress, VpnPermissionStatus};
use meshvia_testkit::SimulatedHost;
use meshvia_types::{
    DeviceId, ErrorCode, InstanceId, IpFamily, NetworkChangeKind, NetworkId, RuntimeEvent,
    RuntimeEventKind, RuntimeState,
};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::time::timeout;

fn config(instance: &str) -> InstanceConfig {
    let mut config = InstanceConfig::new(
        InstanceId::new(instance).unwrap(),
        NetworkId::from_bytes([9; 16]),
        Some(DeviceId::from_bytes([4; 32])),
        "MeshVia Test",
    );
    config.addresses = vec![
        TunAddress {
            address: IpAddr::V4("10.88.0.1".parse().unwrap()),
            prefix_len: 24,
        },
        TunAddress {
            address: IpAddr::V6("fd88::1".parse().unwrap()),
            prefix_len: 64,
        },
    ];
    config.routes = vec![
        Route {
            destination: IpAddr::V4("10.88.0.0".parse().unwrap()),
            prefix_len: 24,
        },
        Route {
            destination: IpAddr::V6("fd88::".parse().unwrap()),
            prefix_len: 64,
        },
    ];
    config.dns_servers = vec!["10.88.0.53".parse().unwrap()];
    config.packet_queue_capacity = 4;
    config.start_timeout = Duration::from_secs(1);
    config.stop_timeout = Duration::from_secs(1);
    config.selftest_timeout = Duration::from_millis(500);
    config
}

fn host() -> (Arc<SimulatedHost>, Arc<dyn NetworkHost>) {
    let host = Arc::new(SimulatedHost::new());
    let dynamic: Arc<dyn NetworkHost> = host.clone();
    (host, dynamic)
}

fn as_dynamic(host: &Arc<SimulatedHost>) -> Arc<dyn NetworkHost> {
    host.clone()
}

async fn wait_for<F>(
    receiver: &mut broadcast::Receiver<RuntimeEvent>,
    mut predicate: F,
) -> RuntimeEvent
where
    F: FnMut(&RuntimeEvent) -> bool,
{
    timeout(Duration::from_secs(3), async {
        loop {
            match receiver.recv().await {
                Ok(event) => {
                    if predicate(&event) {
                        return event;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => panic!("event channel closed"),
            }
        }
    })
    .await
    .expect("timed out waiting for runtime event")
}

async fn wait_for_state(
    receiver: &mut broadcast::Receiver<RuntimeEvent>,
    target: RuntimeState,
) -> RuntimeEvent {
    wait_for(
        receiver,
        |event| matches!(&event.kind, RuntimeEventKind::StateChanged { to, .. } if *to == target),
    )
    .await
}

#[tokio::test]
async fn lifecycle_reaches_running_and_releases_real_host_resources() {
    let runtime = Arc::new(MeshRuntime::new(config("lifecycle")).unwrap());
    let (host, dynamic) = host();
    let mut events = runtime.subscribe();

    let generation = runtime.start(dynamic).await.unwrap();
    assert_eq!(generation, 1);
    wait_for_state(&mut events, RuntimeState::Running).await;
    assert_eq!(runtime.state(), RuntimeState::Running);

    let second = runtime.start(as_dynamic(&host)).await;
    assert_eq!(second.unwrap_err().code, ErrorCode::AlreadyRunning);

    runtime.stop().await.unwrap();
    wait_for_state(&mut events, RuntimeState::Stopped).await;
    assert_eq!(runtime.state(), RuntimeState::Stopped);
    assert_eq!(host.closed_count(), 1);
    assert_eq!(host.route_revert_count(), 1);
    assert_eq!(host.dns_revert_count(), 1);
    assert_eq!(host.tun_open_count(), 1);
    let order = host.lifecycle_order();
    let last_revert = order
        .iter()
        .rposition(|entry| *entry == "lease_revert")
        .expect("leases were reverted");
    let close = order
        .iter()
        .position(|entry| *entry == "tun_close")
        .expect("tunnel was closed");
    assert!(
        last_revert < close,
        "routes/DNS must be reverted before closing the tunnel: {order:?}"
    );
    assert!(!runtime.is_generation_current(0));
    assert!(runtime.is_generation_current(1));

    // Stop is idempotent after a clean stop.
    runtime.stop().await.unwrap();
    assert_eq!(runtime.state(), RuntimeState::Stopped);
    assert_eq!(
        runtime.run_self_test(IpFamily::V4).await.unwrap_err().code,
        ErrorCode::NotRunning
    );
}

#[tokio::test]
async fn concurrent_start_attempts_are_serialized() {
    let runtime = Arc::new(MeshRuntime::new(config("concurrent")).unwrap());
    let (_host, dynamic) = host();
    let (first, second) = tokio::join!(runtime.start(dynamic.clone()), runtime.start(dynamic));
    let successes = usize::from(first.is_ok()) + usize::from(second.is_ok());
    assert_eq!(successes, 1, "exactly one concurrent start may win");
    let failure = first.err().or_else(|| second.err()).unwrap();
    assert_eq!(failure.code, ErrorCode::AlreadyRunning);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn missing_capability_and_permission_fail_before_any_transition() {
    let runtime = MeshRuntime::new(config("capability")).unwrap();
    let (host, dynamic) = host();
    host.set_capabilities(Capabilities {
        tun: false,
        ..host.capabilities()
    });
    let mut events = runtime.subscribe();
    let error = runtime.start(dynamic).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::TunUnsupported);
    assert_eq!(runtime.state(), RuntimeState::Created);
    assert!(events.try_recv().is_err());
    assert_eq!(host.tun_open_count(), 0);

    host.set_capabilities(Capabilities {
        tun: true,
        ipv4: true,
        ..host.capabilities()
    });
    host.set_permission(VpnPermissionStatus::Denied);
    let error = runtime.start(as_dynamic(&host)).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    assert_eq!(runtime.state(), RuntimeState::Created);
}

#[tokio::test]
async fn failed_start_reports_failed_and_can_be_restarted_with_a_new_generation() {
    let runtime = MeshRuntime::new(config("restart")).unwrap();
    let (host, dynamic) = host();
    host.set_open_tun_error(Some(ErrorCode::TunOpenFailed));
    let mut events = runtime.subscribe();

    let error = runtime.start(dynamic.clone()).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::TunOpenFailed);
    wait_for_state(&mut events, RuntimeState::Failed).await;
    assert_eq!(runtime.state(), RuntimeState::Failed);
    assert_eq!(runtime.generation(), 1);
    assert_eq!(
        runtime.snapshot().last_error.unwrap().code,
        ErrorCode::TunOpenFailed
    );

    host.set_open_tun_error(None);
    let generation = runtime.start(dynamic).await.unwrap();
    assert_eq!(generation, 2);
    assert!(!runtime.is_generation_current(1));
    assert!(runtime.is_generation_current(2));
    assert_eq!(runtime.state(), RuntimeState::Running);
    runtime.stop().await.unwrap();
    assert_eq!(runtime.state(), RuntimeState::Stopped);
}

#[tokio::test]
async fn start_timeout_is_a_real_timeout_and_leaves_a_failed_snapshot() {
    let mut config = config("timeout");
    config.start_timeout = Duration::from_millis(100);
    let runtime = MeshRuntime::new(config).unwrap();
    let (host, dynamic) = host();
    host.options().open_tun_delay = Duration::from_secs(5);

    let error = runtime.start(dynamic).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::StartTimeout);
    assert_eq!(runtime.state(), RuntimeState::Failed);
    assert_eq!(host.tun_open_count(), 0);
    runtime.stop().await.unwrap();
    assert_eq!(runtime.state(), RuntimeState::Stopped);
}

#[tokio::test]
async fn ipv4_and_ipv6_selftests_require_a_real_echo_round_trip() {
    let runtime = MeshRuntime::new(config("selftest")).unwrap();
    let (host, dynamic) = host();
    let mut events = runtime.subscribe();
    runtime.start(dynamic).await.unwrap();

    let v4 = runtime.run_self_test(IpFamily::V4).await.unwrap();
    assert!(v4.passed, "{v4:?}");
    assert!(v4.request_checksum_valid);
    assert_eq!(v4.reply_checksum_valid, Some(true));
    assert_eq!(v4.reply_len, Some(v4.request_len));
    assert!(v4.rtt_micros.is_some());

    let v6 = runtime.run_self_test(IpFamily::V6).await.unwrap();
    assert!(v6.passed, "{v6:?}");
    assert_eq!(v6.family, IpFamily::V6);

    wait_for(&mut events, |event| {
        matches!(&event.kind, RuntimeEventKind::SelfTestCompleted { report } if report.passed)
    })
    .await;
    assert_eq!(host.outbound_count(), 2);
    let outbound = host.outbound_packets();
    let v4 = packet::parse_packet(&outbound[0]).expect("IPv4 probe");
    let v6 = packet::parse_packet(&outbound[1]).expect("IPv6 probe");
    assert_ne!(v4.source, v4.destination);
    assert_ne!(v6.source, v6.destination);
    assert_eq!(v4.source, "10.88.0.2".parse::<IpAddr>().unwrap());
    assert_eq!(v4.destination, "10.88.0.1".parse::<IpAddr>().unwrap());
    assert_eq!(v6.source, "fd88::2".parse::<IpAddr>().unwrap());
    assert_eq!(v6.destination, "fd88::1".parse::<IpAddr>().unwrap());
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.metrics.selftests_passed, 2);
    assert_eq!(snapshot.metrics.selftests_failed, 0);
    assert_eq!(snapshot.state, RuntimeState::Running);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn selftest_without_an_os_reply_fails_with_typed_timeout() {
    let mut config = config("selftest-timeout");
    config.selftest_timeout = Duration::from_millis(200);
    let runtime = MeshRuntime::new(config).unwrap();
    let (host, dynamic) = host();
    host.set_echo_responder(false);
    runtime.start(dynamic).await.unwrap();

    let report = runtime.run_self_test(IpFamily::V4).await.unwrap();
    assert!(!report.passed);
    assert_eq!(report.error.unwrap().code, ErrorCode::SelfTestTimeout);
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.metrics.selftests_failed, 1);
    assert_eq!(snapshot.metrics.selftests_passed, 0);
    assert_eq!(runtime.state(), RuntimeState::Running);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn selftest_requires_the_configured_family() {
    let mut config = config("v4-only");
    config
        .addresses
        .retain(|address| address.family() == IpFamily::V4);
    config.routes.retain(|route| route.family() == IpFamily::V4);
    let runtime = MeshRuntime::new(config).unwrap();
    let (_host, dynamic) = host();
    runtime.start(dynamic).await.unwrap();
    let error = runtime.run_self_test(IpFamily::V6).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidConfiguration);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn bounded_outbound_queue_reports_backpressure_instead_of_blocking() {
    let mut config = config("backpressure");
    config.packet_queue_capacity = 1;
    let runtime = MeshRuntime::new(config).unwrap();
    let (host, dynamic) = host();
    host.set_echo_responder(false);
    host.set_write_delay(Duration::from_millis(400));
    runtime.start(dynamic).await.unwrap();

    let address: IpAddr = "10.88.0.1".parse().unwrap();
    let packet = packet::build_echo_request(IpFamily::V4, address, address, 11, 11, b"x")
        .unwrap()
        .packet;
    runtime.inject_outbound(packet.clone()).await.unwrap();
    host.wait_for_write_started(1).await;
    runtime.inject_outbound(packet.clone()).await.unwrap();
    let error = runtime.inject_outbound(packet).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Backpressure);
    assert_eq!(runtime.snapshot().metrics.outbound_backpressure, 1);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn oversized_outbound_packet_is_rejected_before_the_queue() {
    let runtime = MeshRuntime::new(config("oversize")).unwrap();
    let (_host, dynamic) = host();
    runtime.start(dynamic).await.unwrap();
    let error = runtime.inject_outbound(vec![0u8; 2000]).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::PacketTooLong);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn a_host_read_failure_transitions_to_failed_and_stop_then_cleans_up() {
    let runtime = MeshRuntime::new(config("read-failure")).unwrap();
    let (host, dynamic) = host();
    host.set_fail_read_after(Some(1));
    let mut events = runtime.subscribe();
    runtime.start(dynamic).await.unwrap();

    let address: IpAddr = "10.88.0.1".parse().unwrap();
    let packet = packet::build_echo_request(IpFamily::V4, address, address, 3, 3, b"x")
        .unwrap()
        .packet;
    assert!(host.inject_inbound(packet));
    wait_for_state(&mut events, RuntimeState::Failed).await;
    let snapshot = runtime.snapshot();
    assert_eq!(snapshot.state, RuntimeState::Failed);
    assert_eq!(snapshot.last_error.unwrap().code, ErrorCode::PlatformIo);

    runtime.stop().await.unwrap();
    assert_eq!(runtime.state(), RuntimeState::Stopped);
    assert_eq!(host.closed_count(), 1);
}

#[tokio::test]
async fn network_changes_are_typed_events_and_do_not_restart_the_instance() {
    let runtime = MeshRuntime::new(config("network-change")).unwrap();
    let (host, dynamic) = host();
    let mut events = runtime.subscribe();
    let generation = runtime.start(dynamic).await.unwrap();
    host.push_network_change(NetworkChangeKind::InterfaceChanged, 3);
    let event = wait_for(&mut events, |event| {
        matches!(event.kind, RuntimeEventKind::NetworkChanged { .. })
    })
    .await;
    assert_eq!(event.generation, generation);
    match event.kind {
        RuntimeEventKind::NetworkChanged { change } => {
            assert_eq!(change.kind, NetworkChangeKind::InterfaceChanged);
            assert_eq!(change.interface_count, 3);
            assert_eq!(change.path_generation, 1);
        }
        _ => unreachable!(),
    }
    assert_eq!(runtime.state(), RuntimeState::Running);
    assert_eq!(runtime.generation(), generation);
    runtime.stop().await.unwrap();
}

#[tokio::test]
async fn failed_lease_revert_is_reported_and_never_claims_a_clean_stop() {
    let runtime = MeshRuntime::new(config("revert-failure")).unwrap();
    let (host, dynamic) = host();
    host.set_fail_lease_revert(true);
    runtime.start(dynamic).await.unwrap();

    let error = runtime.stop().await.unwrap_err();
    assert_eq!(error.code, ErrorCode::RouteRevertFailed);
    assert_eq!(runtime.state(), RuntimeState::Failed);
    assert!(runtime.snapshot().last_error.is_some());

    // A second stop has no leases left and can reach a clean terminal state.
    runtime.stop().await.unwrap();
    assert_eq!(runtime.state(), RuntimeState::Stopped);
}

#[tokio::test]
async fn manager_keeps_instance_state_isolated_and_removal_stops_the_instance() {
    let manager = InstanceManager::new();
    let first = manager.create(config("first")).unwrap();
    let second = manager.create(config("second")).unwrap();
    assert!(manager.create(config("first")).is_err());
    assert_eq!(manager.ids().len(), 2);
    assert_eq!(manager.snapshots().len(), 2);

    let (_host_a, host_a) = host();
    let (_host_b, host_b) = host();
    first.start(host_a).await.unwrap();
    second.start(host_b).await.unwrap();
    assert_eq!(first.state(), RuntimeState::Running);
    assert_eq!(second.state(), RuntimeState::Running);
    assert_eq!(first.generation(), 1);
    assert_eq!(second.generation(), 1);

    first.stop().await.unwrap();
    assert_eq!(first.state(), RuntimeState::Stopped);
    assert_eq!(second.state(), RuntimeState::Running);
    assert_eq!(manager.snapshots().len(), 2);

    manager
        .remove(&InstanceId::new("second").unwrap())
        .await
        .unwrap();
    assert_eq!(second.state(), RuntimeState::Stopped);
    assert_eq!(manager.ids().len(), 1);
    manager.stop_all().await;
}
