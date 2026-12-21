//! P1-B exit-node control-plane integration over the real controller HTTP API.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use meshvia_connect::control::{ControllerClient, InviteCode, JoinRequest};
use meshvia_connect::identity::DeviceIdentity;
use meshvia_controller::{router, Controller};
use meshvia_gateway::exit_control::{
    build_advertisement, egress_id, ExitApplicationStatus, ExitGrantStatus, ExitNodeAvailability,
    ExitNodeControlClient, RequestExitNodeRequest, EXIT_NODE_API_VERSION,
};
use meshvia_gateway::exit_node::{EgressKind, ExitNodeCapabilities, RouteScope};
use meshvia_types::NetworkId;

struct TestController {
    controller: Arc<Controller>,
    base: String,
    server: tokio::task::JoinHandle<()>,
    state: PathBuf,
    key: PathBuf,
}

async fn start(tag: &str) -> TestController {
    let root =
        std::env::temp_dir().join(format!("meshvia-exit-control-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let state = root.join("state.json");
    let key = root.join("controller.key");
    let controller = Controller::open(&state, &key, "").unwrap();
    let (base, server) = serve(controller.clone()).await;
    TestController {
        controller,
        base,
        server,
        state,
        key,
    }
}

async fn serve(controller: Arc<Controller>) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(controller)).await.unwrap();
    });
    (format!("http://{address}"), server)
}

impl TestController {
    async fn restart(self) -> TestController {
        self.server.abort();
        let _ = self.server.await;
        let controller = Controller::open(&self.state, &self.key, "").unwrap();
        let (base, server) = serve(controller.clone()).await;
        TestController {
            controller,
            base,
            server,
            state: self.state,
            key: self.key,
        }
    }
}

struct Members {
    admin: Arc<DeviceIdentity>,
    consumer: Arc<DeviceIdentity>,
    network: NetworkId,
    controller_public: [u8; 32],
}

async fn network_with_two(tc: &TestController) -> Members {
    let admin = Arc::new(DeviceIdentity::generate());
    let consumer = Arc::new(DeviceIdentity::generate());
    let client_admin = ControllerClient::new(&tc.base, admin.clone(), None).unwrap();
    let client_consumer = ControllerClient::new(&tc.base, consumer.clone(), None).unwrap();
    let info = client_admin.controller_info().await.unwrap();
    assert_eq!(info.exit_node_api, EXIT_NODE_API_VERSION);
    let controller_public: [u8; 32] = hex::decode(&info.controller_public)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(controller_public, tc.controller.controller_public());
    let created = client_admin
        .create_network("exit network", admin.record("Provider"))
        .await
        .unwrap();
    let network = created.network.network_id;
    let invite = client_admin.create_invite(network).await.unwrap();
    let code = InviteCode::decode(&invite.invite_code).unwrap();
    assert_eq!(code.network_id, network);
    let joined = client_consumer
        .join(JoinRequest {
            invite_code: invite.invite_code,
            device: consumer.record("Consumer"),
            display_name: "Consumer".to_owned(),
        })
        .await
        .unwrap();
    client_admin
        .approve_join(network, joined.pending_id)
        .await
        .unwrap();
    Members {
        admin,
        consumer,
        network,
        controller_public,
    }
}

fn provider_advertisement(
    identity: &DeviceIdentity,
    network: NetworkId,
    generation: u64,
) -> meshvia_gateway::exit_node::SignedExitNodeAdvertisement {
    build_advertisement(
        network,
        identity,
        meshvia_gateway::exit_control::AdvertisementSpec {
            display_name: "Home exit".to_owned(),
            capabilities: ExitNodeCapabilities {
                ipv4: true,
                ipv6: false,
                tcp: true,
                udp: true,
                icmp: true,
                dns: true,
                egress: EgressKind::PhysicalInterface {
                    interface: Some("en0".to_owned()),
                },
                data_plane_ready: true,
            },
            route_scope: RouteScope {
                full_ipv4: true,
                full_ipv6: false,
                prefixes: vec![meshvia_gateway::exit_node::RoutePrefix::default_v4()],
            },
            dns_servers: vec!["1.1.1.1".parse().unwrap()],
            mtu: 1280,
            generation,
            ttl_ms: 60_000,
        },
    )
    .unwrap()
}

#[tokio::test]
async fn publish_discover_request_approve_revoke_and_restart() {
    let tc = start("lifecycle").await;
    let members = network_with_two(&tc).await;
    let admin_client = ControllerClient::new(&tc.base, members.admin.clone(), None).unwrap();
    let consumer_client = ControllerClient::new(&tc.base, members.consumer.clone(), None).unwrap();
    let admin_exit = ExitNodeControlClient::new(&admin_client, members.controller_public);
    let consumer_exit = ExitNodeControlClient::new(&consumer_client, members.controller_public);

    let advertisement = provider_advertisement(&members.admin, members.network, 1);
    let published = admin_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: members.network,
            advertisement: advertisement.clone(),
        })
        .await
        .unwrap();
    assert_eq!(published.availability, ExitNodeAvailability::DataPlaneReady);
    assert_eq!(
        published.egress_id,
        egress_id(members.network, members.admin.device_id())
    );

    // Idempotent publish with the same generation and content.
    let published_again = admin_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: members.network,
            advertisement,
        })
        .await
        .unwrap();
    assert_eq!(published_again.egress_id, published.egress_id);

    // The consumer discovers it, but has no authorization yet.
    let list = consumer_exit.list(members.network).await.unwrap();
    assert_eq!(list.nodes.len(), 1);
    assert_eq!(list.nodes[0].egress_id, published.egress_id);
    assert_eq!(list.nodes[0].provider_device_id, members.admin.device_id());
    assert!(list.my_grants.is_empty());
    assert!(list.my_applications.is_empty());

    // Member cannot approve its own request.
    let request = consumer_exit
        .request(RequestExitNodeRequest {
            network_id: members.network,
            egress_id: published.egress_id.clone(),
            consumer_ipv4: Some("10.213.77.251".parse().unwrap()),
            consumer_ipv6: None,
        })
        .await
        .unwrap();
    assert_eq!(request.application.status, ExitApplicationStatus::Pending);
    let application_id = request.application.application_id.clone();
    let denied = consumer_exit
        .approve(members.network, &application_id, None)
        .await
        .unwrap_err();
    assert_eq!(denied.code, meshvia_types::ErrorCode::NetworkUnauthorized);

    // Administrator approval produces a controller-signed grant bound to the
    // network, exit device, consumer device and overlay address.
    let approved = admin_exit
        .approve(members.network, &application_id, Some(30_000))
        .await
        .unwrap();
    assert_eq!(approved.application.status, ExitApplicationStatus::Approved);
    assert_eq!(
        approved.grant.body.grantee_device_id,
        members.consumer.device_id()
    );
    assert_eq!(
        approved.grant.body.exit_node_device_id,
        members.admin.device_id()
    );
    assert_eq!(
        approved.grant.body.consumer_ipv4,
        Some("10.213.77.251".parse::<Ipv4Addr>().unwrap())
    );
    assert_eq!(approved.grant.body.generation, 1);
    let grant_id = approved.grant.body.grant_id.clone();

    let consumer_list = consumer_exit.list(members.network).await.unwrap();
    assert_eq!(consumer_list.my_grants.len(), 1);
    assert_eq!(consumer_list.my_grants[0].status, ExitGrantStatus::Active);
    assert_eq!(consumer_list.my_grants[0].grant_id, grant_id);

    // A same-generation validity refresh extends the advertisement without
    // changing the offer and must not revoke the active grant.
    tokio::time::sleep(Duration::from_millis(5)).await;
    let refreshed = provider_advertisement(&members.admin, members.network, 1);
    assert!(
        refreshed.body.expires_at_ms > published.advertisement.body.expires_at_ms,
        "the refresh must extend the advertisement window"
    );
    admin_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: members.network,
            advertisement: refreshed.clone(),
        })
        .await
        .unwrap();
    let consumer_list = consumer_exit.list(members.network).await.unwrap();
    assert_eq!(consumer_list.nodes[0].advertisement.body.generation, 1);
    assert_eq!(
        consumer_list.nodes[0].advertisement.body.expires_at_ms,
        refreshed.body.expires_at_ms
    );
    assert_eq!(consumer_list.my_grants[0].status, ExitGrantStatus::Active);

    let provider_status = admin_exit.status(members.network).await.unwrap();
    assert_eq!(provider_status.grants.len(), 1);
    assert_eq!(provider_status.grants[0].grant_id, grant_id);

    // Revocation is visible to both sides through the real API.
    let ack = admin_exit
        .revoke(members.network, &grant_id, "admin revoked")
        .await
        .unwrap();
    assert_eq!(ack.status, "revoked");
    let consumer_list = consumer_exit.list(members.network).await.unwrap();
    assert_eq!(consumer_list.my_grants[0].status, ExitGrantStatus::Revoked);
    assert!(consumer_list.my_grants[0].revocation.is_some());
    let provider_status = admin_exit.status(members.network).await.unwrap();
    assert_eq!(provider_status.grants[0].status, ExitGrantStatus::Revoked);

    // Idempotent revoke.
    admin_exit
        .revoke(members.network, &grant_id, "admin revoked")
        .await
        .unwrap();

    // Restart: advertisement, application and revocation survive.
    let tc = tc.restart().await;
    let admin_client = ControllerClient::new(&tc.base, members.admin.clone(), None).unwrap();
    let consumer_client = ControllerClient::new(&tc.base, members.consumer.clone(), None).unwrap();
    let admin_exit = ExitNodeControlClient::new(&admin_client, members.controller_public);
    let consumer_exit = ExitNodeControlClient::new(&consumer_client, members.controller_public);
    let list = consumer_exit.list(members.network).await.unwrap();
    assert_eq!(list.nodes.len(), 1);
    assert_eq!(list.my_grants.len(), 1);
    assert_eq!(list.my_grants[0].status, ExitGrantStatus::Revoked);
    assert!(list.my_grants[0].revocation.is_some());
    let status = admin_exit.status(members.network).await.unwrap();
    assert_eq!(status.grants[0].status, ExitGrantStatus::Revoked);
}

#[tokio::test]
async fn reapproval_rotation_expiry_and_cross_network_isolation() {
    let tc = start("rotation").await;
    let members = network_with_two(&tc).await;
    let admin_client = ControllerClient::new(&tc.base, members.admin.clone(), None).unwrap();
    let consumer_client = ControllerClient::new(&tc.base, members.consumer.clone(), None).unwrap();
    let admin_exit = ExitNodeControlClient::new(&admin_client, members.controller_public);
    let consumer_exit = ExitNodeControlClient::new(&consumer_client, members.controller_public);

    let published = admin_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: members.network,
            advertisement: provider_advertisement(&members.admin, members.network, 1),
        })
        .await
        .unwrap();
    let first = consumer_exit
        .request(RequestExitNodeRequest {
            network_id: members.network,
            egress_id: published.egress_id.clone(),
            consumer_ipv4: Some("10.213.77.251".parse().unwrap()),
            consumer_ipv6: None,
        })
        .await
        .unwrap();
    let first_grant = admin_exit
        .approve(
            members.network,
            &first.application.application_id,
            Some(30_000),
        )
        .await
        .unwrap()
        .grant
        .body
        .grant_id
        .clone();

    // Re-approval through a fresh application must revoke the old grant.
    let second = consumer_exit
        .request(RequestExitNodeRequest {
            network_id: members.network,
            egress_id: published.egress_id.clone(),
            consumer_ipv4: Some("10.213.77.251".parse().unwrap()),
            consumer_ipv6: None,
        })
        .await
        .unwrap();
    // The active grant is returned idempotently while it is still valid.
    assert_eq!(
        second.application.grant_id.as_deref(),
        Some(first_grant.as_str())
    );
    let list = consumer_exit.list(members.network).await.unwrap();
    assert_eq!(list.my_grants.len(), 1);

    // A new advertisement generation invalidates old grants and requires a new
    // application.
    admin_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: members.network,
            advertisement: provider_advertisement(&members.admin, members.network, 2),
        })
        .await
        .unwrap();
    let list = consumer_exit.list(members.network).await.unwrap();
    assert_eq!(list.nodes[0].advertisement.body.generation, 2);
    assert_eq!(list.my_grants[0].status, ExitGrantStatus::Revoked);
    let stale_application = admin_exit
        .approve(
            members.network,
            &first.application.application_id,
            Some(30_000),
        )
        .await
        .unwrap_err();
    assert_eq!(
        stale_application.code,
        meshvia_types::ErrorCode::StaleGeneration
    );

    let third = consumer_exit
        .request(RequestExitNodeRequest {
            network_id: members.network,
            egress_id: published.egress_id.clone(),
            consumer_ipv4: Some("10.213.77.251".parse().unwrap()),
            consumer_ipv6: None,
        })
        .await
        .unwrap();
    let third_grant = admin_exit
        .approve(
            members.network,
            &third.application.application_id,
            Some(1_000),
        )
        .await
        .unwrap()
        .grant
        .body
        .grant_id
        .clone();
    assert_ne!(third_grant, first_grant);

    // Short TTL expiry is visible without a new write.
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    let list = consumer_exit.list(members.network).await.unwrap();
    assert_eq!(list.my_grants[0].status, ExitGrantStatus::Expired);

    // A second network's advertisements are invisible to members of the first.
    let other = Arc::new(DeviceIdentity::generate());
    let other_client = ControllerClient::new(&tc.base, other.clone(), None).unwrap();
    let other_network = other_client
        .create_network("other network", other.record("Other"))
        .await
        .unwrap()
        .network
        .network_id;
    other_client.create_invite(other_network).await.unwrap();
    let other_exit = ExitNodeControlClient::new(&other_client, members.controller_public);
    other_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: other_network,
            advertisement: provider_advertisement(&other, other_network, 1),
        })
        .await
        .unwrap();
    let list = consumer_exit.list(members.network).await.unwrap();
    assert!(list
        .nodes
        .iter()
        .all(|node| node.network_id == members.network));
    let denied = consumer_exit.list(other_network).await.unwrap_err();
    assert_eq!(denied.code, meshvia_types::ErrorCode::NetworkUnauthorized);
}

#[tokio::test]
async fn invalid_inputs_and_unauthorized_actors_fail_closed() {
    let tc = start("invalid").await;
    let members = network_with_two(&tc).await;
    let admin_client = ControllerClient::new(&tc.base, members.admin.clone(), None).unwrap();
    let consumer_client = ControllerClient::new(&tc.base, members.consumer.clone(), None).unwrap();
    let outsider = Arc::new(DeviceIdentity::generate());
    let outsider_client = ControllerClient::new(&tc.base, outsider.clone(), None).unwrap();
    let admin_exit = ExitNodeControlClient::new(&admin_client, members.controller_public);
    let consumer_exit = ExitNodeControlClient::new(&consumer_client, members.controller_public);
    let outsider_exit = ExitNodeControlClient::new(&outsider_client, members.controller_public);

    let mut advertisement = provider_advertisement(&members.admin, members.network, 1);
    let published = admin_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: members.network,
            advertisement: advertisement.clone(),
        })
        .await
        .unwrap();

    // A non-member cannot publish or list.
    let outsider_denied = outsider_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: members.network,
            advertisement: provider_advertisement(&outsider, members.network, 1),
        })
        .await
        .unwrap_err();
    assert_eq!(
        outsider_denied.code,
        meshvia_types::ErrorCode::NetworkUnauthorized
    );
    let outsider_list = outsider_exit.list(members.network).await.unwrap_err();
    assert_eq!(
        outsider_list.code,
        meshvia_types::ErrorCode::NetworkUnauthorized
    );

    // A tampered advertisement signature is rejected.
    advertisement.body.display_name = "tampered".to_owned();
    let tampered = admin_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: members.network,
            advertisement,
        })
        .await
        .unwrap_err();
    assert_eq!(tampered.code, meshvia_types::ErrorCode::InvalidSignature);

    // An out-of-overlay consumer address is rejected.
    let request = consumer_exit
        .request(RequestExitNodeRequest {
            network_id: members.network,
            egress_id: published.egress_id.clone(),
            consumer_ipv4: Some("192.0.2.10".parse().unwrap()),
            consumer_ipv6: None,
        })
        .await
        .unwrap_err();
    assert_eq!(request.code, meshvia_types::ErrorCode::InvalidConfiguration);

    // An invalid egress id is not found.
    let missing = consumer_exit
        .get(members.network, "eg_doesnotexist")
        .await
        .unwrap_err();
    assert_eq!(missing.code, meshvia_types::ErrorCode::ControllerRejected);

    // The provider cannot consume its own exit.
    let self_request = admin_exit
        .request(RequestExitNodeRequest {
            network_id: members.network,
            egress_id: published.egress_id.clone(),
            consumer_ipv4: Some("10.213.77.252".parse().unwrap()),
            consumer_ipv6: None,
        })
        .await
        .unwrap_err();
    assert_eq!(
        self_request.code,
        meshvia_types::ErrorCode::InvalidConfiguration
    );
}

fn make_controller_clients(base: &str, members: &Members) -> (ControllerClient, ControllerClient) {
    (
        ControllerClient::new(base, members.admin.clone(), None).unwrap(),
        ControllerClient::new(base, members.consumer.clone(), None).unwrap(),
    )
}

async fn publish_and_approve(
    admin_exit: &ExitNodeControlClient<'_>,
    consumer_exit: &ExitNodeControlClient<'_>,
    members: &Members,
    ttl_ms: u64,
) -> String {
    let published = admin_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: members.network,
            advertisement: provider_advertisement(&members.admin, members.network, 1),
        })
        .await
        .unwrap();
    let request = consumer_exit
        .request(RequestExitNodeRequest {
            network_id: members.network,
            egress_id: published.egress_id,
            consumer_ipv4: Some("10.213.77.251".parse().unwrap()),
            consumer_ipv6: None,
        })
        .await
        .unwrap();
    let approved = admin_exit
        .approve(
            members.network,
            &request.application.application_id,
            Some(ttl_ms),
        )
        .await
        .unwrap();
    approved.grant.body.grant_id
}

#[tokio::test]
async fn renewal_extends_the_grant_and_never_revives_it() {
    let tc = start("renewal").await;
    let members = network_with_two(&tc).await;
    let grant_id;
    {
        let (admin_client, consumer_client) = make_controller_clients(&tc.base, &members);
        let admin_exit = ExitNodeControlClient::new(&admin_client, members.controller_public);
        let consumer_exit = ExitNodeControlClient::new(&consumer_client, members.controller_public);
        grant_id = publish_and_approve(&admin_exit, &consumer_exit, &members, 10_000).await;

        let first = consumer_exit
            .list(members.network)
            .await
            .unwrap()
            .my_grants
            .into_iter()
            .find(|grant| grant.grant_id == grant_id)
            .unwrap();
        assert_eq!(first.grant_generation, 1);
        let first_expiry = first.expires_at_ms;

        let renewed = consumer_exit
            .renew(members.network, &grant_id, 1)
            .await
            .unwrap();
        assert_eq!(renewed.grant.body.grant_id, grant_id);
        assert_eq!(renewed.grant.body.grant_generation, 2);
        assert!(renewed.grant.expires_at_ms > first_expiry);
        assert_eq!(renewed.grant.body.route_scope, first.grant.body.route_scope);
        assert_eq!(
            renewed.grant.body.consumer_ipv4,
            first.grant.body.consumer_ipv4
        );

        // The provider can renew the same grant; a caller that is behind gets the
        // current grant (no time extension) rather than an error or a rollback.
        let catch_up = admin_exit
            .renew(members.network, &grant_id, 1)
            .await
            .unwrap();
        assert_eq!(catch_up.grant.body.grant_generation, 2);
        assert_eq!(catch_up.grant.expires_at_ms, renewed.grant.expires_at_ms);

        // A caller claiming a future generation is rejected.
        let future = admin_exit
            .renew(members.network, &grant_id, 9)
            .await
            .unwrap_err();
        assert_eq!(future.code, meshvia_types::ErrorCode::StaleGeneration);

        // Revocation wins over every later renewal attempt.
        admin_exit
            .revoke(members.network, &grant_id, "closed")
            .await
            .unwrap();
        let after_revoke = consumer_exit
            .renew(members.network, &grant_id, 2)
            .await
            .unwrap_err();
        assert_eq!(
            after_revoke.code,
            meshvia_types::ErrorCode::InvalidStateTransition
        );
    }
    // A restart keeps the revocation; renewal still cannot revive it.
    let tc = tc.restart().await;
    let consumer_client = ControllerClient::new(&tc.base, members.consumer.clone(), None).unwrap();
    let consumer_exit = ExitNodeControlClient::new(&consumer_client, members.controller_public);
    let after_restart = consumer_exit
        .renew(members.network, &grant_id, 2)
        .await
        .unwrap_err();
    assert_eq!(
        after_restart.code,
        meshvia_types::ErrorCode::InvalidStateTransition
    );
}

#[tokio::test]
async fn renewal_is_refused_after_expiry() {
    let tc = start("renew-expiry").await;
    let members = network_with_two(&tc).await;
    let (admin_client, consumer_client) = make_controller_clients(&tc.base, &members);
    let admin_exit = ExitNodeControlClient::new(&admin_client, members.controller_public);
    let consumer_exit = ExitNodeControlClient::new(&consumer_client, members.controller_public);
    let grant_id = publish_and_approve(&admin_exit, &consumer_exit, &members, 1_000).await;
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    let error = consumer_exit
        .renew(members.network, &grant_id, 1)
        .await
        .unwrap_err();
    assert_eq!(error.code, meshvia_types::ErrorCode::InvalidStateTransition);
    let expired = consumer_exit
        .list(members.network)
        .await
        .unwrap()
        .my_grants
        .into_iter()
        .find(|grant| grant.grant_id == grant_id)
        .unwrap();
    assert_eq!(expired.status, ExitGrantStatus::Expired);
}

#[tokio::test]
async fn a_renewal_that_races_a_revocation_cannot_mint_after_it() {
    let tc = start("renew-race").await;
    let members = network_with_two(&tc).await;
    let admin_client = ControllerClient::new(&tc.base, members.admin.clone(), None).unwrap();
    let consumer_client = ControllerClient::new(&tc.base, members.consumer.clone(), None).unwrap();
    let admin_exit = ExitNodeControlClient::new(&admin_client, members.controller_public);
    let consumer_exit = ExitNodeControlClient::new(&consumer_client, members.controller_public);
    let published = admin_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: members.network,
            advertisement: provider_advertisement(&members.admin, members.network, 1),
        })
        .await
        .unwrap();
    let request = consumer_exit
        .request(RequestExitNodeRequest {
            network_id: members.network,
            egress_id: published.egress_id,
            consumer_ipv4: Some("10.213.77.251".parse().unwrap()),
            consumer_ipv6: None,
        })
        .await
        .unwrap();
    let grant_id = admin_exit
        .approve(
            members.network,
            &request.application.application_id,
            Some(30_000),
        )
        .await
        .unwrap()
        .grant
        .body
        .grant_id
        .clone();

    let (renew_result, revoke_result) = tokio::join!(
        consumer_exit.renew(members.network, &grant_id, 1),
        admin_exit.revoke(members.network, &grant_id, "raced with renewal"),
    );
    revoke_result.unwrap();
    if let Ok(response) = renew_result {
        // A renewal that won the race was valid when the controller signed
        // it; the persisted revocation must still win for every later call.
        assert_eq!(response.grant.body.grant_id, grant_id);
    }
    let after = consumer_exit
        .renew(members.network, &grant_id, 2)
        .await
        .unwrap_err();
    assert_eq!(after.code, meshvia_types::ErrorCode::InvalidStateTransition);
}

#[tokio::test]
async fn ipv6_consumer_address_is_bound_in_the_grant() {
    let tc = start("ipv6").await;
    let members = network_with_two(&tc).await;
    let admin_client = ControllerClient::new(&tc.base, members.admin.clone(), None).unwrap();
    let consumer_client = ControllerClient::new(&tc.base, members.consumer.clone(), None).unwrap();
    let admin_exit = ExitNodeControlClient::new(&admin_client, members.controller_public);
    let consumer_exit = ExitNodeControlClient::new(&consumer_client, members.controller_public);
    let mut advertisement = provider_advertisement(&members.admin, members.network, 1);
    advertisement.body.capabilities.ipv6 = true;
    advertisement.body.route_scope.full_ipv6 = true;
    advertisement
        .body
        .route_scope
        .prefixes
        .push(meshvia_gateway::exit_node::RoutePrefix::default_v6());
    let advertisement =
        meshvia_gateway::exit_node::SignedExitNodeAdvertisement::sign_with_identity(
            advertisement.body,
            &members.admin,
        )
        .unwrap();
    let published = admin_exit
        .publish(meshvia_gateway::exit_control::PublishExitNodeRequest {
            network_id: members.network,
            advertisement,
        })
        .await
        .unwrap();
    let request = consumer_exit
        .request(RequestExitNodeRequest {
            network_id: members.network,
            egress_id: published.egress_id,
            consumer_ipv4: Some("10.213.77.251".parse().unwrap()),
            consumer_ipv6: Some("fd7d:213:77::251".parse::<Ipv6Addr>().unwrap()),
        })
        .await
        .unwrap();
    let approved = admin_exit
        .approve(
            members.network,
            &request.application.application_id,
            Some(30_000),
        )
        .await
        .unwrap();
    assert_eq!(
        approved.grant.body.consumer_ipv6,
        Some("fd7d:213:77::251".parse::<Ipv6Addr>().unwrap())
    );
    assert_eq!(
        approved.grant.body.consumer_ipv4,
        Some("10.213.77.251".parse::<Ipv4Addr>().unwrap())
    );
}
