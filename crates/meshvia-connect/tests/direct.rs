use std::sync::Arc;
use std::time::Duration;

use meshvia_connect::connection::{
    bind_udp, bind_udp_port, establish, ConnectionConfig, ConnectionSession, PathKind, Role,
};
use meshvia_connect::identity::DeviceIdentity;
use meshvia_connect::wire::{random_token_hex, SessionId};
use meshvia_types::{ErrorCode, NetworkId};

#[tokio::test]
async fn two_identities_establish_direct_and_exchange_encrypted_data() {
    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Node A");
    let record_b = identity_b.record("Node B");
    let network = NetworkId::from_bytes([11; 16]);
    let session_id = SessionId::random();
    let token = random_token_hex();

    let (socket_a, candidates_a) = bind_udp().await.unwrap();
    let (socket_b, candidates_b) = bind_udp().await.unwrap();
    assert!(!candidates_a.is_empty());
    assert!(!candidates_b.is_empty());

    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a.clone(),
        record_b.clone(),
        network,
        session_id,
        token.clone(),
        socket_a,
    );
    initiator.peer_candidates = candidates_b;
    initiator.direct_timeout = Duration::from_secs(4);

    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b.clone(),
        record_a.clone(),
        network,
        session_id,
        token,
        socket_b,
    );
    responder.peer_candidates = candidates_a;
    responder.overall_timeout = Duration::from_secs(8);

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let session_a = establish(initiator).await.expect("initiator establish");
    let session_b = responder_task.await.unwrap().expect("responder establish");
    assert_eq!(session_a.path(), PathKind::Direct);
    assert_eq!(session_b.path(), PathKind::Direct);

    run_data_checks(session_a, session_b).await;
}

async fn run_data_checks(mut a: ConnectionSession, mut b: ConnectionSession) {
    let payload = b"encrypted peer payload".to_vec();
    a.send_data(1, payload.clone()).await.unwrap();
    let received = b.recv_data(Duration::from_secs(2)).await.unwrap();
    assert_eq!(received.sequence, 1);
    assert_eq!(received.payload, payload);
    b.send_data(1, received.payload).await.unwrap();
    let echo = a.recv_data(Duration::from_secs(2)).await.unwrap();
    assert_eq!(echo.payload, payload);

    // The responder polls with short receive timeouts, as the node does for
    // long-lived sessions. Repeated pings must survive the timeout keepalive.
    let responder = tokio::spawn(async move {
        let idle_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            match b.recv_data(Duration::from_millis(200)).await {
                Ok(_) => {}
                Err(error) if error.code == ErrorCode::ConnectionTimeout => {
                    if tokio::time::Instant::now() >= idle_deadline {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        b
    });
    for _ in 0..4 {
        let rtt = a.ping(Duration::from_secs(2)).await.expect("ping");
        assert!(rtt < 2000);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    a.close().await.unwrap();
    let _b = responder.await.unwrap();
}

#[tokio::test]
async fn wrong_peer_record_fails_the_noise_handshake() {
    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let identity_c = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Node A");
    let _record_b = identity_b.record("Node B");
    let record_c = identity_c.record("Node C");
    let network = NetworkId::from_bytes([12; 16]);
    let session_id = SessionId::random();
    let token = random_token_hex();

    let (socket_a, _) = bind_udp().await.unwrap();
    let (socket_b, candidates_b) = bind_udp().await.unwrap();
    // The initiator is told to expect C while the responder is B. This is a
    // genuine identity mismatch and must fail, not silently fall back.
    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a.clone(),
        record_c.clone(),
        network,
        session_id,
        token.clone(),
        socket_a,
    );
    initiator.peer_candidates = candidates_b;
    initiator.direct_timeout = Duration::from_secs(2);
    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b.clone(),
        record_a,
        network,
        session_id,
        token,
        socket_b,
    );
    responder.overall_timeout = Duration::from_secs(3);
    let responder_task = tokio::spawn(async move { establish(responder).await });
    let error = tokio::time::timeout(Duration::from_secs(4), establish(initiator))
        .await
        .expect("timeout")
        .expect_err("wrong key must fail");
    assert!(matches!(
        error.code,
        meshvia_types::ErrorCode::HandshakeFailed | meshvia_types::ErrorCode::ConnectionTimeout
    ));
    let _ = responder_task.await;
}

#[tokio::test]
async fn underlay_candidates_use_the_bound_port() {
    let (socket, candidates) = bind_udp_port(0).await.unwrap();
    let port = socket.local_addr().unwrap().port();
    assert_ne!(port, 0);
    assert!(!candidates.is_empty());
    assert!(candidates
        .iter()
        .all(|candidate| candidate.address.port() == port));
}

#[tokio::test]
async fn direct_only_policy_reports_the_transport_that_carried_the_session() {
    use meshvia_connect::connection::{TransportKind, TransportPolicy};

    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Node A");
    let record_b = identity_b.record("Node B");
    let network = NetworkId::from_bytes([13; 16]);
    let session_id = SessionId::random();
    let token = random_token_hex();

    let (socket_a, _) = bind_udp().await.unwrap();
    let (socket_b, candidates_b) = bind_udp().await.unwrap();

    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a,
        record_b,
        network,
        session_id,
        token.clone(),
        socket_a,
    );
    initiator.peer_candidates = candidates_b;
    initiator.transport_policy = TransportPolicy::DirectOnly;
    initiator.direct_timeout = Duration::from_secs(4);

    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b,
        record_a,
        network,
        session_id,
        token,
        socket_b,
    );
    // The responder learns the initiator's address from the signed PathCheck,
    // so it does not need a candidate list of its own.
    responder.transport_policy = TransportPolicy::DirectOnly;
    responder.overall_timeout = Duration::from_secs(8);

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let mut a = establish(initiator).await.expect("direct-only initiator");
    let mut b = responder_task
        .await
        .unwrap()
        .expect("direct-only responder");

    assert_eq!(a.path(), PathKind::Direct);
    assert_eq!(a.actual_transport(), TransportKind::Direct);
    assert_eq!(b.actual_transport(), TransportKind::Direct);
    let status = a.status();
    assert_eq!(status.requested_transport, TransportPolicy::DirectOnly);
    assert_eq!(status.actual_transport, TransportKind::Direct);
    assert_eq!(status.protocol_version, 3);

    a.send_data(7, b"direct-policy".to_vec()).await.unwrap();
    assert_eq!(
        b.recv_data(Duration::from_secs(2)).await.unwrap().payload,
        b"direct-policy"
    );
    let _ = a.close().await;
    let _ = b.close().await;
}
