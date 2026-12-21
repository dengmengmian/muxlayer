//! End-to-end relay tests for the WebSocket and WSS transports.
//!
//! These tests exercise the real relay server, the real WebSocket codec and
//! real rustls certificate verification. They deliberately use a test CA; the
//! production client has no "ignore certificate" option.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::SigningKey;
use futures_util::{SinkExt, StreamExt};
use meshvia_connect::control::RelayTicketBody;
use meshvia_connect::identity::DeviceIdentity;
use meshvia_connect::relay::{RelayAck, RelayData, RelayRegistration, RELAY_ACK_MAGIC};
use meshvia_connect::wire::{random_token_hex, SessionId, SignedByController, P1_WIRE_VERSION};
use meshvia_connect::wss::{
    server_tls_config, WssEvent, WssOptions, WssRegistrationSource, WssRelayClient,
    RELAY_WSS_SUBPROTOCOL,
};
use meshvia_relay::Relay;
use meshvia_types::{ErrorCode, NetworkId};
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

fn ticket(
    controller: &SigningKey,
    network: NetworkId,
    session: SessionId,
    token: &str,
    identity: &DeviceIdentity,
    slot: u8,
    wss_url: Option<String>,
) -> SignedByController<RelayTicketBody> {
    SignedByController::sign(
        RelayTicketBody {
            version: P1_WIRE_VERSION,
            network_id: network,
            session_id: session,
            relay_token: token.to_owned(),
            relay_endpoint: "127.0.0.1:9".to_owned(),
            relay_wss_url: wss_url,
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

async fn ws_connect(url: &str) -> WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>> {
    let mut request = url.into_client_request().unwrap();
    request.headers_mut().insert(
        "sec-websocket-protocol",
        RELAY_WSS_SUBPROTOCOL.parse().unwrap(),
    );
    let (websocket, response) = tokio::time::timeout(
        Duration::from_secs(3),
        tokio_tungstenite::connect_async(request),
    )
    .await
    .expect("ws connect timeout")
    .expect("ws connect");
    assert_eq!(
        response
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|value| value.to_str().ok()),
        Some(RELAY_WSS_SUBPROTOCOL)
    );
    websocket
}

async fn next_message<S>(websocket: &mut WebSocketStream<S>) -> Option<Message>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    tokio::time::timeout(Duration::from_secs(2), websocket.next())
        .await
        .ok()
        .flatten()
        .and_then(Result::ok)
}

async fn expect_ack<S>(websocket: &mut WebSocketStream<S>, peer_ready: bool) -> RelayAck
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    loop {
        match next_message(websocket).await {
            Some(Message::Binary(bytes)) if bytes.starts_with(RELAY_ACK_MAGIC) => {
                let ack = RelayAck::decode(&bytes).expect("ack decode");
                assert_eq!(ack.peer_ready, peer_ready);
                return ack;
            }
            Some(Message::Ping(_)) | Some(Message::Pong(_)) => continue,
            other => panic!("expected relay ack, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn wss_relay_forwards_opaque_payloads_and_rejects_wrong_tokens() {
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller.verifying_key().to_bytes();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let relay = Relay::new(controller_public);
    let served = relay.clone();
    let task = tokio::spawn(async move { served.serve_ws(listener).await });

    let identity_a = DeviceIdentity::generate();
    let identity_b = DeviceIdentity::generate();
    let network = NetworkId::from_bytes([41; 16]);
    let session = SessionId::random();
    let token = random_token_hex();
    let url = format!("ws://{address}/meshvia/relay");
    let ticket_a = ticket(&controller, network, session, &token, &identity_a, 0, None);
    let ticket_b = ticket(&controller, network, session, &token, &identity_b, 1, None);
    let registration_a = RelayRegistration::build(ticket_a, &identity_a).unwrap();
    let registration_b = RelayRegistration::build(ticket_b, &identity_b).unwrap();

    let mut ws_a = ws_connect(&url).await;
    ws_a.send(Message::Binary(registration_a.encode().unwrap().into()))
        .await
        .unwrap();
    let ack = expect_ack(&mut ws_a, false).await;
    assert_eq!(ack.slot, 0);

    let mut ws_b = ws_connect(&url).await;
    ws_b.send(Message::Binary(registration_b.encode().unwrap().into()))
        .await
        .unwrap();
    let ack = expect_ack(&mut ws_b, true).await;
    assert_eq!(ack.slot, 1);
    let _peer = expect_ack(&mut ws_a, true).await;

    let token_bytes: [u8; 32] = hex::decode(&token).unwrap().try_into().unwrap();
    let payload = vec![0xAB; 600];
    ws_a.send(Message::Binary(
        RelayData {
            session_id: session,
            token: token_bytes,
            payload: payload.clone(),
        }
        .encode()
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();
    match next_message(&mut ws_b).await {
        Some(Message::Binary(bytes)) => assert_eq!(bytes.as_ref(), payload.as_slice()),
        other => panic!("expected forwarded payload, got {other:?}"),
    }

    // A wrong token is silently dropped by the relay: it must not reach B.
    let wrong = vec![0x11; 64];
    ws_a.send(Message::Binary(
        RelayData {
            session_id: session,
            token: [0u8; 32],
            payload: wrong,
        }
        .encode()
        .unwrap()
        .into(),
    ))
    .await
    .unwrap();
    loop {
        match next_message(&mut ws_b).await {
            Some(Message::Ping(_)) | Some(Message::Pong(_)) => continue,
            Some(Message::Binary(_)) => panic!("wrong-token payload was forwarded"),
            Some(Message::Close(_)) | None => break,
            Some(other) => panic!("unexpected message {other:?}"),
        }
    }

    // Duplicate/replayed registration bytes on a new connection are rejected
    // by the nonce cache and the server closes with a policy violation.
    let mut replay = ws_connect(&url).await;
    replay
        .send(Message::Binary(registration_a.encode().unwrap().into()))
        .await
        .unwrap();
    let close = next_message(&mut replay).await;
    assert!(
        matches!(close, Some(Message::Close(_)) | None),
        "replay must close, got {close:?}"
    );

    // Revocation closes both live WSS slots.
    assert_eq!(relay.revoke_device(network, identity_b.device_id()), 1);
    let mut closed = false;
    for _ in 0..4 {
        match next_message(&mut ws_a).await {
            Some(Message::Ping(_)) | Some(Message::Pong(_)) => continue,
            Some(Message::Close(_)) | None => {
                closed = true;
                break;
            }
            Some(other) => panic!("unexpected message after revocation: {other:?}"),
        }
    }
    assert!(closed, "revoked session must close");

    // A revoked device must not be able to re-register with an old, still
    // unexpired controller ticket. The relay keeps a bounded revocation hold.
    let rejoin = RelayRegistration::build(
        ticket(&controller, network, session, &token, &identity_b, 1, None),
        &identity_b,
    )
    .unwrap();
    let mut rejoined = ws_connect(&url).await;
    rejoined
        .send(Message::Binary(rejoin.encode().unwrap().into()))
        .await
        .unwrap();
    let rejoin_result = next_message(&mut rejoined).await;
    assert!(
        matches!(rejoin_result, Some(Message::Close(_)) | None),
        "revoked device re-registration must be rejected, got {rejoin_result:?}"
    );

    task.abort();
    let _ = relay;
}

#[tokio::test]
async fn wss_relay_rejects_text_and_oversized_frames() {
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let relay = Relay::new(controller.verifying_key().to_bytes());
    let served = relay.clone();
    let task = tokio::spawn(async move { served.serve_ws(listener).await });

    let identity = DeviceIdentity::generate();
    let network = NetworkId::from_bytes([42; 16]);
    let session = SessionId::random();
    let token = random_token_hex();
    let url = format!("ws://{address}/meshvia/relay");
    let registration = RelayRegistration::build(
        ticket(&controller, network, session, &token, &identity, 0, None),
        &identity,
    )
    .unwrap();

    let mut websocket = ws_connect(&url).await;
    websocket
        .send(Message::Binary(registration.encode().unwrap().into()))
        .await
        .unwrap();
    let _ = expect_ack(&mut websocket, false).await;

    websocket
        .send(Message::Text("not a binary frame".into()))
        .await
        .unwrap();
    let close = next_message(&mut websocket).await;
    assert!(
        matches!(close, Some(Message::Close(_)) | None),
        "text frame must close, got {close:?}"
    );

    // A fresh connection with an oversized binary message is rejected by the
    // relay's bounded WebSocket decoder.
    let identity2 = DeviceIdentity::generate();
    let mut second = ws_connect(&url).await;
    let oversized = vec![0u8; 6000];
    let sent = second.send(Message::Binary(oversized.into())).await;
    if sent.is_ok() {
        let close = next_message(&mut second).await;
        assert!(
            matches!(close, Some(Message::Close(_)) | None),
            "oversized frame must close, got {close:?}"
        );
    }

    let _ = identity2;
    task.abort();
    let _ = relay;
}

struct TlsFixture {
    dir: PathBuf,
    ca: PathBuf,
    certificate: PathBuf,
    key: PathBuf,
}

impl TlsFixture {
    fn create(san: &[&str], expired: bool, ca_suffix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "meshvia-wss-test-{}-{}",
            std::process::id(),
            ca_suffix
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params
            .distinguished_name
            .push(DnType::CommonName, format!("MeshVia Test CA {ca_suffix}"));
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();

        let mut params = CertificateParams::new(
            san.iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>(),
        )
        .unwrap();
        params.is_ca = IsCa::NoCa;
        if expired {
            params.not_before = rcgen::date_time_ymd(2020, 1, 1);
            params.not_after = rcgen::date_time_ymd(2021, 1, 1);
        }
        let server_key = KeyPair::generate().unwrap();
        let issuer = Issuer::new(ca_params, &ca_key);
        let server_cert = params.signed_by(&server_key, &issuer).unwrap();

        let ca_path = dir.join("ca.pem");
        let cert_path = dir.join("server.pem");
        let key_path = dir.join("server.key");
        std::fs::write(&ca_path, ca_cert.pem()).unwrap();
        std::fs::write(&cert_path, server_cert.pem()).unwrap();
        std::fs::write(&key_path, server_key.serialize_pem()).unwrap();
        Self {
            dir,
            ca: ca_path,
            certificate: cert_path,
            key: key_path,
        }
    }

    fn url(&self, host: &str, port: u16) -> String {
        format!("wss://{host}:{port}/meshvia/relay")
    }
}

impl Drop for TlsFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn start_wss(
    fixture: &TlsFixture,
    controller_public: [u8; 32],
) -> (Arc<Relay>, tokio::task::JoinHandle<()>, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let relay = Relay::new(controller_public);
    let tls = server_tls_config(&fixture.certificate, &fixture.key).unwrap();
    let served = relay.clone();
    let task = tokio::spawn(async move { served.serve_wss(listener, tls).await });
    (relay, task, port)
}

fn registration_source(
    controller: &SigningKey,
    identity: Arc<DeviceIdentity>,
    slot: u8,
    url: &str,
) -> WssRegistrationSource {
    let network = NetworkId::from_bytes([43; 16]);
    let session = SessionId::random();
    let token = random_token_hex();
    let ticket = ticket(
        controller,
        network,
        session,
        &token,
        &identity,
        slot,
        Some(url.to_owned()),
    );
    WssRegistrationSource::new(ticket, identity)
}

#[tokio::test]
async fn wss_tls_verifies_certificate_hostname_and_trust_anchor() {
    let fixture = TlsFixture::create(&["localhost"], false, "good");
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let (_relay, task, port) = start_wss(&fixture, controller.verifying_key().to_bytes()).await;
    let identity = Arc::new(DeviceIdentity::generate());
    let url = fixture.url("localhost", port);

    let mut client = WssRelayClient::connect(
        WssOptions::new(url.clone()).with_ca_file(&fixture.ca),
        registration_source(&controller, identity.clone(), 0, &url),
    )
    .await
    .expect("trusted WSS connect");
    let event = tokio::time::timeout(Duration::from_secs(2), client.recv())
        .await
        .unwrap();
    match event {
        Some(WssEvent::Message(bytes)) => {
            let ack = RelayAck::decode(&bytes).unwrap();
            assert_eq!(ack.slot, 0);
        }
        other => panic!("expected registration ack, got {other:?}"),
    }
    client.close().await;

    // An untrusted self-signed certificate must fail closed at the TLS layer.
    let identity = Arc::new(DeviceIdentity::generate());
    let untrusted = WssRelayClient::connect(
        WssOptions::new(url.clone()),
        registration_source(&controller, identity, 0, &url),
    )
    .await;
    assert!(
        matches!(untrusted, Err(ref error) if error.code == ErrorCode::TlsVerificationFailed),
        "untrusted CA must be a TLS verification failure, got {untrusted:?}"
    );

    // A certificate for another hostname must not be accepted for localhost.
    let wrong_host = TlsFixture::create(&["relay.example"], false, "hostname");
    let (_relay2, task2, port2) =
        start_wss(&wrong_host, controller.verifying_key().to_bytes()).await;
    let identity = Arc::new(DeviceIdentity::generate());
    let wrong_url = wrong_host.url("localhost", port2);
    let mismatch = WssRelayClient::connect(
        WssOptions::new(wrong_url.clone()).with_ca_file(&wrong_host.ca),
        registration_source(&controller, identity, 0, &wrong_url),
    )
    .await;
    assert!(
        matches!(mismatch, Err(ref error) if error.code == ErrorCode::TlsVerificationFailed),
        "hostname mismatch must be a TLS verification failure, got {mismatch:?}"
    );

    // An expired certificate is rejected even when the CA is trusted.
    let expired = TlsFixture::create(&["localhost"], true, "expired");
    let (_relay3, task3, port3) = start_wss(&expired, controller.verifying_key().to_bytes()).await;
    let identity = Arc::new(DeviceIdentity::generate());
    let expired_url = expired.url("localhost", port3);
    let expired_result = WssRelayClient::connect(
        WssOptions::new(expired_url.clone()).with_ca_file(&expired.ca),
        registration_source(&controller, identity, 0, &expired_url),
    )
    .await;
    assert!(
        matches!(expired_result, Err(ref error) if error.code == ErrorCode::TlsVerificationFailed),
        "expired certificate must be a TLS verification failure, got {expired_result:?}"
    );

    task.abort();
    task2.abort();
    task3.abort();
}

#[tokio::test]
async fn wss_tls_relay_forwards_between_two_clients() {
    let fixture = TlsFixture::create(&["localhost"], false, "data");
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let (relay, task, port) = start_wss(&fixture, controller.verifying_key().to_bytes()).await;
    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let network = NetworkId::from_bytes([44; 16]);
    let session = SessionId::random();
    let token = random_token_hex();
    let url = fixture.url("localhost", port);
    let build_source = |identity: Arc<DeviceIdentity>, slot: u8| {
        let ticket = ticket(
            &controller,
            network,
            session,
            &token,
            &identity,
            slot,
            Some(url.clone()),
        );
        WssRegistrationSource::new(ticket, identity)
    };
    let mut a = WssRelayClient::connect(
        WssOptions::new(url.clone()).with_ca_file(&fixture.ca),
        build_source(identity_a, 0),
    )
    .await
    .unwrap();
    let mut b = WssRelayClient::connect(
        WssOptions::new(url.clone()).with_ca_file(&fixture.ca),
        build_source(identity_b.clone(), 1),
    )
    .await
    .unwrap();

    // Each client receives an ack; the second registration makes both peers
    // ready, and the first client receives a peer-ready notice.
    let mut a_ready = false;
    let mut b_ready = false;
    for _ in 0..4 {
        if !a_ready {
            if let Some(WssEvent::Message(bytes)) = timeout_recv(&mut a).await {
                if bytes.starts_with(RELAY_ACK_MAGIC) {
                    a_ready = RelayAck::decode(&bytes).unwrap().peer_ready;
                }
            }
        }
        if !b_ready {
            if let Some(WssEvent::Message(bytes)) = timeout_recv(&mut b).await {
                if bytes.starts_with(RELAY_ACK_MAGIC) {
                    b_ready = RelayAck::decode(&bytes).unwrap().peer_ready;
                }
            }
        }
        if a_ready && b_ready {
            break;
        }
    }
    assert!(a_ready && b_ready, "both WSS slots must be ready");

    let token_bytes: [u8; 32] = hex::decode(&token).unwrap().try_into().unwrap();
    let payload = vec![0x5A; 300];
    a.send(
        RelayData {
            session_id: session,
            token: token_bytes,
            payload: payload.clone(),
        }
        .encode()
        .unwrap(),
    )
    .await
    .unwrap();
    let received = loop {
        match timeout_recv(&mut b).await {
            Some(WssEvent::Message(bytes)) if !bytes.starts_with(RELAY_ACK_MAGIC) => break bytes,
            Some(_) => continue,
            None => panic!("WSS payload did not arrive"),
        }
    };
    assert_eq!(received, payload);

    // Revoking a device closes the corresponding WSS connection and removes
    // the relay session.
    assert_eq!(relay.revoke_device(network, identity_b.device_id()), 1);
    let mut closed = false;
    for _ in 0..4 {
        match timeout_recv(&mut b).await {
            Some(WssEvent::Closed { .. }) | None => {
                closed = true;
                break;
            }
            Some(_) => continue,
        }
    }
    assert!(closed, "revoked WSS client must observe closure");

    a.close().await;
    b.close().await;
    task.abort();
}

async fn timeout_recv(client: &mut WssRelayClient) -> Option<WssEvent> {
    tokio::time::timeout(Duration::from_secs(2), client.recv())
        .await
        .ok()
        .flatten()
}

#[tokio::test]
async fn wss_rejects_an_invalid_ticket_with_a_policy_close() {
    let fixture = TlsFixture::create(&["localhost"], false, "ticket");
    let trusted = SigningKey::generate(&mut meshvia_connect::os_rng());
    let (_relay, task, port) = start_wss(&fixture, trusted.verifying_key().to_bytes()).await;
    let attacker = SigningKey::generate(&mut meshvia_connect::os_rng());
    let identity = Arc::new(DeviceIdentity::generate());
    let url = fixture.url("localhost", port);
    let mut client = WssRelayClient::connect(
        WssOptions::new(url.clone()).with_ca_file(&fixture.ca),
        registration_source(&attacker, identity, 0, &url),
    )
    .await
    .unwrap();
    let mut rejected = false;
    for _ in 0..4 {
        match timeout_recv(&mut client).await {
            Some(WssEvent::Closed { error }) => {
                assert_eq!(error.code, ErrorCode::RelayRejected);
                rejected = true;
                break;
            }
            Some(_) => continue,
            None => break,
        }
    }
    assert!(rejected, "wrong controller signature must be rejected");
    task.abort();
}

#[test]
fn fixture_paths_are_regular_files() {
    let fixture = TlsFixture::create(&["localhost"], false, "paths");
    for path in [&fixture.ca, &fixture.certificate, &fixture.key] {
        assert!(Path::new(path).is_file());
    }
}

#[tokio::test]
async fn wss_rejects_an_expired_ticket() {
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let relay = Relay::new(controller.verifying_key().to_bytes());
    let served = relay.clone();
    let task = tokio::spawn(async move { served.serve_ws(listener).await });

    let identity = DeviceIdentity::generate();
    let network = NetworkId::from_bytes([45; 16]);
    let session = SessionId::random();
    let token = random_token_hex();
    let mut signed = ticket(&controller, network, session, &token, &identity, 0, None);
    signed.body.expires_at_ms = meshvia_connect::wire::now_ms() + 100;
    let registration = RelayRegistration::build(signed, &identity).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let url = format!("ws://{address}/meshvia/relay");
    let mut websocket = ws_connect(&url).await;
    websocket
        .send(Message::Binary(registration.encode().unwrap().into()))
        .await
        .unwrap();
    let close = next_message(&mut websocket).await;
    assert!(
        matches!(close, Some(Message::Close(_)) | None),
        "expired ticket must close, got {close:?}"
    );
    task.abort();
    let _ = relay;
}

#[tokio::test]
async fn wss_duplicate_connection_replaces_the_old_slot() {
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let relay = Relay::new(controller.verifying_key().to_bytes());
    let served = relay.clone();
    let task = tokio::spawn(async move { served.serve_ws(listener).await });

    let identity = DeviceIdentity::generate();
    let network = NetworkId::from_bytes([46; 16]);
    let session = SessionId::random();
    let token = random_token_hex();
    let url = format!("ws://{address}/meshvia/relay");

    let first = RelayRegistration::build(
        ticket(&controller, network, session, &token, &identity, 0, None),
        &identity,
    )
    .unwrap();
    let mut old = ws_connect(&url).await;
    old.send(Message::Binary(first.encode().unwrap().into()))
        .await
        .unwrap();
    let _ = expect_ack(&mut old, false).await;

    // A new registration (fresh nonce) for the same device/slot replaces the
    // slot. The old handler must be closed instead of lingering.
    let second = RelayRegistration::build(
        ticket(&controller, network, session, &token, &identity, 0, None),
        &identity,
    )
    .unwrap();
    let mut new = ws_connect(&url).await;
    new.send(Message::Binary(second.encode().unwrap().into()))
        .await
        .unwrap();
    let _ = expect_ack(&mut new, false).await;

    let mut closed = false;
    for _ in 0..6 {
        match next_message(&mut old).await {
            Some(Message::Ping(_)) | Some(Message::Pong(_)) => continue,
            Some(Message::Close(_)) | None => {
                closed = true;
                break;
            }
            Some(other) => panic!("unexpected old-slot message: {other:?}"),
        }
    }
    assert!(closed, "old duplicate connection must close");
    task.abort();
    let _ = relay;
}

#[tokio::test]
async fn wss_idle_connection_is_closed_by_the_server() {
    use meshvia_relay::{Relay, WssServerPolicy};

    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let policy = WssServerPolicy {
        handshake_timeout: Duration::from_secs(2),
        ping_interval: Duration::from_millis(100),
        idle_timeout: Duration::from_millis(400),
        max_connections: 8,
    };
    let relay = Relay::with_wss_policy(controller.verifying_key().to_bytes(), policy);
    let served = relay.clone();
    let task = tokio::spawn(async move { served.serve_ws(listener).await });

    let identity = DeviceIdentity::generate();
    let network = NetworkId::from_bytes([47; 16]);
    let session = SessionId::random();
    let token = random_token_hex();
    let registration = RelayRegistration::build(
        ticket(&controller, network, session, &token, &identity, 0, None),
        &identity,
    )
    .unwrap();
    let url = format!("ws://{address}/meshvia/relay");
    let mut websocket = ws_connect(&url).await;
    websocket
        .send(Message::Binary(registration.encode().unwrap().into()))
        .await
        .unwrap();
    let _ = expect_ack(&mut websocket, false).await;

    // Do not read for longer than the idle policy. tungstenite only queues a
    // Pong while reading, so an unresponsive peer stops refreshing the
    // server's activity timestamp and must be closed.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut closed = false;
    while tokio::time::Instant::now() < deadline {
        match next_message(&mut websocket).await {
            Some(Message::Ping(_)) | Some(Message::Pong(_)) => continue,
            Some(Message::Close(_)) | None => {
                closed = true;
                break;
            }
            Some(_) => continue,
        }
    }
    assert!(closed, "idle WSS connection must be closed");
    task.abort();
    let _ = relay;
}

#[tokio::test]
async fn wss_in_band_renewal_keeps_the_data_channel_and_extends_expiry() {
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let controller_public = controller.verifying_key().to_bytes();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let relay = Relay::new(controller_public);
    let served = relay.clone();
    let task = tokio::spawn(async move { served.serve_ws(listener).await });

    let identity_a = DeviceIdentity::generate();
    let identity_b = DeviceIdentity::generate();
    let network = NetworkId::from_bytes([45; 16]);
    let session = SessionId::random();
    let token = random_token_hex();
    let token_bytes: [u8; 32] = hex::decode(&token).unwrap().try_into().unwrap();
    let url = format!("ws://{address}/meshvia/relay");
    let short = meshvia_connect::wire::now_ms() + 1_000;
    let long = meshvia_connect::wire::now_ms() + 30_000;
    let make = |identity: &DeviceIdentity, slot: u8, generation: u64, expires: u64| {
        SignedByController::sign(
            RelayTicketBody {
                version: P1_WIRE_VERSION,
                network_id: network,
                session_id: session,
                relay_token: token.clone(),
                relay_endpoint: "127.0.0.1:9".to_owned(),
                relay_wss_url: Some(url.clone()),
                device_id: identity.device_id(),
                device_public: hex::encode(identity.identity_public()),
                slot,
                expires_at_ms: expires,
                ticket_generation: generation,
            },
            meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
            600_000,
            &controller,
        )
        .unwrap()
    };
    let registration = |identity: &DeviceIdentity, ticket| {
        RelayRegistration::build(ticket, identity)
            .unwrap()
            .encode()
            .unwrap()
    };

    let mut ws_a = ws_connect(&url).await;
    ws_a.send(Message::Binary(
        registration(&identity_a, make(&identity_a, 0, 1, short)).into(),
    ))
    .await
    .unwrap();
    let ack = wait_self_ack(&mut ws_a, 1).await;
    assert_eq!(ack.expires_at_ms, short);
    let mut ws_b = ws_connect(&url).await;
    ws_b.send(Message::Binary(
        registration(&identity_b, make(&identity_b, 1, 1, short)).into(),
    ))
    .await
    .unwrap();
    let _ = wait_self_ack(&mut ws_b, 1).await;
    // A receives a peer-ready notice; it must not confirm A's own renewal.
    let notice = next_message(&mut ws_a).await.expect("peer notice");
    assert!(matches!(notice, Message::Binary(_)));

    // Renew A in-band on the same WebSocket. The connection never closes.
    ws_a.send(Message::Binary(
        registration(&identity_a, make(&identity_a, 0, 2, long)).into(),
    ))
    .await
    .unwrap();
    let ack = wait_self_ack(&mut ws_a, 2).await;
    assert_eq!(ack.expires_at_ms, long);
    ws_b.send(Message::Binary(
        registration(&identity_b, make(&identity_b, 1, 2, long)).into(),
    ))
    .await
    .unwrap();
    let _ = wait_self_ack(&mut ws_b, 2).await;

    // Past the original expiry, the same connections must still carry data.
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    let payload = b"wss-after-renewal".to_vec();
    let data = RelayData {
        session_id: session,
        token: token_bytes,
        payload: payload.clone(),
    }
    .encode()
    .unwrap();
    ws_a.send(Message::Binary(data.into())).await.unwrap();
    loop {
        match next_message(&mut ws_b).await {
            Some(Message::Binary(bytes)) if bytes.as_ref() == payload.as_slice() => break,
            Some(Message::Ping(_)) | Some(Message::Pong(_)) => continue,
            Some(Message::Binary(_)) => continue,
            other => panic!("expected relayed payload, got {other:?}"),
        }
    }
    assert!(relay.forwarded_packets() > 0);

    task.abort();
}

async fn wait_self_ack<S>(websocket: &mut WebSocketStream<S>, generation: u64) -> RelayAck
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    loop {
        match next_message(websocket).await {
            Some(Message::Binary(bytes)) if bytes.starts_with(RELAY_ACK_MAGIC) => {
                let ack = RelayAck::decode(&bytes).unwrap();
                if ack.registration_ack {
                    assert_eq!(ack.ticket_generation, generation);
                    return ack;
                }
            }
            Some(Message::Ping(_)) | Some(Message::Pong(_)) => continue,
            other => panic!("expected self registration ack, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn wss_session_renews_tickets_in_band_without_reconnecting() {
    use meshvia_connect::connection::{
        bind_udp, establish, ConnectionConfig, PathKind, RelayTransportPreference, Role,
    };
    use meshvia_connect::control::{RelayTicketBody, RelayTicketFuture, RelayTicketSource};
    use meshvia_connect::identity::DeviceIdentity as SessionIdentity;
    use meshvia_connect::relay_ticket::{RelayRegistrationState, RelayTicketState};
    use meshvia_connect::wire::now_ms;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Source {
        controller: SigningKey,
        identity: Arc<SessionIdentity>,
        network: NetworkId,
        session: SessionId,
        token: String,
        slot: u8,
        url: String,
        ttl_ms: u64,
        generation: AtomicU64,
    }

    impl RelayTicketSource for Source {
        fn fetch(&self, network_id: NetworkId, session_id: SessionId) -> RelayTicketFuture<'_> {
            Box::pin(async move {
                assert_eq!(network_id, self.network);
                assert_eq!(session_id, self.session);
                let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(SignedByController::sign(
                    RelayTicketBody {
                        version: P1_WIRE_VERSION,
                        network_id: self.network,
                        session_id: self.session,
                        relay_token: self.token.clone(),
                        relay_endpoint: "127.0.0.1:9".to_owned(),
                        relay_wss_url: Some(self.url.clone()),
                        device_id: self.identity.device_id(),
                        device_public: hex::encode(self.identity.identity_public()),
                        slot: self.slot,
                        expires_at_ms: now_ms() + self.ttl_ms,
                        ticket_generation: generation,
                    },
                    meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
                    120_000,
                    &self.controller,
                )
                .unwrap())
            })
        }
    }

    let fixture = TlsFixture::create(&["localhost"], false, "renew");
    let controller = SigningKey::generate(&mut meshvia_connect::os_rng());
    let (_relay, task, port) = start_wss(&fixture, controller.verifying_key().to_bytes()).await;
    let url = fixture.url("localhost", port);
    let identity_a = Arc::new(SessionIdentity::generate());
    let identity_b = Arc::new(SessionIdentity::generate());
    let record_a = identity_a.record("WSS Renew A");
    let record_b = identity_b.record("WSS Renew B");
    let network = NetworkId::from_bytes([46; 16]);
    let session_id = SessionId::random();
    let token = random_token_hex();
    let direct_token = random_token_hex();
    let ttl_ms = 6_000u64;

    let initial = |identity: &SessionIdentity, slot: u8| {
        SignedByController::sign(
            RelayTicketBody {
                version: P1_WIRE_VERSION,
                network_id: network,
                session_id,
                relay_token: token.clone(),
                relay_endpoint: "127.0.0.1:9".to_owned(),
                relay_wss_url: Some(url.clone()),
                device_id: identity.device_id(),
                device_public: hex::encode(identity.identity_public()),
                slot,
                expires_at_ms: now_ms() + ttl_ms,
                ticket_generation: 1,
            },
            meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
            120_000,
            &controller,
        )
        .unwrap()
    };
    let source = |identity: Arc<SessionIdentity>, slot: u8| {
        Arc::new(Source {
            controller: controller.clone(),
            identity,
            network,
            session: session_id,
            token: token.clone(),
            slot,
            url: url.clone(),
            ttl_ms,
            generation: AtomicU64::new(1),
        })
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
    initiator.relay_transport = RelayTransportPreference::Wss;
    initiator.relay_wss_ca = Some(fixture.ca.clone());
    initiator.relay_ticket = Some(initial(&identity_a, 0));
    initiator.relay_ticket_source = Some(source(identity_a.clone(), 0));
    let mut responder = ConnectionConfig::new(
        Role::Responder,
        identity_b.clone(),
        record_a,
        network,
        session_id,
        direct_token,
        socket_b,
    );
    responder.relay_transport = RelayTransportPreference::Wss;
    responder.relay_wss_ca = Some(fixture.ca.clone());
    responder.relay_ticket = Some(initial(&identity_b, 1));
    responder.relay_ticket_source = Some(source(identity_b.clone(), 1));
    responder.overall_timeout = Duration::from_secs(10);

    let responder_task = tokio::spawn(async move { establish(responder).await });
    let mut a = establish(initiator).await.expect("WSS relay initiator");
    let mut b = responder_task.await.unwrap().expect("WSS relay responder");
    assert_eq!(a.path(), PathKind::Relayed);
    let initial_epoch = a.epoch();
    let initial_reconnects = a.status().wss_reconnects;

    let keepalive = tokio::spawn(async move {
        loop {
            match b.recv_inner(Duration::from_millis(250)).await {
                Ok(_) => {}
                Err(error) if error.code == ErrorCode::ConnectionTimeout => {}
                Err(_) => break,
            }
        }
    });
    let started = tokio::time::Instant::now();
    let mut pings = 0;
    while started.elapsed() < Duration::from_millis(ttl_ms + 3_500) {
        a.ping(Duration::from_secs(2))
            .await
            .expect("WSS ping must survive ticket renewal");
        pings += 1;
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(pings >= 8);
    let status = a.status();
    let ticket = status.relay_ticket.expect("relay ticket status");
    assert!(ticket.renewals >= 1, "no WSS renewal occurred: {ticket:?}");
    assert_eq!(
        ticket.registration,
        RelayRegistrationState::Confirmed,
        "in-band WSS renewal was not confirmed: {ticket:?}"
    );
    assert!(
        !matches!(
            ticket.state,
            RelayTicketState::Expired | RelayTicketState::Failed
        ),
        "WSS authorization did not stay valid: {ticket:?}"
    );
    assert_eq!(a.epoch(), initial_epoch, "renewal must not rebuild Noise");
    assert_eq!(
        a.status().wss_reconnects,
        initial_reconnects,
        "in-band renewal must not reconnect the WebSocket"
    );

    keepalive.abort();
    let _ = a.close().await;
    task.abort();
}
