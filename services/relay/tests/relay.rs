use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::SigningKey;
use meshvia_connect::control::RelayTicketBody;
use meshvia_connect::identity::DeviceIdentity;
use meshvia_connect::relay::{RelayAck, RelayData, RelayRegistration, MAX_RELAY_DATA};
use meshvia_connect::wire::{random_token_hex, SessionId, SignedByController, P1_WIRE_VERSION};
use meshvia_relay::Relay;
use meshvia_types::NetworkId;
use tokio::net::UdpSocket;

async fn recv(socket: &UdpSocket) -> Option<Vec<u8>> {
    let mut buffer = vec![0u8; 4096];
    match tokio::time::timeout(Duration::from_secs(1), socket.recv_from(&mut buffer)).await {
        Ok(Ok((length, _))) => Some(buffer[..length].to_vec()),
        _ => None,
    }
}

#[tokio::test]
async fn relay_registers_two_devices_and_forwards_opaque_payloads() {
    let controller_key = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller_key.verifying_key().to_bytes();
    let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let relay_address = relay_socket.local_addr().unwrap();
    let relay = Relay::new(controller_public);
    let served = relay.clone();
    let relay_task = tokio::spawn(async move { served.serve_udp(relay_socket).await });

    let identity_a = DeviceIdentity::generate();
    let identity_b = DeviceIdentity::generate();
    let session_id = SessionId::random();
    let relay_token = random_token_hex();
    let network = NetworkId::from_bytes([3; 16]);
    let ticket = |identity: &DeviceIdentity, slot: u8| {
        SignedByController::sign(
            RelayTicketBody {
                version: P1_WIRE_VERSION,
                network_id: network,
                session_id,
                relay_token: relay_token.clone(),
                relay_endpoint: relay_address.to_string(),
                relay_wss_url: None,
                device_id: identity.device_id(),
                device_public: hex::encode(identity.identity_public()),
                slot,
                expires_at_ms: meshvia_connect::wire::now_ms() + 60_000,
                ticket_generation: 1,
            },
            meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
            60_000,
            &controller_key,
        )
        .unwrap()
    };
    let registration_a = RelayRegistration::build(ticket(&identity_a, 0), &identity_a).unwrap();
    let registration_b = RelayRegistration::build(ticket(&identity_b, 1), &identity_b).unwrap();
    let socket_a = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let socket_b = UdpSocket::bind("127.0.0.1:0").await.unwrap();

    socket_a
        .send_to(&registration_a.encode().unwrap(), relay_address)
        .await
        .unwrap();
    let ack_a = RelayAck::decode(&recv(&socket_a).await.unwrap()).unwrap();
    assert_eq!(ack_a.slot, 0);
    assert!(!ack_a.peer_ready);

    socket_b
        .send_to(&registration_b.encode().unwrap(), relay_address)
        .await
        .unwrap();
    let ack_b = RelayAck::decode(&recv(&socket_b).await.unwrap()).unwrap();
    assert_eq!(ack_b.slot, 1);
    assert!(ack_b.peer_ready);
    assert_eq!(
        ack_b.peer_udp_endpoint,
        Some(socket_a.local_addr().unwrap().to_string())
    );
    let ack_a = RelayAck::decode(&recv(&socket_a).await.unwrap()).unwrap();
    assert_eq!(ack_a.slot, 0);
    assert!(ack_a.peer_ready);
    assert_eq!(
        ack_a.peer_udp_endpoint,
        Some(socket_b.local_addr().unwrap().to_string())
    );

    let token_bytes: [u8; 32] = hex::decode(&relay_token).unwrap().try_into().unwrap();
    let payload = vec![0xABu8; 600];
    socket_a
        .send_to(
            &RelayData {
                session_id,
                token: token_bytes,
                payload: payload.clone(),
            }
            .encode()
            .unwrap(),
            relay_address,
        )
        .await
        .unwrap();
    let forwarded = loop {
        let bytes = recv(&socket_b).await.expect("relayed payload");
        if bytes == payload {
            break bytes;
        }
    };
    assert_eq!(forwarded, payload);

    let reply = vec![0xCDu8; 300];
    socket_b
        .send_to(
            &RelayData {
                session_id,
                token: token_bytes,
                payload: reply.clone(),
            }
            .encode()
            .unwrap(),
            relay_address,
        )
        .await
        .unwrap();
    assert_eq!(recv(&socket_a).await.unwrap(), reply);

    // A controller-pushed revocation drops the whole session.
    assert_eq!(relay.revoke_device(network, identity_b.device_id()), 1);
    socket_a
        .send_to(
            &RelayData {
                session_id,
                token: token_bytes,
                payload: vec![0x11u8; 32],
            }
            .encode()
            .unwrap(),
            relay_address,
        )
        .await
        .unwrap();
    assert!(recv(&socket_b).await.is_none());

    // A wrong token must not cross the relay.
    socket_a
        .send_to(
            &RelayData {
                session_id,
                token: [0u8; 32],
                payload: vec![0xEEu8; 64],
            }
            .encode()
            .unwrap(),
            relay_address,
        )
        .await
        .unwrap();
    assert!(recv(&socket_b).await.is_none());

    // An oversized payload is rejected by the wire codec.
    let oversized = RelayData {
        session_id,
        token: token_bytes,
        payload: vec![0u8; MAX_RELAY_DATA + 1],
    };
    assert!(oversized.encode().is_err());

    relay_task.abort();
    let _ = relay;
}

#[tokio::test]
async fn relay_rejects_data_after_ticket_expiry() {
    let controller_key = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller_key.verifying_key().to_bytes();
    let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let relay_address = relay_socket.local_addr().unwrap();
    let relay = Relay::new(controller_public);
    let served = relay.clone();
    let relay_task = tokio::spawn(async move { served.serve_udp(relay_socket).await });

    let identity_a = DeviceIdentity::generate();
    let identity_b = DeviceIdentity::generate();
    let session_id = SessionId::random();
    let relay_token = random_token_hex();
    let network = NetworkId::from_bytes([4; 16]);
    let expires_at_ms = meshvia_connect::wire::now_ms() + 500;
    let ticket = |identity: &DeviceIdentity, slot: u8| {
        SignedByController::sign(
            RelayTicketBody {
                version: P1_WIRE_VERSION,
                network_id: network,
                session_id,
                relay_token: relay_token.clone(),
                relay_endpoint: relay_address.to_string(),
                relay_wss_url: None,
                device_id: identity.device_id(),
                device_public: hex::encode(identity.identity_public()),
                slot,
                expires_at_ms,
                ticket_generation: 1,
            },
            meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
            60_000,
            &controller_key,
        )
        .unwrap()
    };
    let socket_a = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let socket_b = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    socket_a
        .send_to(
            &RelayRegistration::build(ticket(&identity_a, 0), &identity_a)
                .unwrap()
                .encode()
                .unwrap(),
            relay_address,
        )
        .await
        .unwrap();
    let _ = recv(&socket_a).await.unwrap();
    socket_b
        .send_to(
            &RelayRegistration::build(ticket(&identity_b, 1), &identity_b)
                .unwrap()
                .encode()
                .unwrap(),
            relay_address,
        )
        .await
        .unwrap();
    let _ = recv(&socket_b).await.unwrap();
    let _ = recv(&socket_a).await.unwrap();

    let token_bytes: [u8; 32] = hex::decode(&relay_token).unwrap().try_into().unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    socket_a
        .send_to(
            &RelayData {
                session_id,
                token: token_bytes,
                payload: vec![0x33u8; 64],
            }
            .encode()
            .unwrap(),
            relay_address,
        )
        .await
        .unwrap();
    assert!(recv(&socket_b).await.is_none());
    relay_task.abort();
}

#[tokio::test]
async fn relay_renewal_extends_session_expiry_and_rejects_stale_generation() {
    use meshvia_connect::relay::{RelayData, RELAY_ACK_MAGIC, RELAY_DATA_MAGIC};
    use meshvia_connect::wire::now_ms;

    let controller_key = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller_key.verifying_key().to_bytes();
    let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let relay_address = relay_socket.local_addr().unwrap();
    let relay = Relay::new(controller_public);
    let served = relay.clone();
    let relay_task = tokio::spawn(async move { served.serve_udp(relay_socket).await });

    let identity_a = DeviceIdentity::generate();
    let identity_b = DeviceIdentity::generate();
    let network = NetworkId::from_bytes([61; 16]);
    let session_id = SessionId::random();
    let relay_token = random_token_hex();
    let token_bytes: [u8; 32] = hex::decode(&relay_token).unwrap().try_into().unwrap();
    let make_ticket = |identity: &DeviceIdentity, slot: u8, generation: u64, expires_at_ms: u64| {
        SignedByController::sign(
            RelayTicketBody {
                version: P1_WIRE_VERSION,
                network_id: network,
                session_id,
                relay_token: relay_token.clone(),
                relay_endpoint: relay_address.to_string(),
                relay_wss_url: None,
                device_id: identity.device_id(),
                device_public: hex::encode(identity.identity_public()),
                slot,
                expires_at_ms,
                ticket_generation: generation,
            },
            meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
            600_000,
            &controller_key,
        )
        .unwrap()
    };
    let register = |identity: &DeviceIdentity, ticket| {
        RelayRegistration::build(ticket, identity)
            .unwrap()
            .encode()
            .unwrap()
    };
    let socket_a = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let socket_b = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let short = now_ms() + 1_000;
    let long = now_ms() + 30_000;

    // Initial registration with a one-second authorization.
    socket_a
        .send_to(
            &register(&identity_a, make_ticket(&identity_a, 0, 1, short)),
            relay_address,
        )
        .await
        .unwrap();
    let _ = recv(&socket_a).await.unwrap();
    socket_b
        .send_to(
            &register(&identity_b, make_ticket(&identity_b, 1, 1, short)),
            relay_address,
        )
        .await
        .unwrap();
    let _ = recv(&socket_b).await.unwrap();

    // Renew both slots before the original expiry. The token stays stable, the
    // generation advances and the session expiry is extended.
    socket_a
        .send_to(
            &register(&identity_a, make_ticket(&identity_a, 0, 2, long)),
            relay_address,
        )
        .await
        .unwrap();
    let ack_a = loop {
        let bytes = recv(&socket_a).await.expect("relay ack");
        if !bytes.starts_with(RELAY_ACK_MAGIC) {
            continue;
        }
        let ack = RelayAck::decode(&bytes).unwrap();
        // Ignore the peer-ready notice for the other slot: only the direct
        // acknowledgement confirms this device's registration.
        if ack.registration_ack {
            break ack;
        }
    };
    assert_eq!(ack_a.ticket_generation, 2);
    assert_eq!(ack_a.expires_at_ms, long);
    socket_b
        .send_to(
            &register(&identity_b, make_ticket(&identity_b, 1, 2, long)),
            relay_address,
        )
        .await
        .unwrap();
    let _ = recv(&socket_b).await.unwrap();

    // Wait until the original one-second expiry has passed. Data must still be
    // relayed because the renewed authorization is in force.
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    let payload = b"after-renewal".to_vec();
    let data = RelayData {
        session_id,
        token: token_bytes,
        payload: payload.clone(),
    }
    .encode()
    .unwrap();
    assert!(data.starts_with(RELAY_DATA_MAGIC));
    let before = relay.forwarded_packets();
    socket_a.send_to(&data, relay_address).await.unwrap();
    let forwarded = loop {
        let bytes = recv(&socket_b).await.expect("relayed payload");
        if bytes == payload {
            break bytes;
        }
    };
    assert_eq!(forwarded, payload);
    assert!(relay.forwarded_packets() > before);

    // A replayed registration nonce is rejected and counted.
    let replay = register(&identity_a, make_ticket(&identity_a, 0, 2, long));
    let rejected_before = relay.rejected();
    socket_a.send_to(&replay, relay_address).await.unwrap();
    socket_a.send_to(&replay, relay_address).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(relay.rejected() > rejected_before);

    // A generation more than one behind the current authorization is stale.
    socket_a
        .send_to(
            &register(&identity_a, make_ticket(&identity_a, 0, 4, long)),
            relay_address,
        )
        .await
        .unwrap();
    let _ = recv(&socket_a).await.unwrap();
    let rejected_before = relay.rejected();
    socket_a
        .send_to(
            &register(&identity_a, make_ticket(&identity_a, 0, 1, long)),
            relay_address,
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(relay.rejected() > rejected_before);

    relay_task.abort();
}
