//! End-to-end relay ticket renewal over the real UDP relay.
//!
//! These tests use short controller-signed ticket lifetimes (6 seconds) so the
//! renewal state machine runs inside the test, with real Noise sessions, real
//! relay registrations and real encrypted traffic. They do not extend the
//! production two-minute TTL and they do not bypass any relay check.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::SigningKey;
use meshvia_connect::connection::{bind_udp, establish, ConnectionConfig, PathKind, Role};
use meshvia_connect::control::{RelayTicketBody, RelayTicketFuture, RelayTicketSource};
use meshvia_connect::identity::DeviceIdentity;
use meshvia_connect::relay_ticket::{renewal_lead_ms, RelayRegistrationState, RelayTicketState};
use meshvia_connect::wire::{
    now_ms, random_token_hex, SessionId, SignedByController, P1_WIRE_VERSION,
};
use meshvia_relay::Relay;
use meshvia_types::{ErrorCode, NetworkId};
use tokio::net::UdpSocket;

const TTL_MS: u64 = 6_000;

#[allow(clippy::too_many_arguments)]
fn signed_ticket(
    controller: &SigningKey,
    network: NetworkId,
    session: SessionId,
    token: &str,
    identity: &DeviceIdentity,
    slot: u8,
    expires_at_ms: u64,
    generation: u64,
    relay_endpoint: &str,
) -> SignedByController<RelayTicketBody> {
    SignedByController::sign(
        RelayTicketBody {
            version: P1_WIRE_VERSION,
            network_id: network,
            session_id: session,
            relay_token: token.to_owned(),
            relay_endpoint: relay_endpoint.to_owned(),
            relay_wss_url: None,
            device_id: identity.device_id(),
            device_public: hex::encode(identity.identity_public()),
            slot,
            expires_at_ms,
            ticket_generation: generation,
        },
        meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
        120_000,
        controller,
    )
    .unwrap()
}

struct RenewingSource {
    controller: SigningKey,
    identity: Arc<DeviceIdentity>,
    network: NetworkId,
    session: SessionId,
    token: String,
    slot: u8,
    endpoint: String,
    generation: AtomicU64,
}

impl RelayTicketSource for RenewingSource {
    fn fetch(&self, network_id: NetworkId, session_id: SessionId) -> RelayTicketFuture<'_> {
        Box::pin(async move {
            assert_eq!(network_id, self.network);
            assert_eq!(session_id, self.session);
            let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(signed_ticket(
                &self.controller,
                self.network,
                self.session,
                &self.token,
                &self.identity,
                self.slot,
                now_ms() + TTL_MS,
                generation,
                &self.endpoint,
            ))
        })
    }
}

fn base_config(
    role: Role,
    identity: Arc<DeviceIdentity>,
    peer: meshvia_connect::identity::DeviceRecord,
    network: NetworkId,
    session: SessionId,
    token: String,
    socket: Arc<UdpSocket>,
) -> ConnectionConfig {
    ConnectionConfig::new(role, identity, peer, network, session, token, socket)
}

#[tokio::test]
async fn udp_relay_session_renews_tickets_before_expiry_without_rekey() {
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller.verifying_key().to_bytes();
    let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let relay_address = relay_socket.local_addr().unwrap();
    let relay = Relay::new(controller_public);
    let served = relay.clone();
    let relay_task = tokio::spawn(async move { served.serve_udp(relay_socket).await });

    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Renew A");
    let record_b = identity_b.record("Renew B");
    let network = NetworkId::from_bytes([71; 16]);
    let session_id = SessionId::random();
    let relay_token = random_token_hex();
    let direct_token = random_token_hex();
    let issued = now_ms();
    let endpoint = relay_address.to_string();
    let ticket_a = signed_ticket(
        &controller,
        network,
        session_id,
        &relay_token,
        &identity_a,
        0,
        issued + TTL_MS,
        1,
        &endpoint,
    );
    let ticket_b = signed_ticket(
        &controller,
        network,
        session_id,
        &relay_token,
        &identity_b,
        1,
        issued + TTL_MS,
        1,
        &endpoint,
    );

    let source_a = Arc::new(RenewingSource {
        controller: controller.clone(),
        identity: identity_a.clone(),
        network,
        session: session_id,
        token: relay_token.clone(),
        slot: 0,
        endpoint: endpoint.clone(),
        generation: AtomicU64::new(1),
    });
    let source_b = Arc::new(RenewingSource {
        controller: controller.clone(),
        identity: identity_b.clone(),
        network,
        session: session_id,
        token: relay_token.clone(),
        slot: 1,
        endpoint: endpoint.clone(),
        generation: AtomicU64::new(1),
    });

    let (socket_a, _) = bind_udp().await.unwrap();
    let (socket_b, _) = bind_udp().await.unwrap();
    let mut initiator = base_config(
        Role::Initiator,
        identity_a.clone(),
        record_b,
        network,
        session_id,
        direct_token.clone(),
        socket_a,
    );
    initiator.relay_ticket = Some(ticket_a);
    initiator.relay_ticket_source = Some(source_a);
    initiator.relay_transport = meshvia_connect::connection::RelayTransportPreference::Udp;
    let mut responder = base_config(
        Role::Responder,
        identity_b.clone(),
        record_a,
        network,
        session_id,
        direct_token,
        socket_b,
    );
    responder.relay_ticket = Some(ticket_b);
    responder.relay_ticket_source = Some(source_b);
    responder.relay_transport = meshvia_connect::connection::RelayTransportPreference::Udp;
    responder.overall_timeout = Duration::from_secs(8);

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let mut a = establish(initiator).await.expect("relay initiator");
    let mut b = responder_task.await.unwrap().expect("relay responder");
    assert_eq!(a.path(), PathKind::Relayed);
    assert_eq!(b.path(), PathKind::Relayed);
    let initial_epoch = a.epoch();
    let started = tokio::time::Instant::now();

    let keepalive = tokio::spawn(async move {
        loop {
            match b.recv_inner(Duration::from_millis(250)).await {
                Ok(_) => {}
                Err(error) if error.code == ErrorCode::ConnectionTimeout => {}
                Err(_) => break,
            }
        }
    });

    // Run past the initial six-second ticket expiry. Continuous pings prove the
    // data plane stayed usable across at least one renewal.
    let deadline = started + Duration::from_millis(TTL_MS + 3_500);
    let mut pings = 0u64;
    while tokio::time::Instant::now() < deadline {
        a.ping(Duration::from_secs(2))
            .await
            .expect("relay ping must survive ticket renewal");
        pings += 1;
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(pings >= 8, "expected continuous pings, got {pings}");
    let renewals = a
        .status()
        .relay_ticket
        .expect("relay ticket status")
        .renewals;
    let status = a.status().relay_ticket.unwrap();
    assert!(renewals >= 1, "expected at least one renewal: {status:?}");
    assert!(
        status.generation >= 2,
        "generation did not advance: {status:?}"
    );
    assert_eq!(
        status.registration,
        RelayRegistrationState::Confirmed,
        "renewed ticket was not confirmed by the relay: {status:?}"
    );
    assert_eq!(a.epoch(), initial_epoch, "renewal must not rebuild Noise");
    assert!(
        relay.forwarded_packets() > 0,
        "relay did not forward renewed-session traffic"
    );

    keepalive.abort();
    let _ = a.close().await;
    relay_task.abort();
}

#[tokio::test]
async fn expired_ticket_without_renewal_fails_closed() {
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller.verifying_key().to_bytes();
    let relay_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let relay_address = relay_socket.local_addr().unwrap();
    let relay = Relay::new(controller_public);
    let served = relay.clone();
    let relay_task = tokio::spawn(async move { served.serve_udp(relay_socket).await });

    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Expire A");
    let record_b = identity_b.record("Expire B");
    let network = NetworkId::from_bytes([72; 16]);
    let session_id = SessionId::random();
    let relay_token = random_token_hex();
    let direct_token = random_token_hex();
    let issued = now_ms();
    let endpoint = relay_address.to_string();
    let ticket_a = signed_ticket(
        &controller,
        network,
        session_id,
        &relay_token,
        &identity_a,
        0,
        issued + TTL_MS,
        1,
        &endpoint,
    );
    let ticket_b = signed_ticket(
        &controller,
        network,
        session_id,
        &relay_token,
        &identity_b,
        1,
        issued + TTL_MS,
        1,
        &endpoint,
    );

    let (socket_a, _) = bind_udp().await.unwrap();
    let (socket_b, _) = bind_udp().await.unwrap();
    let mut initiator = base_config(
        Role::Initiator,
        identity_a.clone(),
        record_b,
        network,
        session_id,
        direct_token.clone(),
        socket_a,
    );
    initiator.relay_ticket = Some(ticket_a);
    initiator.relay_transport = meshvia_connect::connection::RelayTransportPreference::Udp;
    let mut responder = base_config(
        Role::Responder,
        identity_b.clone(),
        record_a,
        network,
        session_id,
        direct_token,
        socket_b,
    );
    responder.relay_ticket = Some(ticket_b);
    responder.relay_transport = meshvia_connect::connection::RelayTransportPreference::Udp;
    responder.overall_timeout = Duration::from_secs(8);

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let mut a = establish(initiator).await.expect("relay initiator");
    let mut b = responder_task.await.unwrap().expect("relay responder");
    let _responder_alive = tokio::spawn(async move {
        let _ = b.recv_inner(Duration::from_secs(1)).await;
    });

    // No renewal source is configured. Wait for the signed expiry, then the
    // relay route must be refused locally instead of showing a healthy state.
    tokio::time::sleep(Duration::from_millis(TTL_MS + 1_500)).await;
    let error = a
        .ping(Duration::from_secs(2))
        .await
        .expect_err("expired relay ticket must not keep working");
    assert!(
        matches!(
            error.code,
            ErrorCode::SessionExpired | ErrorCode::RelayUnavailable | ErrorCode::ConnectionTimeout
        ),
        "unexpected expiry error: {error:?}"
    );
    let status = a.status().relay_ticket.expect("relay ticket status");
    assert!(
        matches!(
            status.state,
            RelayTicketState::Expired | RelayTicketState::Failed
        ),
        "expired ticket state was not fail-closed: {status:?}"
    );

    let _ = a.close().await;
    relay_task.abort();
}

#[tokio::test]
async fn renewal_lead_is_bounded_below_half_the_ticket_lifetime() {
    // Guard against accidentally configuring a renewal lead that exceeds the
    // controller's refresh window.
    assert!(renewal_lead_ms(TTL_MS, 0) <= TTL_MS / 2);
    assert!(renewal_lead_ms(120_000, 0) <= 60_000);
    assert!(renewal_lead_ms(120_000, 0) >= 5_000);
}
