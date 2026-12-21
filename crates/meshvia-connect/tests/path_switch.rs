use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::SigningKey;
use meshvia_connect::candidates::Candidate;
use meshvia_connect::connection::{
    establish, ConnectionConfig, ConnectionSession, PathKind, Role, TransportKind, TransportPolicy,
};
use meshvia_connect::control::RelayTicketBody;
use meshvia_connect::identity::DeviceIdentity;
use meshvia_connect::relay::{
    RelayAck, RelayData, RelayRegistration, RELAY_DATA_MAGIC, RELAY_REGISTER_MAGIC,
};
use meshvia_connect::wire::{random_token_hex, SessionId, SignedByController, P1_WIRE_VERSION};
use meshvia_types::NetworkId;
use tokio::net::UdpSocket;

#[derive(Default)]
struct DropFlags {
    direct: AtomicBool,
    relay: AtomicBool,
    reset: AtomicUsize,
}

/// Two-slot opaque relay used only by this test. It verifies the same
/// controller ticket and device registration signatures as the service relay,
/// then forwards raw P1 frames.
async fn spawn_relay(
    controller_public: [u8; 32],
    drop: Arc<DropFlags>,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let address = socket.local_addr().unwrap();
    let task = tokio::spawn({
        let socket = socket.clone();
        async move {
            let mut slots: [Option<(SocketAddr, [u8; 32], SessionId)>; 2] = [None, None];
            let mut reset_generation = 0usize;
            let mut buffer = vec![0u8; 4096];
            loop {
                let Ok((length, from)) = socket.recv_from(&mut buffer).await else {
                    continue;
                };
                let generation = drop.reset.load(Ordering::SeqCst);
                if generation != reset_generation {
                    // Model a relay process restart: the socket survives, the
                    // in-memory slot table does not.
                    reset_generation = generation;
                    slots = [None, None];
                }
                let bytes = &buffer[..length];
                if bytes.starts_with(RELAY_REGISTER_MAGIC) {
                    let Ok(registration) = RelayRegistration::decode(bytes) else {
                        continue;
                    };
                    if registration
                        .ticket
                        .verify(
                            Some(&controller_public),
                            meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
                        )
                        .is_err()
                        || registration
                            .verify_device_signature(&registration.ticket.body)
                            .is_err()
                    {
                        continue;
                    }
                    let body = &registration.ticket.body;
                    let Ok(token) = hex::decode(&body.relay_token) else {
                        continue;
                    };
                    let Ok(token): Result<[u8; 32], _> = token.try_into() else {
                        continue;
                    };
                    let slot = body.slot as usize;
                    slots[slot] = Some((from, token, body.session_id));
                    let peer_ready = slots[1 - slot].is_some();
                    let ack = RelayAck {
                        version: P1_WIRE_VERSION,
                        session_id: body.session_id,
                        slot: body.slot,
                        peer_ready,
                        ticket_generation: body.ticket_generation,
                        expires_at_ms: body.expires_at_ms,
                        registration_ack: true,
                        peer_udp_endpoint: slots[1 - slot]
                            .as_ref()
                            .map(|(address, _, _)| address.to_string()),
                    }
                    .encode()
                    .unwrap();
                    let _ = socket.send_to(&ack, from).await;
                    // Mirror the service relay: tell the already-registered
                    // peer that its counterpart is now ready. This is a notice,
                    // not an acknowledgement of the peer's own registration.
                    if let Some((peer, _, _)) = &slots[1 - slot] {
                        let notice = RelayAck {
                            version: P1_WIRE_VERSION,
                            session_id: body.session_id,
                            slot: (1 - slot) as u8,
                            peer_ready: true,
                            ticket_generation: body.ticket_generation,
                            expires_at_ms: body.expires_at_ms,
                            registration_ack: false,
                            peer_udp_endpoint: Some(from.to_string()),
                        }
                        .encode()
                        .unwrap();
                        let _ = socket.send_to(&notice, peer).await;
                    }
                } else if bytes.starts_with(RELAY_DATA_MAGIC) {
                    if drop.relay.load(Ordering::SeqCst) {
                        continue;
                    }
                    let Ok(data) = RelayData::decode(bytes) else {
                        continue;
                    };
                    let Some(sender) = slots.iter().position(|slot| {
                        slot.as_ref()
                            .map(|(address, token, session)| {
                                *address == from
                                    && *token == data.token
                                    && *session == data.session_id
                            })
                            .unwrap_or(false)
                    }) else {
                        continue;
                    };
                    if let Some((target, _, _)) = &slots[1 - sender] {
                        let _ = socket.send_to(&data.payload, target).await;
                    }
                }
            }
        }
    });
    (address, task)
}

struct DirectProxy {
    a_side: SocketAddr,
    b_side: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for DirectProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn spawn_direct_proxy(drop: Arc<DropFlags>) -> DirectProxy {
    let p_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let p_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let a_side = p_a.local_addr().unwrap();
    let b_side = p_b.local_addr().unwrap();
    let peer_a = Arc::new(tokio::sync::Mutex::new(None::<SocketAddr>));
    let peer_b = Arc::new(tokio::sync::Mutex::new(None::<SocketAddr>));
    let task_drop = drop.clone();
    let task = tokio::spawn(async move {
        let mut a_buffer = vec![0u8; 4096];
        let mut b_buffer = vec![0u8; 4096];
        loop {
            tokio::select! {
                received = p_a.recv_from(&mut a_buffer) => {
                    let Ok((length, from)) = received else { continue };
                    *peer_a.lock().await = Some(from);
                    if task_drop.direct.load(Ordering::SeqCst) { continue; }
                    if let Some(target) = *peer_b.lock().await {
                        let _ = p_b.send_to(&a_buffer[..length], target).await;
                    }
                }
                received = p_b.recv_from(&mut b_buffer) => {
                    let Ok((length, from)) = received else { continue };
                    *peer_b.lock().await = Some(from);
                    if task_drop.direct.load(Ordering::SeqCst) { continue; }
                    if let Some(target) = *peer_a.lock().await {
                        let _ = p_a.send_to(&b_buffer[..length], target).await;
                    }
                }
            }
        }
    });
    DirectProxy {
        a_side,
        b_side,
        task,
    }
}

fn ticket(
    key: &SigningKey,
    identity: &DeviceIdentity,
    network: NetworkId,
    session: SessionId,
    token: &str,
    relay: SocketAddr,
    slot: u8,
) -> SignedByController<RelayTicketBody> {
    SignedByController::sign(
        RelayTicketBody {
            version: P1_WIRE_VERSION,
            network_id: network,
            session_id: session,
            relay_token: token.to_owned(),
            relay_endpoint: relay.to_string(),
            relay_wss_url: None,
            device_id: identity.device_id(),
            device_public: hex::encode(identity.identity_public()),
            slot,
            expires_at_ms: meshvia_connect::wire::now_ms() + 60_000,
            ticket_generation: 1,
        },
        meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
        60_000,
        key,
    )
    .unwrap()
}

async fn establish_with_both_paths(
    drops: Arc<DropFlags>,
) -> (
    ConnectionSession,
    ConnectionSession,
    DirectProxy,
    tokio::task::JoinHandle<()>,
) {
    let controller_key = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller_key.verifying_key().to_bytes();
    let (relay_address, relay_task) = spawn_relay(controller_public, drops.clone()).await;
    let proxy = spawn_direct_proxy(drops.clone()).await;

    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Path A");
    let record_b = identity_b.record("Path B");
    let network = NetworkId::from_bytes([44; 16]);
    let session = SessionId::random();
    let relay_token = random_token_hex();
    let token = random_token_hex();
    let slots = if identity_a.device_id() < identity_b.device_id() {
        (0u8, 1u8)
    } else {
        (1u8, 0u8)
    };
    let ticket_a = ticket(
        &controller_key,
        &identity_a,
        network,
        session,
        &relay_token,
        relay_address,
        slots.0,
    );
    let ticket_b = ticket(
        &controller_key,
        &identity_b,
        network,
        session,
        &relay_token,
        relay_address,
        slots.1,
    );

    let socket_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let socket_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a,
        record_b,
        network,
        session,
        token.clone(),
        socket_a,
    );
    initiator.peer_candidates = vec![Candidate::host(proxy.a_side, "proxy-a", 100)];
    initiator.relay_ticket = Some(ticket_a);
    initiator.direct_timeout = Duration::from_secs(5);
    initiator.relay_timeout = Duration::from_secs(5);

    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b,
        record_a,
        network,
        session,
        token,
        socket_b,
    );
    responder.peer_candidates = vec![Candidate::host(proxy.b_side, "proxy-b", 100)];
    responder.relay_ticket = Some(ticket_b);
    responder.overall_timeout = Duration::from_secs(8);

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let a = establish(initiator).await.expect("initiator establish");
    let mut b = responder_task.await.unwrap().expect("responder establish");
    let mut a = a;
    assert_eq!(a.path(), PathKind::Direct);
    assert_eq!(b.path(), PathKind::Direct);
    a.send_data(1, b"direct".to_vec()).await.unwrap();
    assert_eq!(
        b.recv_data(Duration::from_secs(2)).await.unwrap().payload,
        b"direct"
    );
    (a, b, proxy, relay_task)
}

/// Establishes both peers directly over the UDP relay, without any direct
/// candidate. This matches `--no-direct` fault runs where relay recovery
/// cannot be masked by a direct path switch.
async fn establish_relay_only(
    drops: Arc<DropFlags>,
) -> (
    ConnectionSession,
    ConnectionSession,
    tokio::task::JoinHandle<()>,
) {
    let controller_key = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller_key.verifying_key().to_bytes();
    let (relay_address, relay_task) = spawn_relay(controller_public, drops).await;

    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Path A");
    let record_b = identity_b.record("Path B");
    let network = NetworkId::from_bytes([55; 16]);
    let session = SessionId::random();
    let relay_token = random_token_hex();
    let token = random_token_hex();
    let slots = if identity_a.device_id() < identity_b.device_id() {
        (0u8, 1u8)
    } else {
        (1u8, 0u8)
    };
    let ticket_a = ticket(
        &controller_key,
        &identity_a,
        network,
        session,
        &relay_token,
        relay_address,
        slots.0,
    );
    let ticket_b = ticket(
        &controller_key,
        &identity_b,
        network,
        session,
        &relay_token,
        relay_address,
        slots.1,
    );

    let socket_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let socket_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a,
        record_b,
        network,
        session,
        token.clone(),
        socket_a,
    );
    initiator.relay_ticket = Some(ticket_a);
    initiator.overall_timeout = Duration::from_secs(8);

    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b,
        record_a,
        network,
        session,
        token,
        socket_b,
    );
    responder.relay_ticket = Some(ticket_b);
    responder.overall_timeout = Duration::from_secs(8);

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let a = establish(initiator).await.expect("initiator establish");
    let b = responder_task.await.unwrap().expect("responder establish");
    (a, b, relay_task)
}

#[tokio::test]
async fn session_falls_back_to_relay_and_recovers_direct_path() {
    let drops = Arc::new(DropFlags::default());
    let (mut a, mut b, _proxy, relay_task) = establish_with_both_paths(drops.clone()).await;

    // Direct path dies. Three consecutive ping failures trigger a rekey over
    // the already-registered relay path; the new epoch is the switch point.
    drops.direct.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        let _ = a.ping(Duration::from_millis(200)).await;
    }
    for _ in 0..20 {
        if a.path() == PathKind::Relayed && b.path() == PathKind::Relayed {
            break;
        }
        let _ = tokio::join!(
            a.ping(Duration::from_millis(300)),
            b.ping(Duration::from_millis(300))
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(a.path(), PathKind::Relayed, "a status {:?}", a.status());
    assert_eq!(b.path(), PathKind::Relayed, "b status {:?}", b.status());
    assert!(a.status().path_switches >= 1);
    a.send_data(2, b"over-relay".to_vec()).await.unwrap();
    assert_eq!(
        b.recv_data(Duration::from_secs(2)).await.unwrap().payload,
        b"over-relay"
    );

    // Relay dies, direct comes back. The session uses its remembered direct
    // address and the same authenticated rekey mechanism to move back.
    drops.relay.store(true, Ordering::SeqCst);
    drops.direct.store(false, Ordering::SeqCst);
    for _ in 0..3 {
        let _ = a.ping(Duration::from_millis(200)).await;
    }
    for _ in 0..20 {
        if a.path() == PathKind::Direct && b.path() == PathKind::Direct {
            break;
        }
        let _ = tokio::join!(
            a.ping(Duration::from_millis(300)),
            b.ping(Duration::from_millis(300))
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(a.path(), PathKind::Direct, "a status {:?}", a.status());
    assert_eq!(b.path(), PathKind::Direct, "b status {:?}", b.status());
    assert!(a.status().path_switches >= 2);
    a.send_data(3, b"back-direct".to_vec()).await.unwrap();
    assert_eq!(
        b.recv_data(Duration::from_secs(2)).await.unwrap().payload,
        b"back-direct"
    );

    relay_task.abort();
}

/// A relay restart wipes its in-memory slot table. The peer that only receives
/// must still refresh its UDP registration, otherwise it stays unregistered
/// until its next ticket renewal and the sender times out.
#[tokio::test]
async fn udp_relay_restart_recovers_both_registrations_without_renewal() {
    let drops = Arc::new(DropFlags::default());
    let (mut a, mut b, relay_task) = establish_relay_only(drops.clone()).await;
    assert_eq!(a.path(), PathKind::Relayed, "a status {:?}", a.status());
    assert_eq!(b.path(), PathKind::Relayed, "b status {:?}", b.status());

    drops.reset.fetch_add(1, Ordering::SeqCst);

    // Drive both sessions the way the node loops do: the initiator pings, the
    // responder only waits for data. The periodic registration refresh must
    // re-register the silent responder within one interval.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut sequence = 100;
    let mut delivered = false;
    while tokio::time::Instant::now() < deadline {
        let _ = tokio::join!(
            a.ping(Duration::from_millis(500)),
            b.recv_data(Duration::from_millis(500))
        );
        a.send_data(sequence, b"after-relay-restart".to_vec())
            .await
            .unwrap();
        sequence += 1;
        if let Ok(message) = b.recv_data(Duration::from_secs(1)).await {
            if message.payload == b"after-relay-restart" {
                delivered = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        delivered,
        "relay data did not recover after restart; a={:?} b={:?}",
        a.status(),
        b.status()
    );
    relay_task.abort();
}

/// A diagnostic that pins UDP relay must not be silently satisfied by a direct
/// path, even when both peers have working direct candidates. The reported
/// actual transport must come from the live route.
#[tokio::test]
async fn udp_relay_only_policy_uses_the_relay_despite_working_direct_candidates() {
    let drops = Arc::new(DropFlags::default());
    let controller_key = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller_key.verifying_key().to_bytes();
    let (relay_address, relay_task) = spawn_relay(controller_public, drops.clone()).await;
    let proxy = spawn_direct_proxy(drops).await;

    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Policy A");
    let record_b = identity_b.record("Policy B");
    let network = NetworkId::from_bytes([56; 16]);
    let session = SessionId::random();
    let relay_token = random_token_hex();
    let token = random_token_hex();
    let slots = if identity_a.device_id() < identity_b.device_id() {
        (0u8, 1u8)
    } else {
        (1u8, 0u8)
    };
    let ticket_a = ticket(
        &controller_key,
        &identity_a,
        network,
        session,
        &relay_token,
        relay_address,
        slots.0,
    );
    let ticket_b = ticket(
        &controller_key,
        &identity_b,
        network,
        session,
        &relay_token,
        relay_address,
        slots.1,
    );

    let socket_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let socket_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a,
        record_b,
        network,
        session,
        token.clone(),
        socket_a,
    );
    initiator.peer_candidates = vec![Candidate::host(proxy.a_side, "proxy-a", 100)];
    initiator.relay_ticket = Some(ticket_a);
    initiator.transport_policy = TransportPolicy::UdpRelayOnly;
    initiator.direct_timeout = Duration::from_secs(5);

    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b,
        record_a,
        network,
        session,
        token,
        socket_b,
    );
    responder.peer_candidates = vec![Candidate::host(proxy.b_side, "proxy-b", 100)];
    responder.relay_ticket = Some(ticket_b);
    responder.transport_policy = TransportPolicy::UdpRelayOnly;
    responder.overall_timeout = Duration::from_secs(8);

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let mut a = establish(initiator).await.expect("relay-only initiator");
    let mut b = responder_task.await.unwrap().expect("relay-only responder");

    assert_eq!(a.path(), PathKind::Relayed);
    assert_eq!(b.path(), PathKind::Relayed);
    assert_eq!(a.actual_transport(), TransportKind::UdpRelay);
    assert_eq!(b.actual_transport(), TransportKind::UdpRelay);
    assert_eq!(
        a.status().requested_transport,
        TransportPolicy::UdpRelayOnly
    );
    assert_eq!(a.status().actual_transport, TransportKind::UdpRelay);

    a.send_data(1, b"pinned-relay".to_vec()).await.unwrap();
    assert_eq!(
        b.recv_data(Duration::from_secs(2)).await.unwrap().payload,
        b"pinned-relay"
    );
    relay_task.abort();
    proxy.task.abort();
}

/// Direct-only is not "prefer direct". With a valid relay ticket and no direct
/// candidates it must fail instead of billing a relayed session as direct.
#[tokio::test]
async fn direct_only_policy_fails_instead_of_falling_back_to_a_valid_relay() {
    let controller_key = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller_key.verifying_key().to_bytes();
    let (relay_address, relay_task) =
        spawn_relay(controller_public, Arc::new(DropFlags::default())).await;

    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Direct Only");
    let record_b = identity_b.record("Peer");
    let network = NetworkId::from_bytes([57; 16]);
    let session = SessionId::random();
    let relay_token = random_token_hex();
    let token = random_token_hex();
    let ticket = ticket(
        &controller_key,
        &identity_a,
        network,
        session,
        &relay_token,
        relay_address,
        0,
    );
    let _record_a = record_a;
    let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a,
        record_b,
        network,
        session,
        token,
        socket,
    );
    initiator.relay_ticket = Some(ticket);
    initiator.transport_policy = TransportPolicy::DirectOnly;
    initiator.direct_timeout = Duration::from_millis(250);

    let error = establish(initiator)
        .await
        .expect_err("direct-only must not establish over the relay");
    assert_eq!(error.code, meshvia_types::ErrorCode::ConnectionTimeout);
    relay_task.abort();
}

/// A pinned WSS session with a UDP-only ticket fails before any handshake; it
/// must not quietly use the UDP relay.
#[tokio::test]
async fn wss_only_policy_requires_a_wss_endpoint() {
    let controller_key = SigningKey::generate(&mut meshvia_connect::os_rng());
    let identity = Arc::new(DeviceIdentity::generate());
    let peer = Arc::new(DeviceIdentity::generate()).record("Peer");
    let network = NetworkId::from_bytes([58; 16]);
    let session = SessionId::random();
    let token = random_token_hex();
    let relay_token = random_token_hex();
    let relay = "127.0.0.1:9".parse().unwrap();
    let ticket = ticket(
        &controller_key,
        &identity,
        network,
        session,
        &relay_token,
        relay,
        0,
    );
    let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let mut config = ConnectionConfig::new(
        Role::Initiator,
        identity,
        peer,
        network,
        session,
        token,
        socket,
    );
    config.relay_ticket = Some(ticket);
    config.transport_policy = TransportPolicy::WssOnly;

    let error = establish(config)
        .await
        .expect_err("wss-only without a WSS URL must fail");
    assert_eq!(error.code, meshvia_types::ErrorCode::RelayUnavailable);
}
