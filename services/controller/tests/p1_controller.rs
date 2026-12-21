use std::sync::Arc;

use meshvia_connect::candidates::Candidate;
use meshvia_connect::control::{ControllerClient, InviteCode, JoinRequest};
use meshvia_connect::identity::DeviceIdentity;
use meshvia_connect::wire::SignedRequest;
use meshvia_controller::{router, Controller};
use meshvia_types::NetworkId;

fn temp_paths(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "meshvia-p1-controller-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    (root.join("state.json"), root.join("controller.key"))
}

async fn start(tag: &str) -> (Arc<Controller>, String, tokio::task::JoinHandle<()>) {
    let (state, key) = temp_paths(tag);
    let controller = Controller::open(state, key, "127.0.0.1:9533").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let served = controller.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(served)).await.unwrap();
    });
    (controller, format!("http://{address}"), server)
}

fn candidate(port: u16) -> Candidate {
    Candidate::host(format!("127.0.0.1:{port}").parse().unwrap(), "test", 100)
}

#[tokio::test]
async fn pairing_identity_signaling_and_relay_tickets_work_end_to_end() {
    let (controller, base, server) = start("e2e").await;
    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let record_a = identity_a.record("Node A");
    let record_b = identity_b.record("Node B");
    let client_a = ControllerClient::new(&base, identity_a.clone(), None).unwrap();
    let client_b = ControllerClient::new(&base, identity_b.clone(), None).unwrap();

    let info = client_a.controller_info().await.unwrap();
    let controller_public: [u8; 32] = hex::decode(&info.controller_public)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(controller_public, controller.controller_public());

    let created = client_a
        .create_network("test network", record_a.clone())
        .await
        .unwrap();
    let network = created.network.network_id;
    assert_eq!(created.network.role, "admin");

    let invite = client_a.create_invite(network).await.unwrap();
    let code = InviteCode::decode(&invite.invite_code).unwrap();
    assert_eq!(code.network_id, network);

    // Before approval, B is unknown and cannot read the member directory.
    let denied = client_b.members(network).await.unwrap_err();
    assert_eq!(denied.code, meshvia_types::ErrorCode::NetworkUnauthorized);

    let joined = client_b
        .join(JoinRequest {
            invite_code: invite.invite_code.clone(),
            device: record_b.clone(),
            display_name: "Node B".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(joined.status, "pending");

    let pending = client_a.pending_joins(network).await.unwrap();
    assert_eq!(pending.pending.len(), 1);
    assert_eq!(pending.pending[0].device.device_id, identity_b.device_id());

    let approved = client_a
        .approve_join(network, joined.pending_id.clone())
        .await
        .unwrap();
    assert_eq!(approved.member.role, "member");

    let status = client_b
        .join_status(network, joined.pending_id)
        .await
        .unwrap();
    assert_eq!(status.status, "approved");

    let members = client_b.members(network).await.unwrap();
    assert_eq!(members.members.len(), 2);
    assert!(members.revoked.is_empty());

    // The member directory is controller-signed; a client pinned to a
    // different controller key must reject it even if the request signature is
    // valid. This prevents an unauthenticated response from poisoning trust.
    let wrong_pin = ControllerClient::new(&base, identity_a.clone(), Some([9u8; 32])).unwrap();
    let error = wrong_pin.members(network).await.unwrap_err();
    assert_eq!(error.code, meshvia_types::ErrorCode::InvalidSignature);

    // Noise key rotation is published through a newer self-signed device
    // certificate; the long-term identity cannot be replaced.
    let rotated_b = identity_b.rotate_noise_key();
    let rotated_public = hex::encode(rotated_b.noise_public());
    assert_ne!(rotated_public, record_b.noise_public);
    let updated = client_b
        .update_device(network, rotated_b.record("Node B rotated"))
        .await
        .unwrap();
    assert_eq!(updated.member.device.noise_public, rotated_public);
    let members = client_a.members(network).await.unwrap();
    let member_b = members
        .members
        .iter()
        .find(|member| member.device.device_id == identity_b.device_id())
        .unwrap();
    assert_eq!(member_b.device.noise_public, rotated_public);
    let identity_c = DeviceIdentity::generate();
    let error = client_b
        .update_device(network, identity_c.record("Node C"))
        .await
        .unwrap_err();
    assert_eq!(error.code, meshvia_types::ErrorCode::InvalidDeviceId);

    // Candidate exchange is member-only and typed.
    client_b
        .publish_candidates(network, vec![candidate(5001)])
        .await
        .unwrap();
    let candidates = client_a
        .candidates(network, identity_b.device_id())
        .await
        .unwrap();
    assert_eq!(candidates.candidates.len(), 1);
    assert_eq!(candidates.candidates[0].address.port(), 5001);

    // Signaling offer/accept and controller-signed relay tickets.
    let offer = client_a
        .offer_connection(network, identity_b.device_id(), vec![candidate(5000)])
        .await
        .unwrap();
    let pending_offers = client_b.pending_offers(network).await.unwrap();
    assert_eq!(pending_offers.offers.len(), 1);
    assert_eq!(pending_offers.offers[0].session_id, offer.session_id);
    client_b
        .accept_offer(network, offer.session_id, vec![candidate(5001)])
        .await
        .unwrap();
    let status = client_a
        .offer_status(network, offer.session_id)
        .await
        .unwrap();
    assert!(status.accepted);
    assert_eq!(status.peer_candidates[0].address.port(), 5001);

    let ticket_a = client_a
        .relay_ticket(network, offer.session_id)
        .await
        .unwrap();
    let ticket_b = client_b
        .relay_ticket(network, offer.session_id)
        .await
        .unwrap();
    ticket_a
        .ticket
        .verify(
            Some(&controller_public),
            meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
        )
        .unwrap();
    ticket_b
        .ticket
        .verify(
            Some(&controller_public),
            meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
        )
        .unwrap();
    assert_eq!(ticket_a.ticket.body.session_id, offer.session_id);
    assert_eq!(ticket_b.ticket.body.session_id, offer.session_id);
    assert_eq!(
        ticket_a.ticket.body.relay_token,
        ticket_b.ticket.body.relay_token
    );
    let mut slots = [ticket_a.ticket.body.slot, ticket_b.ticket.body.slot];
    slots.sort();
    assert_eq!(slots, [0, 1]);
    assert_eq!(ticket_a.ticket.body.device_public, record_a.identity_public);
    assert_eq!(ticket_b.ticket.body.device_public, record_b.identity_public);

    // Revocation is visible and closes the member's controller access.
    let revoked = client_a
        .revoke(network, identity_b.device_id())
        .await
        .unwrap();
    assert_eq!(revoked.revoked, identity_b.device_id());
    let members = client_a.members(network).await.unwrap();
    assert_eq!(members.revoked, vec![identity_b.device_id()]);
    let denied = client_b.members(network).await.unwrap_err();
    assert_eq!(denied.code, meshvia_types::ErrorCode::DeviceRevoked);

    server.abort();
}

#[tokio::test]
async fn replayed_signed_request_is_rejected() {
    let (_controller, base, server) = start("replay").await;
    let identity = Arc::new(DeviceIdentity::generate());
    let record = identity.record("Replay Node");
    let client = ControllerClient::new(&base, identity.clone(), None).unwrap();
    let created = client
        .create_network("replay network", record)
        .await
        .unwrap();

    let request = SignedRequest::sign(
        meshvia_connect::control::MembersRequest {
            network_id: created.network.network_id,
        },
        &identity,
    )
    .unwrap();
    let http = reqwest::Client::new();
    let first = http
        .post(format!("{base}/p1/network/members"))
        .json(&request)
        .send()
        .await
        .unwrap();
    assert!(first.status().is_success());
    let second = http
        .post(format!("{base}/p1/network/members"))
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), reqwest::StatusCode::CONFLICT);
    let error: meshvia_types::MeshError = second.json().await.unwrap();
    assert_eq!(error.code, meshvia_types::ErrorCode::ReplayDetected);

    server.abort();
}

async fn setup_pair(
    tag: &str,
) -> (
    Arc<Controller>,
    String,
    tokio::task::JoinHandle<()>,
    Arc<DeviceIdentity>,
    Arc<DeviceIdentity>,
    NetworkId,
    [u8; 32],
) {
    let (controller, base, server) = start(tag).await;
    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let client_a = ControllerClient::new(&base, identity_a.clone(), None).unwrap();
    let client_b = ControllerClient::new(&base, identity_b.clone(), None).unwrap();
    let info = client_a.controller_info().await.unwrap();
    let controller_public: [u8; 32] = hex::decode(&info.controller_public)
        .unwrap()
        .try_into()
        .unwrap();
    let created = client_a
        .create_network("event network", identity_a.record("Node A"))
        .await
        .unwrap();
    let network = created.network.network_id;
    let invite = client_a.create_invite(network).await.unwrap();
    client_b
        .join(JoinRequest {
            invite_code: invite.invite_code,
            device: identity_b.record("Node B"),
            display_name: "Node B".to_owned(),
        })
        .await
        .unwrap();
    let pending = client_a.pending_joins(network).await.unwrap();
    client_a
        .approve_join(network, pending.pending[0].pending_id.clone())
        .await
        .unwrap();
    (
        controller,
        base,
        server,
        identity_a,
        identity_b,
        network,
        controller_public,
    )
}

#[tokio::test]
async fn pinned_client_rejects_wrong_controller_and_key_change() {
    let (controller, base, server, identity_a, _identity_b, network, _controller_public) =
        setup_pair("pins").await;
    let wrong_pin = ControllerClient::new(&base, identity_a.clone(), Some([9u8; 32])).unwrap();
    assert_eq!(
        wrong_pin.create_invite(network).await.unwrap_err().code,
        meshvia_types::ErrorCode::InvalidSignature
    );
    assert_eq!(
        wrong_pin.members(network).await.unwrap_err().code,
        meshvia_types::ErrorCode::InvalidSignature
    );
    assert_eq!(
        wrong_pin.verify_controller_public().await.unwrap_err().code,
        meshvia_types::ErrorCode::InvalidSignature
    );

    // A controller with a different key cannot satisfy the old pin, even with
    // the same persisted membership state. Rotation is an explicit out-of-band
    // pin replacement, never automatic trust of a new server key.
    let state = std::env::temp_dir()
        .join(format!("meshvia-p1-controller-pins-{}", std::process::id()))
        .join("state.json");
    let rotated =
        Controller::open(state, temp_paths("pins-rotated-key").1, "127.0.0.1:9533").unwrap();
    let rotated_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rotated_address = rotated_listener.local_addr().unwrap();
    let rotated_server = tokio::spawn(async move {
        axum::serve(rotated_listener, router(rotated))
            .await
            .unwrap();
    });
    let rotated_base = format!("http://{rotated_address}");
    let pinned_old = ControllerClient::new(
        &rotated_base,
        identity_a.clone(),
        Some(controller.controller_public()),
    )
    .unwrap();
    assert_eq!(
        pinned_old.members(network).await.unwrap_err().code,
        meshvia_types::ErrorCode::InvalidSignature
    );
    server.abort();
    rotated_server.abort();
}

#[tokio::test]
async fn event_long_poll_returns_immediately_on_revocation_and_heartbeats_on_timeout() {
    let (controller, base, server, identity_a, identity_b, network, controller_public) =
        setup_pair("event-push").await;
    controller.set_lease_ttl_ms(5_000);
    controller.set_event_wait_ms(300);
    let client_a = ControllerClient::new(&base, identity_a, Some(controller_public)).unwrap();
    let client_b =
        ControllerClient::new(&base, identity_b.clone(), Some(controller_public)).unwrap();

    let initial = client_b.events(network, 0).await.unwrap();
    assert!(initial.network.epoch >= 2);
    assert_eq!(initial.lease_ttl_ms, 5_000);
    assert!(initial.members.len() >= 2);

    let started = std::time::Instant::now();
    let heartbeat = client_b
        .events(network, initial.network.epoch)
        .await
        .unwrap();
    assert_eq!(heartbeat.network.epoch, initial.network.epoch);
    assert!(started.elapsed() >= std::time::Duration::from_millis(200));

    let waiting_client = client_b.clone();
    let waiting = tokio::spawn(async move {
        waiting_client
            .events(network, heartbeat.network.epoch)
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    client_a
        .revoke(network, identity_b.device_id())
        .await
        .unwrap();
    let event = tokio::time::timeout(std::time::Duration::from_secs(2), waiting)
        .await
        .expect("revocation push timed out")
        .unwrap()
        .unwrap();
    assert!(event.network.epoch >= 2);
    assert!(event.revoked.contains(&identity_b.device_id()));
    server.abort();
}

#[tokio::test]
async fn relay_grant_and_offer_survive_controller_restart() {
    let root = std::env::temp_dir().join(format!(
        "meshvia-p1-controller-restart-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let state_path = root.join("state.json");
    let key_path = root.join("controller.key");

    let first = Controller::open(&state_path, &key_path, "127.0.0.1:9533").unwrap();
    first.set_relay_ticket_ttl_ms(60_000);
    let controller_public = first.controller_public();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, router(first)).await.unwrap();
    });

    let identity_a = Arc::new(DeviceIdentity::generate());
    let identity_b = Arc::new(DeviceIdentity::generate());
    let client_a =
        ControllerClient::new(&base, identity_a.clone(), Some(controller_public)).unwrap();
    let client_b =
        ControllerClient::new(&base, identity_b.clone(), Some(controller_public)).unwrap();
    let created = client_a
        .create_network("restart network", identity_a.record("Node A"))
        .await
        .unwrap();
    let network = created.network.network_id;
    let invite = client_a.create_invite(network).await.unwrap();
    client_b
        .join(JoinRequest {
            invite_code: invite.invite_code,
            device: identity_b.record("Node B"),
            display_name: "Node B".to_owned(),
        })
        .await
        .unwrap();
    let pending = client_a.pending_joins(network).await.unwrap();
    client_a
        .approve_join(network, pending.pending[0].pending_id.clone())
        .await
        .unwrap();

    let offer = client_a
        .offer_connection(network, identity_b.device_id(), vec![candidate(5200)])
        .await
        .unwrap();
    client_b
        .accept_offer(network, offer.session_id, vec![candidate(5201)])
        .await
        .unwrap();
    let before = client_a
        .relay_ticket(network, offer.session_id)
        .await
        .unwrap()
        .ticket;
    assert_eq!(before.body.ticket_generation, 1);

    // The durable state must contain the accepted offer and the grant, not
    // only membership. Otherwise the next ticket request after a restart is a
    // 404 and a live encrypted session is stranded with no renewals.
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    assert_eq!(persisted["version"], 4);
    assert_eq!(
        persisted["grants"].as_object().unwrap().len(),
        1,
        "grant was not persisted: {persisted}"
    );
    assert_eq!(persisted["offers"].as_object().unwrap().len(), 1);
    assert!(!persisted["grants"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .is_empty());

    server.abort();
    let _ = server.await;

    // Restart from the same key and state file. Controller identity is stable
    // and both participants can still renew the accepted session.
    let second = Controller::open(&state_path, &key_path, "127.0.0.1:9533").unwrap();
    second.set_relay_ticket_ttl_ms(60_000);
    assert_eq!(second.controller_public(), controller_public);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, router(second)).await.unwrap();
    });
    let client_a =
        ControllerClient::new(&base, identity_a.clone(), Some(controller_public)).unwrap();
    let client_b =
        ControllerClient::new(&base, identity_b.clone(), Some(controller_public)).unwrap();
    let after = client_a
        .relay_ticket(network, offer.session_id)
        .await
        .expect("grant must survive a controller restart")
        .ticket;
    assert_eq!(after.body.relay_token, before.body.relay_token);
    assert_eq!(after.body.ticket_generation, before.body.ticket_generation);
    assert_eq!(
        after.body.expires_at_ms, before.body.expires_at_ms,
        "restart must not forge a renewed expiry"
    );
    after
        .verify(
            Some(&controller_public),
            meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
        )
        .unwrap();
    let after_b = client_b
        .relay_ticket(network, offer.session_id)
        .await
        .expect("responder grant must survive a restart")
        .ticket;
    assert_eq!(after_b.body.relay_token, after.body.relay_token);

    // Revocation is persisted and removes the durable grant. A restart must
    // never resurrect a revoked device or its session authorization.
    client_a
        .revoke(network, identity_b.device_id())
        .await
        .unwrap();
    server.abort();
    let _ = server.await;
    let third = Controller::open(&state_path, &key_path, "127.0.0.1:9533").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, router(third)).await.unwrap();
    });
    let client_a = ControllerClient::new(&base, identity_a.clone(), None).unwrap();
    let client_b = ControllerClient::new(&base, identity_b.clone(), None).unwrap();
    assert_eq!(
        client_b.members(network).await.unwrap_err().code,
        meshvia_types::ErrorCode::DeviceRevoked
    );
    assert!(client_a
        .relay_ticket(network, offer.session_id)
        .await
        .is_err());
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    assert!(persisted["grants"].as_object().unwrap().is_empty());
    assert!(persisted["offers"].as_object().unwrap().is_empty());

    server.abort();
}

#[tokio::test]
async fn v1_state_file_without_offers_or_grants_migrates() {
    let (state, key) = temp_paths("v1-migrate");
    std::fs::write(
        &state,
        serde_json::json!({
            "version": 1,
            "networks": {},
            "invites": {},
            "pending": {}
        })
        .to_string(),
    )
    .unwrap();
    let controller = Controller::open(&state, &key, "").unwrap();
    assert_eq!(controller.controller_public().len(), 32);
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    assert_eq!(persisted["version"], 4);
    assert!(persisted["exit_nodes"].as_object().unwrap().is_empty());
    assert!(persisted["exit_applications"]
        .as_object()
        .unwrap()
        .is_empty());
    assert!(persisted["exit_grants"].as_object().unwrap().is_empty());
    assert!(persisted["exit_audit"].as_array().unwrap().is_empty());
    assert!(persisted["share_codes"].as_object().unwrap().is_empty());
    assert!(persisted["share_requests"].as_object().unwrap().is_empty());
}

#[tokio::test]
async fn version_two_state_migrates_with_empty_exit_state() {
    let (state, key) = temp_paths("v2-migrate");
    std::fs::write(
        &state,
        serde_json::json!({
            "version": 2,
            "networks": {},
            "invites": {},
            "pending": {},
            "offers": {},
            "grants": {}
        })
        .to_string(),
    )
    .unwrap();
    let controller = Controller::open(&state, &key, "").unwrap();
    assert_eq!(controller.controller_public().len(), 32);
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    assert_eq!(persisted["version"], 4);
    assert!(persisted["exit_nodes"].as_object().unwrap().is_empty());
    assert!(persisted["exit_applications"]
        .as_object()
        .unwrap()
        .is_empty());
    assert!(persisted["exit_grants"].as_object().unwrap().is_empty());
    assert!(persisted["exit_audit"].as_array().unwrap().is_empty());
    assert!(persisted["share_codes"].as_object().unwrap().is_empty());
    assert!(persisted["share_requests"].as_object().unwrap().is_empty());
}

#[tokio::test]
async fn relay_ticket_renews_after_offer_expiry_with_stable_token() {
    use std::time::Duration;

    let (controller, base, server, identity_a, identity_b, network, _public) =
        setup_pair("renewal").await;
    controller.set_relay_ticket_ttl_ms(5_000);
    controller.set_offer_ttl_ms(1_000);
    let client_a = ControllerClient::new(&base, identity_a.clone(), None).unwrap();
    let client_b = ControllerClient::new(&base, identity_b.clone(), None).unwrap();

    let offer = client_a
        .offer_connection(network, identity_b.device_id(), vec![candidate(5100)])
        .await
        .unwrap();
    client_b
        .accept_offer(network, offer.session_id, vec![candidate(5101)])
        .await
        .unwrap();

    let first = client_a
        .relay_ticket(network, offer.session_id)
        .await
        .unwrap()
        .ticket;
    let first_b = client_b
        .relay_ticket(network, offer.session_id)
        .await
        .unwrap()
        .ticket;
    assert_eq!(first.body.relay_token, first_b.body.relay_token);
    assert_eq!(first.body.ticket_generation, 1);
    assert_eq!(first.body.expires_at_ms, first_b.body.expires_at_ms);

    // The offer record expires after one second. The accepted relay grant is
    // the durable session authority and must still renew both participants.
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    let after_offer = client_b
        .relay_ticket(network, offer.session_id)
        .await
        .expect("grant must outlive the offer");
    assert_eq!(after_offer.ticket.body.relay_token, first.body.relay_token);
    assert_eq!(after_offer.ticket.body.ticket_generation, 1);

    // Enter the controller's renewal window (remaining <= TTL/2).
    tokio::time::sleep(Duration::from_millis(1_600)).await;
    let renewed = client_a
        .relay_ticket(network, offer.session_id)
        .await
        .unwrap()
        .ticket;
    assert_eq!(renewed.body.relay_token, first.body.relay_token);
    assert!(renewed.body.ticket_generation > first.body.ticket_generation);
    assert!(renewed.body.expires_at_ms > first.body.expires_at_ms);
    let renewed_b = client_b
        .relay_ticket(network, offer.session_id)
        .await
        .unwrap()
        .ticket;
    assert_eq!(
        renewed_b.body.ticket_generation,
        renewed.body.ticket_generation
    );
    assert_eq!(renewed_b.body.expires_at_ms, renewed.body.expires_at_ms);

    // Revocation removes the grant for both participants; a revoked device can
    // never renew, and its peer must not keep the session authorization alive.
    client_a
        .revoke(network, identity_b.device_id())
        .await
        .unwrap();
    assert_eq!(
        client_b
            .relay_ticket(network, offer.session_id)
            .await
            .unwrap_err()
            .code,
        meshvia_types::ErrorCode::DeviceRevoked
    );
    assert!(client_a
        .relay_ticket(network, offer.session_id)
        .await
        .is_err());

    server.abort();
}

#[tokio::test]
async fn voice_signaling_checks_membership_and_delivers_only_to_the_target() {
    use meshvia_connect::voice::{
        DescriptionKind, VoiceOperation as Op, VoiceOutgoing, VoiceRequest, VoiceResponse,
        VOICE_PATH, VOICE_RESPONSE,
    };
    use meshvia_types::ErrorCode;

    async fn voice(
        client: &ControllerClient,
        network_id: NetworkId,
        operation: Op,
    ) -> Result<VoiceResponse, meshvia_types::MeshError> {
        client
            .verified_control_request(
                VOICE_PATH,
                VoiceRequest {
                    network_id,
                    operation,
                },
                VOICE_RESPONSE,
            )
            .await
    }

    let (controller, base, server) = start("voice").await;
    let pin = Some(controller.controller_public());
    let host_id = Arc::new(DeviceIdentity::generate());
    let host = ControllerClient::new(&base, host_id.clone(), pin).unwrap();
    let network = host
        .create_network("Voice tests", host_id.record("Host"))
        .await
        .unwrap()
        .network
        .network_id;
    let VoiceResponse::Active {
        room_id,
        participant_id: host_slot,
        ..
    } = voice(&host, network, Op::Create).await.unwrap()
    else {
        panic!("room was not created");
    };
    let mut members = Vec::new();
    for name in ["One", "Two", "Three"] {
        let identity = Arc::new(DeviceIdentity::generate());
        let client = ControllerClient::new(&base, identity.clone(), pin).unwrap();
        let join_room = || Op::Join {
            room_id: room_id.clone(),
        };
        assert_eq!(
            voice(&client, network, join_room()).await.unwrap_err().code,
            ErrorCode::NetworkUnauthorized
        );
        let invite = host.create_invite(network).await.unwrap();
        let pending = client
            .join(JoinRequest {
                invite_code: invite.invite_code,
                device: identity.record(name),
                display_name: name.into(),
            })
            .await
            .unwrap();
        host.approve_join(network, pending.pending_id)
            .await
            .unwrap();
        members.push((identity, client));
    }
    let join_room = || Op::Join {
        room_id: room_id.clone(),
    };
    let VoiceResponse::Active {
        participant_id: first,
        ..
    } = voice(&members[0].1, network, join_room()).await.unwrap()
    else {
        panic!("first member could not join");
    };
    let VoiceResponse::Active {
        participant_id: second,
        participants,
        ..
    } = voice(&members[1].1, network, join_room()).await.unwrap()
    else {
        panic!("second member could not join");
    };
    assert_eq!(participants.len(), 3);
    assert_eq!(
        voice(&members[2].1, network, join_room())
            .await
            .unwrap_err()
            .code,
        ErrorCode::LifecycleBusy
    );

    let other_network = members[0]
        .1
        .create_network("Other", members[0].0.record("Other host"))
        .await
        .unwrap()
        .network
        .network_id;
    assert_eq!(
        voice(&members[0].1, other_network, join_room())
            .await
            .unwrap_err()
            .code,
        ErrorCode::SessionExpired
    );
    let exchange = |participant_id: &str, ack, outgoing| Op::Exchange {
        room_id: room_id.clone(),
        participant_id: participant_id.to_owned(),
        ack,
        outgoing,
    };
    assert_eq!(
        voice(&members[1].1, network, exchange(&first, 0, None))
            .await
            .unwrap_err()
            .code,
        ErrorCode::SessionExpired
    );

    let send = VoiceOutgoing {
        destination: first.clone(),
        sequence: 1,
        kind: DescriptionKind::Offer,
        sdp: "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\n".into(),
    };
    for _ in 0..2 {
        voice(&host, network, exchange(&host_slot, 0, Some(send.clone())))
            .await
            .unwrap();
    }
    let VoiceResponse::Active { signal: None, .. } =
        voice(&members[1].1, network, exchange(&second, 0, None))
            .await
            .unwrap()
    else {
        panic!("signal leaked to a different participant");
    };
    for _ in 0..2 {
        let VoiceResponse::Active {
            signal: Some(signal),
            ..
        } = voice(&members[0].1, network, exchange(&first, 0, None))
            .await
            .unwrap()
        else {
            panic!("signal was lost before acknowledgement");
        };
        assert_eq!(signal.source, host_slot);
        assert_eq!(signal.sequence, 1);
    }
    let VoiceResponse::Active { signal: None, .. } =
        voice(&members[0].1, network, exchange(&first, 1, None))
            .await
            .unwrap()
    else {
        panic!("duplicate signal remained after acknowledgement");
    };

    host.revoke(network, members[0].0.device_id())
        .await
        .unwrap();
    assert_eq!(
        voice(&members[0].1, network, exchange(&first, 1, None))
            .await
            .unwrap_err()
            .code,
        ErrorCode::DeviceRevoked
    );
    let VoiceResponse::Active { participants, .. } =
        voice(&host, network, exchange(&host_slot, 0, None))
            .await
            .unwrap()
    else {
        panic!("room was unavailable");
    };
    assert_eq!(participants.len(), 2);
    assert!(participants.iter().all(|person| person.id != first));
    server.abort();
}
