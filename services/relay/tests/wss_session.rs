//! Full MeshVia session over the WSS relay transport: real Noise handshake,
//! encrypted data, rekey and revocation-triggered transport closure.

use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::SigningKey;
use meshvia_connect::connection::{
    bind_udp, establish, ConnectionConfig, PathKind, RelayTransportPreference, Role, UnderlayKind,
};
use meshvia_connect::control::RelayTicketBody;
use meshvia_connect::identity::DeviceIdentity;
use meshvia_connect::wire::{random_token_hex, SessionId, SignedByController, P1_WIRE_VERSION};
use meshvia_connect::wss::server_tls_config;
use meshvia_relay::Relay;
use meshvia_types::{ErrorCode, NetworkId};
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
use tokio::net::TcpListener;

fn ticket(
    controller: &SigningKey,
    network: NetworkId,
    session: SessionId,
    token: &str,
    identity: &DeviceIdentity,
    slot: u8,
    wss_url: &str,
) -> SignedByController<RelayTicketBody> {
    SignedByController::sign(
        RelayTicketBody {
            version: P1_WIRE_VERSION,
            network_id: network,
            session_id: session,
            relay_token: token.to_owned(),
            relay_endpoint: "127.0.0.1:9".to_owned(),
            relay_wss_url: Some(wss_url.to_owned()),
            device_id: identity.device_id(),
            device_public: hex::encode(identity.identity_public()),
            slot,
            expires_at_ms: meshvia_connect::wire::now_ms() + 60_000,
            ticket_generation: 1,
        },
        meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
        60_000,
        controller,
    )
    .unwrap()
}

fn write_server_identity(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    std::fs::create_dir_all(dir).unwrap();
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "MeshVia Session Test CA");
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();

    let params = CertificateParams::new(vec![
        "localhost".to_owned(),
        "pinned-relay.meshvia.invalid".to_owned(),
    ])
    .unwrap();
    let server_key = KeyPair::generate().unwrap();
    let issuer = Issuer::new(ca_params, &ca_key);
    let server_cert = params.signed_by(&server_key, &issuer).unwrap();

    let ca_path = dir.join("ca.pem");
    let cert_path = dir.join("server.pem");
    let key_path = dir.join("server.key");
    std::fs::write(&ca_path, ca_cert.pem()).unwrap();
    std::fs::write(&cert_path, server_cert.pem()).unwrap();
    std::fs::write(&key_path, server_key.serialize_pem()).unwrap();
    (cert_path, key_path)
}

#[tokio::test]
async fn full_noise_session_rekey_and_revocation_over_wss() {
    run_wss_session(false).await;
}

#[tokio::test]
async fn pinned_wss_session_keeps_tls_hostname_and_noise_authorization() {
    run_wss_session(true).await;
}

async fn run_wss_session(pinned: bool) {
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller.verifying_key().to_bytes();
    let dir = std::env::temp_dir().join(format!(
        "meshvia-wss-session-{}-{pinned}",
        std::process::id()
    ));
    let (certificate, key) = write_server_identity(&dir);
    let ca = dir.join("ca.pem");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let relay = Relay::new(controller_public);
    let tls = server_tls_config(&certificate, &key).unwrap();
    let served = relay.clone();
    let relay_task = tokio::spawn(async move { served.serve_wss(listener, tls).await });

    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("WSS Node A");
    let record_b = identity_b.record("WSS Node B");
    let network = NetworkId::from_bytes([51; 16]);
    let session_id = SessionId::random();
    let token = random_token_hex();
    let host = if pinned {
        "pinned-relay.meshvia.invalid"
    } else {
        "localhost"
    };
    let url = format!("wss://{host}:{port}/meshvia/relay");
    let resolver = Arc::new(meshvia_connect::endpoint_resolver::EndpointResolver::default());
    if pinned {
        resolver
            .pin_ipv4(std::collections::BTreeMap::from([(
                host.to_owned(),
                vec!["127.0.0.1".parse().unwrap()],
            )]))
            .unwrap();
    }

    let (socket_a, _) = bind_udp().await.unwrap();
    let (socket_b, _) = bind_udp().await.unwrap();
    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a.clone(),
        record_b,
        network,
        session_id,
        token.clone(),
        socket_a,
    );
    initiator.relay_ticket = Some(ticket(
        &controller,
        network,
        session_id,
        &token,
        &identity_a,
        0,
        &url,
    ));
    initiator.relay_wss_ca = Some(ca.clone());
    initiator.endpoint_resolver = pinned.then(|| resolver.clone());
    initiator.relay_transport = RelayTransportPreference::Wss;
    initiator.peer_candidates.clear();
    initiator.relay_timeout = Duration::from_secs(8);

    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b.clone(),
        record_a,
        network,
        session_id,
        token.clone(),
        socket_b,
    );
    responder.relay_ticket = Some(ticket(
        &controller,
        network,
        session_id,
        &token,
        &identity_b,
        1,
        &url,
    ));
    responder.relay_wss_ca = Some(ca.clone());
    responder.endpoint_resolver = pinned.then_some(resolver);
    responder.relay_transport = RelayTransportPreference::Wss;
    responder.peer_candidates.clear();
    responder.overall_timeout = Duration::from_secs(12);

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let mut a = establish(initiator).await.expect("WSS initiator");
    let mut b = responder_task.await.unwrap().expect("WSS responder");
    assert_eq!(a.path(), PathKind::Relayed);
    assert_eq!(b.path(), PathKind::Relayed);
    assert_eq!(a.status().underlay, UnderlayKind::Wss);
    assert_eq!(b.status().underlay, UnderlayKind::Wss);
    assert!(a.status().endpoint.starts_with("wss://"));

    let payload = b"encrypted WSS payload".to_vec();
    a.send_data(1, payload.clone()).await.unwrap();
    let received = b.recv_data(Duration::from_secs(3)).await.unwrap();
    assert_eq!(received.payload, payload);
    b.send_data(2, payload.clone()).await.unwrap();
    assert_eq!(
        a.recv_data(Duration::from_secs(3)).await.unwrap().payload,
        payload
    );

    // Keep the responder reading so rekey control messages are consumed.
    let responder_loop = tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            let _ = b.recv_data(Duration::from_millis(200)).await;
        }
        b
    });

    a.request_rekey();
    let mut rekeyed = false;
    for _ in 0..20 {
        let _ = a.ping(Duration::from_millis(800)).await;
        if a.status().rekeys_completed >= 1 {
            rekeyed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let status = a.status();
    assert!(rekeyed, "rekey status {status:?}");
    assert_eq!(status.underlay, UnderlayKind::Wss);

    // Revocation removes the relay session and closes both WSS slots. A must
    // observe the transport failure instead of pretending the path survived.
    assert_eq!(relay.revoke_device(network, identity_b.device_id()), 1);
    let mut observed_failure = false;
    for _ in 0..6 {
        match a.ping(Duration::from_millis(700)).await {
            Ok(_) => continue,
            Err(error) => {
                observed_failure = matches!(
                    error.code,
                    ErrorCode::ConnectionTimeout
                        | ErrorCode::RelayUnavailable
                        | ErrorCode::RelayRejected
                );
                break;
            }
        }
    }
    assert!(
        observed_failure,
        "revocation must terminate the WSS path, status {:?}",
        a.status()
    );

    let _ = a.close().await;
    let _ = responder_loop.await;
    relay_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn auto_mode_falls_back_to_wss_when_udp_relay_is_unreachable() {
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller.verifying_key().to_bytes();
    let dir = std::env::temp_dir().join(format!("meshvia-wss-auto-{}", std::process::id()));
    let (certificate, key) = write_server_identity(&dir);
    let ca = dir.join("ca.pem");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let relay = Relay::new(controller_public);
    let tls = server_tls_config(&certificate, &key).unwrap();
    let served = relay.clone();
    let relay_task = tokio::spawn(async move { served.serve_wss(listener, tls).await });

    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Auto Node A");
    let record_b = identity_b.record("Auto Node B");
    let network = NetworkId::from_bytes([52; 16]);
    let session_id = SessionId::random();
    let token = random_token_hex();
    let url = format!("wss://localhost:{port}/meshvia/relay");

    let (socket_a, _) = bind_udp().await.unwrap();
    let (socket_b, _) = bind_udp().await.unwrap();
    let mut initiator = ConnectionConfig::new(
        Role::Initiator,
        identity_a.clone(),
        record_b,
        network,
        session_id,
        token.clone(),
        socket_a,
    );
    // The ticket advertises an unreachable UDP relay endpoint and a working
    // WSS endpoint. Auto mode must try both and settle on WSS.
    initiator.relay_ticket = Some(ticket(
        &controller,
        network,
        session_id,
        &token,
        &identity_a,
        0,
        &url,
    ));
    initiator.relay_wss_ca = Some(ca.clone());
    initiator.relay_transport = RelayTransportPreference::Auto;
    initiator.peer_candidates.clear();
    initiator.direct_timeout = Duration::from_millis(200);
    initiator.relay_timeout = Duration::from_secs(3);
    initiator.wss_grace = Duration::from_secs(3);

    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b.clone(),
        record_a,
        network,
        session_id,
        token.clone(),
        socket_b,
    );
    responder.relay_ticket = Some(ticket(
        &controller,
        network,
        session_id,
        &token,
        &identity_b,
        1,
        &url,
    ));
    responder.relay_wss_ca = Some(ca);
    responder.relay_transport = RelayTransportPreference::Auto;
    responder.peer_candidates.clear();
    responder.overall_timeout = Duration::from_secs(12);
    responder.wss_grace = Duration::from_secs(3);

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let mut a = establish(initiator).await.expect("auto initiator");
    let mut b = responder_task.await.unwrap().expect("auto responder");
    assert_eq!(a.status().underlay, UnderlayKind::Wss);
    assert_eq!(b.status().underlay, UnderlayKind::Wss);
    assert_eq!(a.path(), PathKind::Relayed);
    a.send_data(1, b"auto fallback".to_vec()).await.unwrap();
    assert_eq!(
        b.recv_data(Duration::from_secs(3)).await.unwrap().payload,
        b"auto fallback"
    );
    let _ = a.close().await;
    relay_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
