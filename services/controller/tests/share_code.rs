use std::sync::Arc;

use meshvia_connect::control::{ControllerClient, SharePurpose, ShareService};
use meshvia_connect::identity::DeviceIdentity;
use meshvia_controller::{router, Controller};
use meshvia_types::ErrorCode;
use sha2::{Digest, Sha256};

fn temp_paths(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "meshvia-share-controller-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    (root.join("state.json"), root.join("controller.key"))
}

async fn start(tag: &str) -> (String, tokio::task::JoinHandle<()>) {
    let (state, key) = temp_paths(tag);
    let controller = Controller::open(state, key, "127.0.0.1:9533").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(controller)).await.unwrap();
    });
    (format!("http://{address}"), server)
}

fn code_hash(code: &str) -> String {
    let normalized: String = code
        .chars()
        .filter(|character| !character.is_whitespace() && *character != '-')
        .flat_map(char::to_uppercase)
        .collect();
    hex::encode(Sha256::digest(normalized.as_bytes()))
}

#[tokio::test]
async fn fixed_code_requests_require_owner_approval_and_are_revocable() {
    let (base, server) = start("lifecycle").await;
    let owner = Arc::new(DeviceIdentity::generate());
    let requester = Arc::new(DeviceIdentity::generate());
    let owner_record = owner.record("Owner Mac");
    let requester_record = requester.record("Requester Mac");
    let owner_client = ControllerClient::new(&base, owner.clone(), None).unwrap();
    let requester_client = ControllerClient::new(&base, requester.clone(), None).unwrap();

    let code = "ABCD-EFGH-IJKL";
    owner_client
        .set_share_code(
            owner_record.clone(),
            code_hash(code),
            SharePurpose::Shared,
            None,
        )
        .await
        .unwrap();

    // A wrong code fails and does not create membership.
    let wrong = requester_client
        .share_request(
            requester_record.clone(),
            "Requester Mac".to_owned(),
            "ZZZZ-ZZZZ-ZZZZ".to_owned(),
        )
        .await
        .unwrap_err();
    assert_eq!(wrong.code, ErrorCode::PairingInviteInvalid);

    let request = requester_client
        .share_request(
            requester_record.clone(),
            "Requester Mac".to_owned(),
            "abcd efgh ijkl".to_owned(),
        )
        .await
        .unwrap();
    assert_eq!(request.status, "pending");
    assert_eq!(request.owner_device_id, owner.device_id());
    assert_eq!(request.owner_name, "Owner Mac");

    let pending = owner_client
        .pending_share_requests(owner_record.clone())
        .await
        .unwrap();
    assert_eq!(pending.requests.len(), 1);
    assert_eq!(pending.requests[0].request_id, request.request_id);

    let before = requester_client
        .share_status(requester_record.clone(), request.request_id.clone())
        .await
        .unwrap();
    assert_eq!(before.status, "pending");
    assert!(before.network.is_none());
    assert!(before.owner.is_none());

    let approved = owner_client
        .approve_share(
            owner_record.clone(),
            request.request_id.clone(),
            vec![ShareService::Terminal, ShareService::Exit],
        )
        .await
        .unwrap();
    assert_eq!(approved.network.role, "admin");
    assert_eq!(approved.owner.device.device_id, owner.device_id());
    assert_eq!(approved.requester.device.device_id, requester.device_id());

    let status = requester_client
        .share_status(requester_record.clone(), request.request_id.clone())
        .await
        .unwrap();
    assert_eq!(status.status, "approved");
    let network = status
        .network
        .clone()
        .expect("approved share has a network");
    assert_eq!(
        status.owner.as_ref().unwrap().device.device_id,
        owner.device_id()
    );
    assert_eq!(
        status.services,
        vec![ShareService::Terminal, ShareService::Exit]
    );

    let members = requester_client.members(network.network_id).await.unwrap();
    assert_eq!(members.members.len(), 2);

    // The owner can revoke the requester from the isolated pair network.
    owner_client
        .revoke(network.network_id, requester.device_id())
        .await
        .unwrap();
    let denied = requester_client
        .members(network.network_id)
        .await
        .unwrap_err();
    assert_eq!(denied.code, ErrorCode::DeviceRevoked);
    server.abort();
}

#[tokio::test]
async fn resetting_the_code_invalidates_new_lookups_but_keeps_existing_access() {
    let (base, server) = start("reset").await;
    let owner = Arc::new(DeviceIdentity::generate());
    let first = Arc::new(DeviceIdentity::generate());
    let second = Arc::new(DeviceIdentity::generate());
    let owner_record = owner.record("Owner Mac");
    let first_record = first.record("First Mac");
    let second_record = second.record("Second Mac");
    let owner_client = ControllerClient::new(&base, owner.clone(), None).unwrap();
    let first_client = ControllerClient::new(&base, first.clone(), None).unwrap();
    let second_client = ControllerClient::new(&base, second.clone(), None).unwrap();

    owner_client
        .set_share_code(
            owner_record.clone(),
            code_hash("AAAA-BBBB-CCCC"),
            SharePurpose::Shared,
            None,
        )
        .await
        .unwrap();
    let request = first_client
        .share_request(
            first_record.clone(),
            "First Mac".to_owned(),
            "AAAA-BBBB-CCCC".to_owned(),
        )
        .await
        .unwrap();
    let approved = owner_client
        .approve_share(
            owner_record.clone(),
            request.request_id,
            vec![ShareService::Files],
        )
        .await
        .unwrap();

    // Reset the code. The first access remains; a new code is required for
    // anyone else.
    owner_client
        .set_share_code(
            owner_record.clone(),
            code_hash("DDDD-EEEE-FFFF"),
            SharePurpose::Shared,
            None,
        )
        .await
        .unwrap();
    let old = second_client
        .share_request(
            second_record.clone(),
            "Second Mac".to_owned(),
            "AAAA-BBBB-CCCC".to_owned(),
        )
        .await
        .unwrap_err();
    assert_eq!(old.code, ErrorCode::PairingInviteInvalid);
    let fresh = second_client
        .share_request(
            second_record.clone(),
            "Second Mac".to_owned(),
            "DDDD-EEEE-FFFF".to_owned(),
        )
        .await
        .unwrap();
    assert_eq!(fresh.status, "pending");

    // Clearing removes lookup entirely.
    owner_client
        .clear_share_code(owner_record.clone(), None)
        .await
        .unwrap();
    let cleared = second_client
        .share_request(
            second_record.clone(),
            "Second Mac".to_owned(),
            "DDDD-EEEE-FFFF".to_owned(),
        )
        .await
        .unwrap_err();
    assert_eq!(cleared.code, ErrorCode::PairingInviteInvalid);
    assert_eq!(approved.network.network_id.to_hex().len(), 32);
    server.abort();
}

#[tokio::test]
async fn personal_pairing_joins_the_existing_group_without_creating_a_pair_network() {
    let (base, server) = start("personal").await;
    let owner = Arc::new(DeviceIdentity::generate());
    let requester = Arc::new(DeviceIdentity::generate());
    let owner_record = owner.record("Owner Mac");
    let requester_record = requester.record("Second Mac");
    let owner_client = ControllerClient::new(&base, owner.clone(), None).unwrap();
    let requester_client = ControllerClient::new(&base, requester.clone(), None).unwrap();

    let group = owner_client
        .create_network("Personal Mesh", owner_record.clone())
        .await
        .unwrap();
    owner_client
        .set_share_code(
            owner_record.clone(),
            code_hash("PERS-ONAL-PAIR"),
            SharePurpose::Personal,
            Some(group.network.network_id),
        )
        .await
        .unwrap();

    let request = requester_client
        .share_request(
            requester_record.clone(),
            "Second Mac".to_owned(),
            "PERS-ONAL-PAIR".to_owned(),
        )
        .await
        .unwrap();
    assert_eq!(request.purpose, SharePurpose::Personal);
    assert_eq!(request.status, "pending");

    // Before approval, the second Mac is not a member.
    let denied = requester_client
        .members(group.network.network_id)
        .await
        .unwrap_err();
    assert_eq!(denied.code, ErrorCode::NetworkUnauthorized);

    let approved = owner_client
        .approve_share(
            owner_record.clone(),
            request.request_id.clone(),
            vec![
                ShareService::Terminal,
                ShareService::Files,
                ShareService::Desktop,
                ShareService::Exit,
            ],
        )
        .await
        .unwrap();
    assert_eq!(approved.request.purpose, SharePurpose::Personal);
    assert_eq!(
        approved.request.network.unwrap().network_id,
        group.network.network_id
    );

    let status = requester_client
        .share_status(requester_record.clone(), request.request_id)
        .await
        .unwrap();
    assert_eq!(status.status, "approved");
    assert_eq!(status.purpose, SharePurpose::Personal);
    assert_eq!(status.network.unwrap().network_id, group.network.network_id);
    let members = requester_client
        .members(group.network.network_id)
        .await
        .unwrap();
    assert_eq!(members.members.len(), 2);

    owner_client
        .revoke(group.network.network_id, requester.device_id())
        .await
        .unwrap();
    let denied = requester_client
        .members(group.network.network_id)
        .await
        .unwrap_err();
    assert_eq!(denied.code, ErrorCode::DeviceRevoked);
    server.abort();
}
