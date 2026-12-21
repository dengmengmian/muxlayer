use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::SigningKey;
use meshvia_connect::connection::{bind_udp, establish, ConnectionConfig, PathKind, Role};
use meshvia_connect::control::RelayTicketBody;
use meshvia_connect::identity::DeviceIdentity;
use meshvia_connect::wire::{
    random_token_hex, InnerKind, SessionId, SignedByController, P1_WIRE_VERSION,
};
use meshvia_relay::Relay;
use meshvia_types::NetworkId;
use tokio::net::UdpSocket;

#[tokio::test]
async fn two_nodes_establish_through_relay_and_exchange_encrypted_data() {
    let controller_key = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller_key.verifying_key().to_bytes();
    let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let relay_address = relay_socket.local_addr().unwrap();
    let relay = Relay::new(controller_public);
    let served = relay.clone();
    let relay_task = tokio::spawn(async move { served.serve_udp(relay_socket).await });

    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Relay Node A");
    let record_b = identity_b.record("Relay Node B");
    let network = NetworkId::from_bytes([21; 16]);
    let session_id = SessionId::random();
    let relay_token = random_token_hex();
    let direct_token = random_token_hex();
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

    let (socket_a, _) = bind_udp().await.unwrap();
    let (socket_b, _) = bind_udp().await.unwrap();
    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a.clone(),
        record_b,
        network,
        session_id,
        direct_token.clone(),
        socket_a,
    );
    initiator.relay_ticket = Some(ticket(&identity_a, 0));
    initiator.relay_timeout = Duration::from_secs(6);
    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b.clone(),
        record_a,
        network,
        session_id,
        direct_token,
        socket_b,
    );
    responder.relay_ticket = Some(ticket(&identity_b, 1));
    responder.overall_timeout = Duration::from_secs(8);

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let mut a = establish(initiator).await.expect("relay initiator");
    let mut b = responder_task.await.unwrap().expect("relay responder");
    assert_eq!(a.path(), PathKind::Relayed);
    assert_eq!(b.path(), PathKind::Relayed);

    let payload = b"relay opaque payload".to_vec();
    a.send_data(7, payload.clone()).await.unwrap();
    let received = b.recv_data(Duration::from_secs(2)).await.unwrap();
    assert_eq!(received.sequence, 7);
    assert_eq!(received.payload, payload);
    b.send_data(7, payload.clone()).await.unwrap();
    assert_eq!(
        a.recv_data(Duration::from_secs(2)).await.unwrap().payload,
        payload
    );

    let responder_loop = tokio::spawn(async move {
        loop {
            match b.recv_inner(Duration::from_secs(3)).await {
                Ok(message) if message.kind == InnerKind::Close => break,
                Ok(_) => continue,
                Err(_) => break,
            }
        }
    });
    let rtt = a.ping(Duration::from_secs(2)).await.expect("relay ping");
    assert!(rtt < 2000);
    a.close().await.unwrap();
    responder_loop.await.unwrap();

    relay_task.abort();
    let _ = relay;
}
