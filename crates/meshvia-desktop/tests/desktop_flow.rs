//! Desktop service integration against a real local controller.
//!
//! Proves the user-visible desktop flows without a CLI process: identity,
//! controller pinning, network creation, invite/approve pairing, one-time
//! trust persistence across a restart, remote grant persistence and
//! revocation.

use std::sync::Arc;

use meshvia_controller::{router, Controller};
use meshvia_desktop::{
    DesktopService, InboundRemotePolicy, RemoteService, SharePurpose, ShareService,
};

struct TestController {
    url: String,
    server: tokio::task::JoinHandle<()>,
    public_hex: String,
}

async fn start_controller(tag: &str) -> TestController {
    let root = std::env::temp_dir().join(format!(
        "meshvia-desktop-service-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let controller = Controller::open(
        root.join("controller.json"),
        root.join("controller.key"),
        "",
    )
    .unwrap();
    let public_hex = hex::encode(controller.controller_public());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(controller)).await.unwrap();
    });
    TestController {
        url: format!("http://{address}"),
        server,
        public_hex,
    }
}

fn temp_state(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "meshvia-desktop-state-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

async fn pair_two_services(
    tag: &str,
) -> (
    TestController,
    Arc<DesktopService>,
    Arc<DesktopService>,
    std::path::PathBuf,
    meshvia_types::NetworkId,
    String,
    String,
) {
    let controller = start_controller(tag).await;
    let a = DesktopService::open_with_options(temp_state(&format!("{tag}-a")), true)
        .await
        .unwrap();
    a.set_device_name("Mac A".to_owned()).await.unwrap();
    let probe = a.probe_controller(controller.url.clone()).await.unwrap();
    assert_eq!(probe.public_hex, controller.public_hex);
    a.set_controller(controller.url.clone(), probe.public_hex)
        .await
        .unwrap();
    let network = a.create_network("home".to_owned()).await.unwrap();
    let invite = a.create_invite(network.network_id).await.unwrap();

    let b_state = temp_state(&format!("{tag}-b"));
    let b = DesktopService::open_with_options(&b_state, true)
        .await
        .unwrap();
    b.set_device_name("Mac B".to_owned()).await.unwrap();
    b.set_controller(controller.url.clone(), controller.public_hex.clone())
        .await
        .unwrap();
    let joined = b.request_join(invite.code).await.unwrap();
    assert_eq!(joined.network_id, network.network_id);
    assert_eq!(joined.status, "pending");
    let pending = a.pending_joins(network.network_id).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].display_name, "Mac B");
    a.approve_join(network.network_id, pending[0].pending_id.clone())
        .await
        .unwrap();
    let progress = b
        .join_status(network.network_id, joined.pending_id)
        .await
        .unwrap();
    assert_eq!(progress.status, "approved");
    let a_id = a.snapshot().await.identity.device_id;
    let b_id = b.snapshot().await.identity.device_id;
    (controller, a, b, b_state, network.network_id, a_id, b_id)
}

#[tokio::test]
async fn pairing_persists_trust_grants_and_revocation() {
    let (controller, a, b, b_state, network, a_id, b_id) = pair_two_services("pair").await;

    // A approved B explicitly and now trusts B's identity key.
    let a_snapshot = a.snapshot().await;
    let b_view = a_snapshot
        .devices
        .iter()
        .find(|device| device.device_id == b_id)
        .expect("B is in A's member directory");
    assert!(b_view.trusted);
    assert!(!b_view.connected);
    assert!(b_view
        .address_v4
        .as_deref()
        .unwrap()
        .starts_with("10.213.77."));
    assert!(b_view
        .address_v6
        .as_deref()
        .unwrap()
        .starts_with("fd7d:213:77:"));

    // B sees A as a trusted member and derives the same address A derived for
    // itself. No manual virtual IP was entered anywhere.
    let b_snapshot = b.snapshot().await;
    let a_view_from_b = b_snapshot
        .devices
        .iter()
        .find(|device| device.device_id == a_id)
        .expect("A is in B's member directory");
    assert!(a_view_from_b.trusted);
    let a_local = a_snapshot
        .devices
        .iter()
        .find(|device| device.device_id == a_id)
        .unwrap();
    assert_eq!(a_view_from_b.address_v4, a_local.address_v4);
    assert_eq!(a_view_from_b.address_v6, a_local.address_v6);

    // Remote access is independently scoped and default-deny.
    assert!(a_snapshot
        .devices
        .iter()
        .find(|device| device.device_id == b_id)
        .unwrap()
        .services
        .is_empty());
    let a_device = meshvia_connect::identity::DeviceId::parse(&a_id).unwrap();
    let b_device = meshvia_connect::identity::DeviceId::parse(&b_id).unwrap();
    // Remote access is a separate inbound decision on the target. The master
    // switch must be on even when a per-device grant exists.
    b.set_inbound_remote(InboundRemotePolicy {
        allow_trusted: true,
        ..InboundRemotePolicy::default()
    })
    .await
    .unwrap();
    b.grant_remote(a_device, RemoteService::Terminal, 0)
        .await
        .unwrap();
    let b_snapshot = b.snapshot().await;
    assert_eq!(
        b_snapshot
            .devices
            .iter()
            .find(|device| device.device_id == a_id)
            .unwrap()
            .services,
        vec![RemoteService::Terminal]
    );
    b.require_remote(a_device, RemoteService::Terminal)
        .await
        .unwrap();
    assert_eq!(
        b.require_remote(a_device, RemoteService::Files)
            .await
            .unwrap_err()
            .code,
        meshvia_types::ErrorCode::PermissionDenied
    );

    // Turning the master switch off denies even the explicit grant.
    b.set_inbound_remote(InboundRemotePolicy::default())
        .await
        .unwrap();
    assert_eq!(
        b.require_remote(a_device, RemoteService::Terminal)
            .await
            .unwrap_err()
            .code,
        meshvia_types::ErrorCode::PermissionDenied
    );
    b.set_inbound_remote(InboundRemotePolicy {
        allow_trusted: true,
        ..InboundRemotePolicy::default()
    })
    .await
    .unwrap();

    // Restart B's desktop service against the same state directory: identity,
    // network membership, one-time trust and the remote grant all persist.
    drop(b);
    let b = DesktopService::open_with_options(&b_state, true)
        .await
        .unwrap();
    b.refresh_directory().await.unwrap();
    let reopened = b.snapshot().await;
    assert_eq!(reopened.identity.device_id, b_id);
    assert_eq!(reopened.networks.len(), 1);
    assert!(
        reopened
            .devices
            .iter()
            .find(|device| device.device_id == a_id)
            .unwrap()
            .trusted
    );
    assert_eq!(reopened.remote_grants.len(), 1);
    assert_eq!(reopened.remote_grants[0].service, RemoteService::Terminal);
    assert!(reopened.inbound_remote.allow_trusted);

    // Untrusting removes the grant and the persisted decision. Connecting is
    // refused before any session is attempted.
    b.untrust_device(a_device).await.unwrap();
    assert!(b.snapshot().await.remote_grants.is_empty());
    assert_eq!(
        b.connect(network, a_device).await.unwrap_err().code,
        meshvia_types::ErrorCode::UntrustedDevice
    );

    // Revocation removes B from A's directory, trust and session eligibility.
    a.revoke_device(network, b_device).await.unwrap();
    let a_snapshot = a.snapshot().await;
    assert!(!a_snapshot
        .devices
        .iter()
        .any(|device| device.device_id == b_id));
    assert_eq!(
        a.connect(network, b_device).await.unwrap_err().code,
        meshvia_types::ErrorCode::UntrustedDevice
    );
    let refreshed = b.refresh_directory().await;
    assert!(
        refreshed.is_err(),
        "revoked device must lose controller access"
    );

    controller.server.abort();
}

#[tokio::test]
async fn controller_pin_mismatch_is_rejected() {
    let controller = start_controller("pin").await;
    let service = DesktopService::open_with_options(temp_state("pin"), true)
        .await
        .unwrap();
    let probe = service
        .probe_controller(controller.url.clone())
        .await
        .unwrap();
    let error = service
        .set_controller(controller.url.clone(), "00".repeat(32))
        .await
        .unwrap_err();
    assert_eq!(error.code, meshvia_types::ErrorCode::InvalidSignature);
    service
        .set_controller(controller.url, probe.public_hex)
        .await
        .unwrap();
    assert!(service.snapshot().await.controller.is_some());
    controller.server.abort();
}

/// Desktop Exit Node control-plane actions against a real controller.
///
/// The desktop can publish an advertisement, but publishing must never create
/// a helper activation. Controller authorization is visible and revocable;
/// "data plane ready" must match what the helper reports, never the grant
/// alone.
#[tokio::test]
async fn exit_node_control_is_real_and_never_claims_a_macos_data_plane() {
    use meshvia_gateway::exit_control::{
        ExitApplicationStatus, ExitGrantStatus, ExitNodeAvailability,
    };

    let (controller, a, b, _b_state, network, a_id, b_id) = pair_two_services("exit-control").await;

    let published = a
        .exit_node_publish(
            network,
            "Mac A Exit".to_owned(),
            Some("1.1.1.1/32".to_owned()),
            None,
        )
        .await
        .unwrap();
    assert_eq!(published.local_device_id, a_id);
    assert!(published.can_approve);
    assert!(
        published.active_exit.is_none(),
        "publishing a control-plane advertisement must not create a system activation"
    );
    assert!(!matches!(
        published.data_plane_state.as_str(),
        "active_provider" | "active_consumer"
    ));
    assert_eq!(
        published.data_plane_supported,
        published.data_plane_state != "helper_unavailable"
            && published.data_plane_state != "trust_missing"
    );
    let own = published
        .nodes
        .iter()
        .find(|node| node.provider_device_id.to_hex() == a_id)
        .expect("the provider advertisement is visible");
    // The advertisement may claim data-plane readiness only when the helper
    // observation in this same view supports it. The test host may or may not
    // have a helper installed, so assert the invariant rather than a fixed
    // machine state.
    let observed_ready = matches!(
        published.data_plane_state.as_str(),
        "ready" | "active_provider" | "active_consumer"
    );
    assert_eq!(
        own.advertisement.body.capabilities.data_plane_ready,
        observed_ready
    );
    match own.availability {
        ExitNodeAvailability::DataPlaneReady => {
            assert!(own.advertisement.body.capabilities.data_plane_ready);
        }
        ExitNodeAvailability::Advertised => {
            assert!(!own.advertisement.body.capabilities.data_plane_ready);
        }
        ExitNodeAvailability::UnsupportedType => {
            assert!(matches!(
                own.advertisement.body.capabilities.egress,
                meshvia_gateway::exit_node::EgressKind::SystemDefault
                    | meshvia_gateway::exit_node::EgressKind::Unknown
                    | meshvia_gateway::exit_node::EgressKind::ManagedProxy { .. }
            ));
        }
        other => panic!("unexpected availability for a fresh advertisement: {other:?}"),
    }

    let requested = b
        .exit_node_request(network, own.egress_id.clone(), None, None)
        .await
        .unwrap();
    assert!(requested.active_exit.is_none());
    assert!(!matches!(
        requested.data_plane_state.as_str(),
        "active_provider" | "active_consumer"
    ));
    let application = requested
        .applications
        .iter()
        .find(|application| {
            application.consumer_device_id.to_hex() == b_id
                && application.status == ExitApplicationStatus::Pending
        })
        .expect("the consumer application is real");
    let approved = a
        .exit_node_approve(network, application.application_id.clone(), None)
        .await
        .unwrap();
    let grant = approved
        .grants
        .iter()
        .find(|grant| {
            grant.consumer_device_id.to_hex() == b_id && grant.status == ExitGrantStatus::Active
        })
        .expect("the controller issued a grant");
    assert!(approved.active_exit.is_none());
    assert!(!matches!(
        approved.data_plane_state.as_str(),
        "active_provider" | "active_consumer"
    ));
    assert!(grant.expires_at_ms > grant.issued_at_ms);

    let consumer_view = b.exit_node_view(network).await.unwrap();
    assert!(consumer_view.active_exit.is_none());
    assert!(!matches!(
        consumer_view.data_plane_state.as_str(),
        "active_provider" | "active_consumer"
    ));
    assert!(consumer_view
        .grants
        .iter()
        .any(|view| view.grant_id == grant.grant_id && view.status == ExitGrantStatus::Active));

    let revoked = a
        .exit_node_revoke(
            network,
            grant.grant_id.clone(),
            Some("test revoke".to_owned()),
        )
        .await
        .unwrap();
    assert!(revoked
        .grants
        .iter()
        .any(|view| view.grant_id == grant.grant_id && view.status == ExitGrantStatus::Revoked));

    let withdrawn = a
        .exit_node_withdraw(
            network,
            own.egress_id.clone(),
            Some("test withdraw".to_owned()),
        )
        .await
        .unwrap();
    assert!(withdrawn
        .nodes
        .iter()
        .any(|node| node.egress_id == own.egress_id && node.withdrawn));

    controller.server.abort();
}

#[tokio::test]
async fn rename_reissues_the_certificate_and_reaches_the_other_device() {
    let (controller, a, b, _b_state, network, a_id, b_id) = pair_two_services("rename").await;

    a.set_device_name("Mac A · 家里".to_owned()).await.unwrap();
    b.refresh_directory().await.unwrap();
    let b_snapshot = b.snapshot().await;
    let renamed = b_snapshot
        .devices
        .iter()
        .find(|device| device.device_id == a_id)
        .expect("A remains visible");
    assert_eq!(renamed.display_name, "Mac A · 家里");

    let members = b
        .members_view(network)
        .await
        .expect("B can read the signed member directory");
    let member = members
        .members
        .iter()
        .find(|device| device.device_id == a_id)
        .unwrap();
    assert_eq!(member.display_name, "Mac A · 家里");
    assert!(!b_id.is_empty());
    controller.server.abort();
}

#[tokio::test]
async fn personal_pairing_is_one_confirmation_on_the_new_device() {
    let controller = start_controller("personal-pairing").await;
    let a = DesktopService::open_with_options(temp_state("personal-pairing-a"), true)
        .await
        .unwrap();
    a.set_device_name("First Mac".to_owned()).await.unwrap();
    let probe = a.probe_controller(controller.url.clone()).await.unwrap();
    a.set_controller(controller.url.clone(), probe.public_hex)
        .await
        .unwrap();
    let group = a.create_personal_group(false).await.unwrap();
    assert!(a.snapshot().await.personal_network_id.is_some());

    let code = a
        .begin_personal_pairing(group.network_id, false)
        .await
        .unwrap();

    let b = DesktopService::open_with_options(temp_state("personal-pairing-b"), true)
        .await
        .unwrap();
    b.set_device_name("Second Mac".to_owned()).await.unwrap();
    b.set_controller(controller.url.clone(), controller.public_hex.clone())
        .await
        .unwrap();
    let request = b.share_request(code.code).await.unwrap();
    assert_eq!(request.purpose, SharePurpose::Personal);
    assert_eq!(request.status, "pending");

    // The owner's app approves its own short-lived pairing code in the
    // background; the second device only waited for the real Controller state.
    let approved = tokio::time::timeout(std::time::Duration::from_secs(12), async {
        loop {
            let status = b.share_status(request.request_id.clone()).await.unwrap();
            if status.status == "approved" {
                break status;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    })
    .await
    .expect("personal pairing was not approved by the owner's background loop");
    assert_eq!(approved.status, "approved");
    assert_eq!(approved.purpose, SharePurpose::Personal);
    let b_snapshot = b.snapshot().await;
    assert_eq!(
        b_snapshot.personal_network_id.as_deref(),
        Some(approved.network_id.as_deref().unwrap())
    );
    // The joining Mac's one confirmation also authorizes the owner to use its
    // remote capabilities; otherwise the owner would see enabled-looking
    // actions that the joining Mac's default-deny policy always rejects.
    assert!(b_snapshot.inbound_remote.allow_trusted);
    assert_eq!(b_snapshot.remote_grants.len(), 3);
    let a_snapshot = a.snapshot().await;
    assert_eq!(a_snapshot.remote_grants.len(), 3);
    let b_device = b_snapshot.identity.device_id.clone();
    let a_view_of_b = a_snapshot
        .devices
        .iter()
        .find(|device| device.device_id == b_device)
        .expect("owner sees the newly paired device");
    assert!(a_view_of_b.trusted);
    assert_eq!(a_view_of_b.shared_direction, None);

    controller.server.abort();
}

#[tokio::test]
async fn fixed_share_code_only_requests_until_the_owner_approves_and_can_be_revoked() {
    let controller = start_controller("fixed-share").await;
    let a = DesktopService::open_with_options(temp_state("fixed-share-a"), true)
        .await
        .unwrap();
    a.set_device_name("Owner Mac".to_owned()).await.unwrap();
    let probe = a.probe_controller(controller.url.clone()).await.unwrap();
    a.set_controller(controller.url.clone(), probe.public_hex)
        .await
        .unwrap();
    let code = a.share_set_code(SharePurpose::Shared, None).await.unwrap();
    assert!(code.configured);
    let code = code.code.unwrap();

    let b = DesktopService::open_with_options(temp_state("fixed-share-b"), true)
        .await
        .unwrap();
    b.set_device_name("Requester Mac".to_owned()).await.unwrap();
    b.set_controller(controller.url.clone(), controller.public_hex.clone())
        .await
        .unwrap();

    let wrong = b.share_request("ZZZZ-ZZZZ-ZZZZ".to_owned()).await;
    assert!(wrong.is_err());

    let request = b.share_request(code.clone()).await.unwrap();
    assert_eq!(request.status, "pending");
    let before = b.share_status(request.request_id.clone()).await.unwrap();
    assert_eq!(before.status, "pending");
    assert!(before.network_id.is_none());
    assert!(b.snapshot().await.networks.is_empty());

    let owner_view = a.share_view().await;
    assert_eq!(owner_view.pending.len(), 1);
    assert_eq!(
        owner_view.pending[0].requester_device_id,
        b.snapshot().await.identity.device_id
    );

    let approved = a
        .share_approve(
            request.request_id.clone(),
            vec![ShareService::Terminal, ShareService::Exit],
        )
        .await
        .unwrap();
    assert_eq!(approved.status, "approved");
    let network_id = approved.network_id.clone().unwrap();

    let status = b.share_status(request.request_id.clone()).await.unwrap();
    assert_eq!(status.status, "approved");
    assert_eq!(status.network_id.as_deref(), Some(network_id.as_str()));
    let b_snapshot = b.snapshot().await;
    let owner = b_snapshot
        .devices
        .iter()
        .find(|device| !device.is_local)
        .expect("requester sees the owner");
    assert!(owner.trusted);
    assert_eq!(
        owner.shared_direction,
        Some(meshvia_desktop::SharedDirection::GrantedToMe)
    );
    assert_eq!(
        owner.shared_services,
        vec![ShareService::Terminal, ShareService::Exit]
    );

    let a_snapshot = a.snapshot().await;
    let requester = a_snapshot
        .devices
        .iter()
        .find(|device| !device.is_local)
        .expect("owner sees the requester in the isolated network");
    assert!(requester.trusted);
    assert_eq!(
        requester.shared_direction,
        Some(meshvia_desktop::SharedDirection::GrantedByMe)
    );
    assert_eq!(
        requester.shared_services,
        vec![ShareService::Terminal, ShareService::Exit]
    );
    assert!(a_snapshot.inbound_remote.allow_trusted);
    assert!(a_snapshot.inbound_remote.terminal);
    let raw_config = std::fs::read_to_string(&a_snapshot.config_path).unwrap();
    assert!(raw_config.contains("\"exit_provider_enabled\": true"));

    let requester_id = requester.device_id.clone();
    a.share_revoke(meshvia_connect::identity::DeviceId::parse(&requester_id).unwrap())
        .await
        .unwrap();
    assert!(a
        .snapshot()
        .await
        .devices
        .iter()
        .all(|device| device.is_local));
    let _ = b.refresh_directory().await;
    let b_after = b.snapshot().await;
    assert!(b_after.devices.iter().all(|device| device.is_local));
    assert!(b_after.networks.is_empty());

    controller.server.abort();
}
