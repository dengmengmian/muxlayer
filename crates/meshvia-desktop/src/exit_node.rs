//! Desktop Exit Node control-plane integration.
//!
//! The controller is the only source of authorization state. The privileged
//! helper is the only source of data-plane state. A controller grant is never
//! promoted into "traffic works"; the UI shows the helper's observed
//! capabilities/activation separately.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use meshvia_connect::control::{ControllerClient, ShareService};
use meshvia_connect::identity::DeviceId;
use meshvia_connect::wire::{now_ms, SignedByController};
use meshvia_gateway::exit_control::{
    build_advertisement, AdvertisementSpec, ExitApplicationStatus, ExitGrantStatus,
    ExitNodeAdvertisementView, ExitNodeApplicationView, ExitNodeControlClient, ExitNodeGrantView,
    ExitNodeStatusResponse, PublishExitNodeRequest, RequestExitNodeRequest,
};
use meshvia_gateway::exit_node::{
    EgressKind, ExitNodeCapabilities, ExitNodeGrantBody, RoutePrefix, RouteScope,
};
use meshvia_gateway::exit_platform::{
    ExitActivateRequest, ExitRenewRequest, ExitRole, ExitStatusView, PhysicalEgressView,
    EXIT_PLATFORM_IPC_VERSION,
};
use meshvia_types::{ErrorCode, MeshError, NetworkId};
use serde::Serialize;

use crate::exit_platform::ActiveExit;
use crate::service::DesktopService;
use crate::supervisor::{SessionState, SessionView};
use tokio::sync::Mutex as AsyncMutex;

const ADVERTISEMENT_TTL_MS: u64 = 300_000;
/// The bounded destination set used by the standing provider switch. It is
/// not a full tunnel: unlisted destinations keep the normal system route.
const DEFAULT_TEST_SCOPE: &str = "1.1.1.1/32,10.9.9.1/32,162.159.140.220/32,34.160.111.145/32";
/// Personal-group providers approve their own trusted peers' exit requests in
/// the background. A shared network is different: only an explicit fixed-code
/// grant that included Exit allows automatic approval.
fn exit_auto_approval_allowed(
    config: &crate::config::DesktopConfig,
    network_id: NetworkId,
) -> bool {
    let personal = config
        .network(network_id)
        .map(|network| network.personal)
        .unwrap_or(false);
    let shared_exit = config.shared_access.iter().any(|access| {
        access.network_id == network_id
            && access.direction == crate::config::SharedDirection::GrantedByMe
            && access.services.contains(&ShareService::Exit)
    });
    personal || shared_exit
}

fn grant_matches_offer(
    grant: &ExitNodeGrantBody,
    offer: &meshvia_gateway::exit_node::ExitNodeAdvertisementBody,
) -> bool {
    grant.network_id == offer.network_id
        && grant.exit_node_device_id == offer.device_id
        && grant.generation == offer.generation
        && grant.route_scope == offer.route_scope
        && grant.egress == offer.capabilities.egress
        && grant.dns_servers == offer.dns_servers
        && grant.allow_tcp == offer.capabilities.tcp
        && grant.allow_udp == offer.capabilities.udp
        && grant.allow_icmp == offer.capabilities.icmp
}

/// Derive forwarding permission from the grant acknowledged by Helper.
fn grant_forwarding_scope(role: ExitRole, scope: &RouteScope) -> meshvia_core::ForwardingScope {
    let mut routes: Vec<_> = scope
        .prefixes
        .iter()
        .map(|prefix| meshvia_platform::Route {
            destination: prefix.address,
            prefix_len: prefix.prefix_len,
        })
        .collect();
    if scope.full_ipv4 {
        routes.push(meshvia_platform::Route {
            destination: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            prefix_len: 0,
        });
    }
    if scope.full_ipv6 {
        routes.push(meshvia_platform::Route {
            destination: IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            prefix_len: 0,
        });
    }
    let mut forwarding = full_tunnel_forwarding_scope(role);
    match role {
        ExitRole::Consumer => {
            forwarding.peer_destinations = routes.clone();
            forwarding.peer_sources = routes;
        }
        ExitRole::Provider => {
            forwarding.local_destinations = routes.clone();
            forwarding.local_sources = routes;
        }
    }
    forwarding
}

/// The forwarding scope used while an IPv4 full-tunnel Exit is active. The
/// bridge must carry ordinary public traffic in both directions; policy still
/// denies the Mesh overlay and the Tailscale/underlay management range so an
/// exit packet can never loop back into the session itself.
pub(crate) fn full_tunnel_forwarding_scope(role: ExitRole) -> meshvia_core::ForwardingScope {
    let any = meshvia_platform::Route {
        destination: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        prefix_len: 0,
    };
    let denied = vec![
        meshvia_platform::Route {
            destination: IpAddr::V4(Ipv4Addr::new(10, 213, 77, 0)),
            prefix_len: 24,
        },
        meshvia_platform::Route {
            destination: IpAddr::V4(Ipv4Addr::new(127, 0, 0, 0)),
            prefix_len: 8,
        },
        meshvia_platform::Route {
            destination: IpAddr::V4(Ipv4Addr::new(169, 254, 0, 0)),
            prefix_len: 16,
        },
        meshvia_platform::Route {
            destination: IpAddr::V4(Ipv4Addr::new(224, 0, 0, 0)),
            prefix_len: 4,
        },
        // Test/orchestration management underlay. It must stay on its own
        // path instead of entering the Exit tunnel.
        meshvia_platform::Route {
            destination: IpAddr::V4(Ipv4Addr::new(100, 64, 0, 0)),
            prefix_len: 10,
        },
    ];
    let mut scope = meshvia_core::ForwardingScope {
        denied_destinations: denied.clone(),
        denied_sources: denied,
        ..Default::default()
    };
    match role {
        ExitRole::Consumer => {
            scope.peer_destinations = vec![any];
            scope.peer_sources = vec![any];
        }
        ExitRole::Provider => {
            scope.local_destinations = vec![any];
            scope.local_sources = vec![any];
        }
    }
    scope
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteExitView {
    pub network_id: NetworkId,
    pub local_device_id: String,
    pub role: String,
    /// True only when the privileged helper reports a usable Exit platform.
    /// This is not a statement that a particular grant carries traffic.
    pub data_plane_supported: bool,
    /// One of: helper_unavailable, trust_missing, pf_unavailable, ready,
    /// active_provider, active_consumer.
    pub data_plane_state: String,
    pub data_plane_detail: String,
    pub physical_interfaces: Vec<PhysicalEgressView>,
    /// System resolvers the helper can advertise with a full-tunnel offer.
    pub dns_servers: Vec<Ipv4Addr>,
    /// Helper is fail-closed after an interrupted full tunnel.
    pub helper_blocked: bool,
    pub blocked_reason: Option<String>,
    /// IPC version observed from the helper. Older helpers are addressed with
    /// the compatible version 2 activation request.
    pub helper_ipc_version: u16,
    /// The helper's current system-level activation, if any.
    pub active_exit: Option<ExitStatusView>,
    pub can_approve: bool,
    pub nodes: Vec<ExitNodeAdvertisementView>,
    pub applications: Vec<ExitNodeApplicationView>,
    pub grants: Vec<ExitNodeGrantView>,
    pub server_time_ms: u64,
    /// Persisted one-time provider authorization. When true the Desktop owns
    /// advertisement refresh and provider activation; the UI only shows it.
    pub provider_enabled: bool,
    /// True when the standing provider offer is an IPv4 full tunnel.
    pub provider_full_tunnel: bool,
    /// Desktop-managed data-plane session. Separate from the helper's
    /// `active_exit`: the latter is observed system state, this is the
    /// lifecycle the UI is allowed to start and stop.
    pub session: ExitSessionView,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExitSessionView {
    pub state: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tunnel_ifname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grant_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<MeshError>,
}

impl ExitSessionView {
    fn stopped() -> Self {
        Self {
            state: "stopped".to_owned(),
            detail: "No Desktop-managed Exit session is active.".to_owned(),
            role: None,
            grant_id: None,
            tunnel_ifname: None,
            expires_at_ms: None,
            grant_generation: None,
            error: None,
        }
    }
}

impl RemoteExitView {
    fn from_status(
        network_id: NetworkId,
        role: String,
        status: ExitNodeStatusResponse,
        platform: crate::exit_platform::ExitPlatformView,
    ) -> Self {
        let (state, detail) = platform_state(&platform);
        Self {
            network_id,
            local_device_id: String::new(),
            role: role.clone(),
            data_plane_supported: platform.exit_supported,
            data_plane_state: state.to_owned(),
            data_plane_detail: detail,
            physical_interfaces: platform.physical_interfaces.clone(),
            dns_servers: platform.dns_servers.clone(),
            helper_blocked: platform.blocked,
            blocked_reason: platform.blocked_reason.clone(),
            helper_ipc_version: platform.ipc_version,
            active_exit: platform.active.clone(),
            can_approve: role == "admin",
            nodes: status.nodes,
            applications: status.applications,
            grants: status.grants,
            server_time_ms: status.server_time_ms,
            provider_enabled: false,
            provider_full_tunnel: false,
            session: ExitSessionView::stopped(),
        }
    }
}

/// Human-readable platform state. The state name is derived from observed
/// helper facts, never from a controller grant.
fn platform_state(platform: &crate::exit_platform::ExitPlatformView) -> (&'static str, String) {
    if !platform.helper_reachable {
        return (
            "helper_unavailable",
            format!(
                "本机 Helper 不可达，无法证明任何 Exit 数据面能力：{}",
                platform.detail
            ),
        );
    }
    if !platform.controller_trust_configured {
        return (
            "trust_missing",
            "Helper 未配置 Controller 信任锚：Exit 激活被拒绝（不是降级运行）。".to_owned(),
        );
    }
    if !platform.pf_available {
        return (
            "pf_unavailable",
            "Helper 无法访问 PF：IPv4 转发/NAT 不可用。".to_owned(),
        );
    }
    if platform.blocked {
        return (
            "blocked",
            format!(
                "上一次全隧道未正常停止，Helper 正保持阻断；受管公网流量和 Exit DNS 不会回落到公司默认出口。{}",
                platform
                    .blocked_reason
                    .clone()
                    .unwrap_or_else(|| "点击“停止出口”恢复原网络路径。".to_owned())
            ),
        );
    }
    match &platform.active {
        Some(active) if active.role == ExitRole::Provider => (
            "active_provider",
            format!(
                "Helper 报告本机 Exit Provider 转发已激活：{} → {}（grant {}）。这是系统资源事实；Desktop 不管理该转发会话。",
                active.overlay_ipv4,
                active
                    .egress_interface
                    .clone()
                    .unwrap_or_else(|| "未知接口".to_owned()),
                active.grant_id
            ),
        ),
        Some(active) => (
            "active_consumer",
            format!(
                "Helper 报告本机已安装 {} 条 Exit 测试路由（grant {}）。Desktop 尚未管理该会话；授权不等于已连接。",
                active.routes.len(),
                active.grant_id
            ),
        ),
        None => (
            "ready",
            "Helper Exit 数据面能力可用；本机尚未激活任何 Exit 资源。授权不等于流量可用。".to_owned(),
        ),
    }
}

impl DesktopService {
    pub async fn exit_node_view(&self, network_id: NetworkId) -> Result<RemoteExitView, MeshError> {
        let (device_id, role) = self.exit_local_role(network_id).await?;
        let (controller, pin) = self.exit_controller().await?;
        let exit = ExitNodeControlClient::new(&controller, pin);
        let status = exit.status(network_id).await?;
        let platform = self.exit_platform.view().await;
        let mut view = RemoteExitView::from_status(network_id, role, status, platform);
        view.local_device_id = device_id.to_hex();
        Ok(self.finish_exit_view(view).await)
    }

    async fn finish_exit_view(&self, mut view: RemoteExitView) -> RemoteExitView {
        let config = self.config.lock().await;
        view.provider_enabled = config.exit_provider_enabled;
        view.provider_full_tunnel = config.exit_provider_full_tunnel;
        drop(config);
        view.session = self.exit_session_view().await;
        view
    }

    /// The one-time provider switch. Enabling persists the authorization and
    /// immediately advertises with the bounded test scope; disabling stops the
    /// local provider session and withdraws the advertisement. No separate
    /// publish step exists in the normal flow.
    pub async fn exit_provider_set(
        &self,
        network_id: NetworkId,
        enabled: bool,
    ) -> Result<RemoteExitView, MeshError> {
        if !enabled {
            self.exit_intent_epoch
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.set_exit_forwarding(None);
        }
        let previous = {
            let mut config = self.config.lock().await;
            let previous = config.exit_provider_enabled;
            if previous != enabled {
                config.exit_provider_enabled = enabled;
                config.save(&self.config_path)?;
            }
            previous
        };
        if enabled {
            let snapshot = self.snapshot().await;
            if matches!(
                snapshot.session.state,
                SessionState::Connected | SessionState::Degraded
            ) && snapshot.session.network == Some(network_id)
            {
                return self.exit_provider_sync(network_id).await;
            }
            return self.exit_node_view(network_id).await;
        }
        let session = self.exit_session_view().await;
        if session.role.as_deref() == Some("provider") {
            self.stop_exit_session(
                false,
                meshvia_gateway::exit_platform::ExitReleaseMode::Block,
            )
            .await?;
        }
        if previous {
            if let Ok(view) = self.exit_node_view(network_id).await {
                if let Some(own) = view
                    .nodes
                    .iter()
                    .find(|node| node.provider_device_id.to_hex() == view.local_device_id)
                {
                    let _ = self
                        .exit_node_withdraw(
                            network_id,
                            own.egress_id.clone(),
                            Some("provider disabled".to_owned()),
                        )
                        .await;
                }
            }
        }
        self.exit_node_view(network_id).await
    }

    /// Switch the standing provider offer between the bounded P1-C scope and
    /// an IPv4 full tunnel. Changing the offer changes its content, so the
    /// controller correctly supersedes grants tied to the old scope.
    pub async fn exit_provider_mode_set(
        &self,
        network_id: NetworkId,
        full_tunnel: bool,
    ) -> Result<RemoteExitView, MeshError> {
        {
            let mut config = self.config.lock().await;
            if config.exit_provider_full_tunnel != full_tunnel {
                config.exit_provider_full_tunnel = full_tunnel;
                config.save(&self.config_path)?;
            }
        }
        let status = self.status.get();
        if matches!(
            status.state,
            SessionState::Connected | SessionState::Degraded
        ) && status.network == Some(network_id)
            && self.config.lock().await.exit_provider_enabled
        {
            return self.exit_provider_sync(network_id).await;
        }
        self.exit_node_view(network_id).await
    }

    /// One-click consumer enable. Reuses an active grant; otherwise requests
    /// the chosen node, auto-approves only when this device is a network
    /// administrator, and starts the data plane. Members without approve
    /// authority get an explicit waiting-for-admin error, never a fake grant.
    pub async fn exit_session_enable(
        &self,
        network_id: NetworkId,
        egress_id: Option<String>,
    ) -> Result<RemoteExitView, MeshError> {
        let intent_epoch = self
            .exit_intent_epoch
            .load(std::sync::atomic::Ordering::SeqCst);
        let view = self.exit_node_view(network_id).await?;
        self.ensure_exit_intent(intent_epoch, "")?;
        let local = view.local_device_id.clone();
        let node = view
            .nodes
            .iter()
            .filter(|node| node.provider_device_id.to_hex() != local)
            .find(|node| {
                egress_id
                    .as_deref()
                    .map(|wanted| wanted == node.egress_id)
                    .unwrap_or(true)
            })
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "no Exit node is currently offered in this network",
                )
            })?;
        if !node.advertisement.body.capabilities.data_plane_ready {
            return Err(MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                "the Exit node is advertised but its data plane is not ready",
            ));
        }
        let existing = view
            .grants
            .iter()
            .filter(|grant| {
                grant.status == ExitGrantStatus::Active
                    && grant.egress_id == node.egress_id
                    && grant_matches_offer(&grant.grant.body, &node.advertisement.body)
                    && self
                        .ensure_exit_intent(intent_epoch, &grant.grant_id)
                        .is_ok()
                    && grant.consumer_device_id.to_hex() == local
            })
            .max_by_key(|grant| grant.expires_at_ms);
        if let Some(grant) = existing {
            return self
                .start_exit_for_intent(network_id, Some(grant.grant_id.clone()), intent_epoch)
                .await;
        }
        let requested = self
            .exit_node_request(network_id, node.egress_id.clone(), None, None)
            .await?;
        let application = requested
            .applications
            .iter()
            .filter(|application| {
                application.consumer_device_id.to_hex() == local
                    && application.egress_id == node.egress_id
                    && application.status == ExitApplicationStatus::Pending
            })
            .max_by_key(|application| application.requested_at_ms)
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "the Exit request was not recorded by the controller",
                )
            })?;
        if let Err(cancelled) = self.ensure_exit_intent(intent_epoch, "") {
            // The request itself can commit after Stop's status snapshot. A
            // stale Enable must close that pending application, never approve it.
            if let Err(cleanup) = self
                .exit_node_deny(
                    network_id,
                    application.application_id.clone(),
                    Some("desktop enable cancelled".to_owned()),
                )
                .await
            {
                return Err(MeshError::with_context(
                    cleanup.code,
                    format!(
                        "Enable cancelled: {cancelled}; Pending request cleanup failed: {cleanup}"
                    ),
                ));
            }
            return Err(cancelled);
        }
        let requested_application_id = application.application_id.clone();
        if !requested.can_approve {
            // A personal-group provider approves this request in its own
            // background loop. Wait a bounded time for the real grant instead
            // of making the user click again or pretending the request
            // succeeded.
            let deadline = now_ms().saturating_add(30_000);
            loop {
                self.ensure_exit_intent(intent_epoch, "")?;
                let latest = self.exit_node_view(network_id).await?;
                let approved = latest
                    .grants
                    .iter()
                    .filter(|grant| {
                        grant.status == ExitGrantStatus::Active
                            && grant.egress_id == node.egress_id
                            && grant_matches_offer(&grant.grant.body, &node.advertisement.body)
                            && grant.consumer_device_id.to_hex() == local
                    })
                    .max_by_key(|grant| grant.expires_at_ms);
                if let Some(grant) = approved {
                    return self
                        .start_exit_for_intent(
                            network_id,
                            Some(grant.grant_id.clone()),
                            intent_epoch,
                        )
                        .await;
                }
                if let Some(application) = latest
                    .applications
                    .iter()
                    .find(|candidate| candidate.application_id == requested_application_id)
                {
                    if matches!(
                        application.status,
                        ExitApplicationStatus::Denied | ExitApplicationStatus::Revoked
                    ) {
                        return Err(MeshError::with_context(
                            ErrorCode::PermissionDenied,
                            "the Exit request was denied or revoked by the provider",
                        ));
                    }
                }
                if now_ms() >= deadline {
                    return Err(MeshError::with_context(
                        ErrorCode::NetworkUnauthorized,
                        "Exit access is waiting for the provider to approve this Mac",
                    ));
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
        let approved = self
            .exit_node_approve(network_id, application.application_id.clone(), None)
            .await?;
        let grant = approved
            .grants
            .iter()
            .filter(|grant| {
                grant.status == ExitGrantStatus::Active
                    && grant.egress_id == node.egress_id
                    && grant_matches_offer(&grant.grant.body, &node.advertisement.body)
                    && self
                        .ensure_exit_intent(intent_epoch, &grant.grant_id)
                        .is_ok()
                    && grant.consumer_device_id.to_hex() == local
            })
            .max_by_key(|grant| grant.expires_at_ms)
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "the approved Exit grant is not active",
                )
            })?;
        self.start_exit_for_intent(network_id, Some(grant.grant_id.clone()), intent_epoch)
            .await
    }

    /// Background owner of the standing provider switch. It refreshes the
    /// advertisement before its TTL and activates/releases the provider data
    /// plane as the controller's grants change.
    pub(crate) async fn exit_provider_sync(
        &self,
        network_id: NetworkId,
    ) -> Result<RemoteExitView, MeshError> {
        let intent_epoch = self
            .exit_intent_epoch
            .load(std::sync::atomic::Ordering::SeqCst);
        let (display, full_tunnel, configured_dns) = {
            let config = self.config.lock().await;
            if !config.exit_provider_enabled {
                return self.exit_node_view(network_id).await;
            }
            (
                config.device_name.clone(),
                config.exit_provider_full_tunnel,
                config.exit_provider_dns.clone(),
            )
        };
        let snapshot = self.snapshot().await;
        // The advertisement is a Controller fact and does not need an active
        // peer session. Keeping it fresh while idle is what lets a consumer
        // discover this Mac before it connects. Provider activation below
        // still requires the matching peer session and an active grant.
        let mut view = self.exit_node_view(network_id).await?;
        let expected_scope = if full_tunnel {
            RouteScope {
                full_ipv4: true,
                full_ipv6: false,
                prefixes: vec![RoutePrefix::default_v4()],
            }
        } else {
            parse_test_scope(Some(DEFAULT_TEST_SCOPE))?
        };
        let expected_dns: Vec<IpAddr> = if full_tunnel {
            if configured_dns.is_empty() {
                view.dns_servers
                    .iter()
                    .map(|address| IpAddr::V4(*address))
                    .collect()
            } else {
                configured_dns
                    .iter()
                    .map(|address| {
                        address.trim().parse::<IpAddr>().map_err(|_| {
                            MeshError::with_context(
                                ErrorCode::InvalidConfiguration,
                                format!("exit_provider_dns contains an invalid address: {address}"),
                            )
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?
            }
        } else {
            Vec::new()
        };
        if full_tunnel && expected_dns.is_empty() {
            // A full tunnel without an exit resolver would silently keep local
            // DNS. Do not publish a partially-capable offer.
            return Ok(view);
        }
        let expected_egress = match default_egress(&view.physical_interfaces) {
            Some(egress) => egress,
            None => {
                // Without a physical interface the provider cannot offer a
                // real data plane. Do not publish a SystemDefault offer that
                // would change generation (and revoke grants) on every tick.
                return Ok(view);
            }
        };
        let platform_ready = matches!(
            view.data_plane_state.as_str(),
            "ready" | "active_provider" | "active_consumer"
        );
        let own_node = view
            .nodes
            .iter()
            .find(|node| node.provider_device_id.to_hex() == view.local_device_id);
        let content_matches = own_node
            .map(|node| {
                node.advertisement.body.display_name == display
                    && node.advertisement.body.route_scope == expected_scope
                    && node.advertisement.body.dns_servers == expected_dns
                    && node.advertisement.body.capabilities.data_plane_ready == platform_ready
                    && match &node.advertisement.body.capabilities.egress {
                        EgressKind::PhysicalInterface { interface } => {
                            interface.as_deref() == Some(expected_egress.as_str())
                        }
                        _ => false,
                    }
            })
            .unwrap_or(false);
        let expiring = own_node
            .map(|node| {
                node.advertisement.body.expires_at_ms <= view.server_time_ms.saturating_add(90_000)
            })
            .unwrap_or(false);
        if !content_matches {
            // The offer itself changed (or does not exist yet). A new
            // generation is required and the controller will supersede any
            // grants tied to the previous offer.
            view = self
                .exit_node_publish_generation(
                    network_id,
                    display,
                    expected_scope,
                    expected_dns,
                    Some(expected_egress.clone()),
                    None,
                )
                .await?;
        } else if expiring {
            // Routine liveness refresh: same generation, same offer, only a
            // new validity window. This must not revoke active grants.
            let own = own_node.expect("content match implies an own advertisement");
            view = self
                .exit_node_publish_generation(
                    network_id,
                    own.advertisement.body.display_name.clone(),
                    expected_scope,
                    expected_dns,
                    Some(expected_egress.clone()),
                    Some(own.advertisement.body.generation),
                )
                .await?;
        }
        // A personal group's owner has already made the standing "my other
        // devices may use this Mac as an exit" decision when enabling the
        // provider. Approve their pending requests in the background so the
        // consumer's single click does not wait for a page or a switch on the
        // provider. Shared networks never take this path: their requests stay
        // pending until an administrator explicitly approves them.
        let (auto_approve, trusted) = {
            let config = self.config.lock().await;
            (
                exit_auto_approval_allowed(&config, network_id),
                config
                    .trusted_devices
                    .iter()
                    .filter(|trust| trust.network_id == network_id)
                    .map(|trust| trust.device_id)
                    .collect::<std::collections::BTreeSet<_>>(),
            )
        };
        if auto_approve {
            let pending = view
                .applications
                .iter()
                .filter(|application| {
                    application.status == ExitApplicationStatus::Pending
                        && application.provider_device_id.to_hex() == view.local_device_id
                        && trusted.contains(&application.consumer_device_id)
                })
                .map(|application| application.application_id.clone())
                .take(4)
                .collect::<Vec<_>>();
            for application_id in pending {
                if let Ok(next) = self
                    .exit_node_approve(network_id, application_id, None)
                    .await
                {
                    view = next;
                }
            }
        }
        let provider_grant = view
            .grants
            .iter()
            .filter(|grant| {
                grant.status == ExitGrantStatus::Active
                    && self
                        .ensure_exit_intent(intent_epoch, &grant.grant_id)
                        .is_ok()
                    && grant.provider_device_id.to_hex() == view.local_device_id
            })
            .max_by_key(|grant| grant.expires_at_ms)
            .cloned();
        let session = self.exit_session_view().await;
        match provider_grant {
            Some(grant) => {
                let healthy = session.state == "active"
                    && session.grant_id.as_deref() == Some(grant.grant_id.as_str());
                if !healthy {
                    if session.role.as_deref() == Some("provider") {
                        self.stop_exit_session(
                            false,
                            meshvia_gateway::exit_platform::ExitReleaseMode::Block,
                        )
                        .await?;
                    }
                    if snapshot.session.peer == Some(grant.consumer_device_id) {
                        view = self
                            .start_exit_for_intent(
                                network_id,
                                Some(grant.grant_id.clone()),
                                intent_epoch,
                            )
                            .await?;
                    }
                }
            }
            None => {
                if session.role.as_deref() == Some("provider") {
                    self.stop_exit_session(
                        false,
                        meshvia_gateway::exit_platform::ExitReleaseMode::Block,
                    )
                    .await?;
                }
            }
        }
        Ok(view)
    }

    /// Publish a signed advertisement with a new generation. A new generation
    /// supersedes older grants on the controller; the UI must warn before
    /// calling this on an existing advertisement.
    pub async fn exit_node_publish(
        &self,
        network_id: NetworkId,
        display: String,
        scope: Option<String>,
        egress: Option<String>,
    ) -> Result<RemoteExitView, MeshError> {
        let scope = parse_test_scope(scope.as_deref())?;
        self.exit_node_publish_generation(network_id, display, scope, Vec::new(), egress, None)
            .await
    }

    /// Extend the validity window of the current offer without changing its
    /// generation. The controller accepts this only when the offer content is
    /// identical; active grants stay valid.
    pub async fn exit_node_refresh_advertisement(
        &self,
        network_id: NetworkId,
        display: String,
        scope: Option<String>,
        egress: Option<String>,
        generation: u64,
    ) -> Result<RemoteExitView, MeshError> {
        let scope = parse_test_scope(scope.as_deref())?;
        self.exit_node_publish_generation(
            network_id,
            display,
            scope,
            Vec::new(),
            egress,
            Some(generation),
        )
        .await
    }

    async fn exit_node_publish_generation(
        &self,
        network_id: NetworkId,
        display: String,
        scope: RouteScope,
        dns_servers: Vec<IpAddr>,
        egress: Option<String>,
        requested_generation: Option<u64>,
    ) -> Result<RemoteExitView, MeshError> {
        let display = display.trim();
        if display.is_empty() || display.chars().count() > 64 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "exit display name must be 1..=64 characters",
            ));
        }
        let (device_id, role) = self.exit_local_role(network_id).await?;
        let (controller, pin) = self.exit_controller().await?;
        let exit = ExitNodeControlClient::new(&controller, pin);
        let status = exit.status(network_id).await?;
        let platform = self.exit_platform.view().await;
        let egress = egress
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .or_else(|| default_egress(&platform.physical_interfaces));
        // A control-plane-only advertisement is still meaningful on a host
        // without an installed helper. It must never claim data-plane
        // readiness, and the controller reports SystemDefault as unsupported
        // rather than presenting it as a usable remote exit.
        let (egress, data_plane_egress) = match egress {
            Some(name) => (
                EgressKind::PhysicalInterface {
                    interface: Some(name),
                },
                true,
            ),
            None => (EgressKind::SystemDefault, false),
        };
        let route_scope = scope;
        if route_scope.full_ipv4 && dns_servers.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::SystemDnsUnsupported,
                "an IPv4 full-tunnel advertisement requires at least one exit DNS resolver",
            ));
        }
        let data_plane_ready = data_plane_egress
            && platform.exit_supported
            && platform.controller_trust_configured
            && platform.pf_available;
        let generation = match requested_generation {
            Some(generation) => generation,
            None => status
                .nodes
                .iter()
                .filter(|node| node.provider_device_id == device_id)
                .map(|node| node.advertisement.body.generation)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
        };
        let identity = self.identity.identity();
        let advertisement = build_advertisement(
            network_id,
            identity.as_ref(),
            AdvertisementSpec {
                display_name: display.to_owned(),
                capabilities: ExitNodeCapabilities {
                    ipv4: true,
                    ipv6: false,
                    tcp: true,
                    udp: true,
                    icmp: true,
                    dns: true,
                    egress: egress.clone(),
                    // Readiness describes the helper's ability to activate,
                    // not an already-active grant. The data-plane session is
                    // started separately and must be observed in the helper.
                    data_plane_ready,
                },
                route_scope,
                dns_servers,
                mtu: 1280,
                generation,
                ttl_ms: ADVERTISEMENT_TTL_MS,
            },
        )?;
        exit.publish(PublishExitNodeRequest {
            network_id,
            advertisement,
        })
        .await?;
        let status = exit.status(network_id).await?;
        let platform = self.exit_platform.view().await;
        let mut view = RemoteExitView::from_status(network_id, role, status, platform);
        view.local_device_id = device_id.to_hex();
        Ok(self.finish_exit_view(view).await)
    }

    pub async fn exit_node_withdraw(
        &self,
        network_id: NetworkId,
        egress_id: String,
        reason: Option<String>,
    ) -> Result<RemoteExitView, MeshError> {
        let (device_id, role) = self.exit_local_role(network_id).await?;
        let (controller, pin) = self.exit_controller().await?;
        let exit = ExitNodeControlClient::new(&controller, pin);
        let status = exit.status(network_id).await?;
        let node = status
            .nodes
            .iter()
            .find(|node| node.egress_id == egress_id)
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "exit node advertisement not found",
                )
            })?;
        if node.provider_device_id != device_id {
            return Err(MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "only the advertising provider can withdraw this exit node",
            ));
        }
        exit.withdraw(
            network_id,
            egress_id,
            reason
                .filter(|reason| !reason.trim().is_empty())
                .unwrap_or_else(|| "provider withdrew".to_owned()),
        )
        .await?;
        let status = exit.status(network_id).await?;
        let platform = self.exit_platform.view().await;
        let mut view = RemoteExitView::from_status(network_id, role, status, platform);
        view.local_device_id = device_id.to_hex();
        Ok(self.finish_exit_view(view).await)
    }

    pub async fn exit_node_request(
        &self,
        network_id: NetworkId,
        egress_id: String,
        consumer_ipv4: Option<String>,
        consumer_ipv6: Option<String>,
    ) -> Result<RemoteExitView, MeshError> {
        let (device_id, role) = self.exit_local_role(network_id).await?;
        let (controller, pin) = self.exit_controller().await?;
        let exit = ExitNodeControlClient::new(&controller, pin);
        let ipv4 = consumer_ipv4
            .filter(|value| !value.trim().is_empty())
            .map(|value| {
                value.trim().parse::<Ipv4Addr>().map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "consumer IPv4 address is invalid",
                    )
                })
            })
            .transpose()?;
        let ipv6 = consumer_ipv6
            .filter(|value| !value.trim().is_empty())
            .map(|value| {
                value.trim().parse::<Ipv6Addr>().map_err(|_| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "consumer IPv6 address is invalid",
                    )
                })
            })
            .transpose()?;
        let (ipv4, ipv6) = if ipv4.is_none() && ipv6.is_none() {
            let address = self.exit_local_overlay(network_id, &controller).await?;
            (Some(address.ipv4), None)
        } else {
            (ipv4, ipv6)
        };
        exit.request(RequestExitNodeRequest {
            network_id,
            egress_id,
            consumer_ipv4: ipv4,
            consumer_ipv6: ipv6,
        })
        .await?;
        let status = exit.status(network_id).await?;
        let platform = self.exit_platform.view().await;
        let mut view = RemoteExitView::from_status(network_id, role, status, platform);
        view.local_device_id = device_id.to_hex();
        Ok(self.finish_exit_view(view).await)
    }

    pub async fn exit_node_approve(
        &self,
        network_id: NetworkId,
        application_id: String,
        ttl_ms: Option<u64>,
    ) -> Result<RemoteExitView, MeshError> {
        let (device_id, role) = self.exit_local_role(network_id).await?;
        let (controller, pin) = self.exit_controller().await?;
        let exit = ExitNodeControlClient::new(&controller, pin);
        exit.approve(network_id, &application_id, ttl_ms).await?;
        let status = exit.status(network_id).await?;
        let platform = self.exit_platform.view().await;
        let mut view = RemoteExitView::from_status(network_id, role, status, platform);
        view.local_device_id = device_id.to_hex();
        Ok(self.finish_exit_view(view).await)
    }

    pub async fn exit_node_deny(
        &self,
        network_id: NetworkId,
        application_id: String,
        reason: Option<String>,
    ) -> Result<RemoteExitView, MeshError> {
        let (device_id, role) = self.exit_local_role(network_id).await?;
        let (controller, pin) = self.exit_controller().await?;
        let exit = ExitNodeControlClient::new(&controller, pin);
        let reason = reason
            .filter(|reason| !reason.trim().is_empty())
            .unwrap_or_else(|| "denied".to_owned());
        exit.deny(network_id, &application_id, &reason).await?;
        let status = exit.status(network_id).await?;
        let platform = self.exit_platform.view().await;
        let mut view = RemoteExitView::from_status(network_id, role, status, platform);
        view.local_device_id = device_id.to_hex();
        Ok(self.finish_exit_view(view).await)
    }

    pub async fn exit_node_revoke(
        &self,
        network_id: NetworkId,
        grant_id: String,
        reason: Option<String>,
    ) -> Result<RemoteExitView, MeshError> {
        // Local cancellation precedes Controller IO. A failed revoke remains
        // visible, but cannot let a late renewal or provider sync revive it.
        self.exit_intent_epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.set_exit_forwarding(None);
        let persistence = self.remember_stopped_exit_grant(&grant_id).await;
        {
            let _operation = self.exit_operation.lock().await;
            let mut session = self.exit_session.lock().await;
            if let Some(runtime) = session
                .as_mut()
                .filter(|runtime| runtime.network_id == network_id && runtime.grant_id == grant_id)
            {
                self.set_exit_forwarding(None);
                set_exit_phase(
                    &runtime.phase,
                    "revoked",
                    "Local revocation requested; Controller confirmation is pending.".to_owned(),
                    None,
                );
                if let Some(task) = runtime.task.take() {
                    task.abort();
                }
                runtime.active.lock().await.take();
            }
        }
        let remote = async {
            let (device_id, role) = self.exit_local_role(network_id).await?;
            let (controller, pin) = self.exit_controller().await?;
            let exit = ExitNodeControlClient::new(&controller, pin);
            let reason = reason
                .filter(|reason| !reason.trim().is_empty())
                .unwrap_or_else(|| "revoked".to_owned());
            exit.revoke(network_id, &grant_id, &reason).await?;
            let status = exit.status(network_id).await?;
            let platform = self.exit_platform.view().await;
            let mut view = RemoteExitView::from_status(network_id, role, status, platform);
            view.local_device_id = device_id.to_hex();
            Ok(self.finish_exit_view(view).await)
        }
        .await;
        match (persistence, remote) {
            (Err(persistence), Err(remote)) => Err(MeshError::with_context(
                persistence.code,
                format!(
                    "Stop persistence failed: {persistence}; Grant revocation failed: {remote}"
                ),
            )),
            (Err(error), _) | (_, Err(error)) => Err(error),
            (Ok(()), Ok(view)) => Ok(view),
        }
    }

    /// The helper's observed platform state. Never derived from a grant.
    pub async fn exit_platform_view(&self) -> crate::exit_platform::ExitPlatformView {
        self.exit_platform.view().await
    }

    async fn exit_controller(
        &self,
    ) -> Result<
        (
            std::sync::Arc<meshvia_connect::control::ControllerClient>,
            [u8; 32],
        ),
        MeshError,
    > {
        let controller = self.controller_client().await?;
        let config = self.config.lock().await;
        let pinned = config
            .controller
            .as_ref()
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::ControllerUnavailable,
                    "no controller is configured",
                )
            })?
            .pinned_public_hex
            .clone();
        drop(config);
        let pinned: [u8; 32] = hex::decode(pinned)
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
        Ok((controller, pinned))
    }

    async fn exit_local_role(
        &self,
        network_id: NetworkId,
    ) -> Result<(DeviceId, String), MeshError> {
        let config = self.config.lock().await;
        let joined = config
            .networks
            .iter()
            .find(|joined| joined.network_id == network_id)
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::NetworkUnauthorized,
                    "this device has not joined the network",
                )
            })?;
        Ok((self.identity.identity().device_id(), joined.role.clone()))
    }

    async fn exit_local_overlay(
        &self,
        network_id: NetworkId,
        controller: &meshvia_connect::control::ControllerClient,
    ) -> Result<crate::overlay::OverlayAddress, MeshError> {
        let members = controller.members(network_id).await?;
        let overlays = crate::overlay::assign_overlay(&members.members)?;
        overlays
            .get(&self.identity.identity().device_id())
            .copied()
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "the local overlay address is not assigned for this network",
                )
            })
    }
}

/// Parse the explicit test prefixes shown in the Desktop provider UI. A full
/// default route is deliberately rejected: the Exit data plane only takes over
/// the listed test targets and must not silently replace the system default
/// route or another VPN/proxy policy.
/// The helper currently reports no interface as `primary` on some Macs, so a
/// first-interface choice can select a Thunderbolt port with no IPv4 address.
/// Prefer a routable interface with a gateway; only fall back to the first
/// observed interface when nothing has an address.
fn default_egress(interfaces: &[PhysicalEgressView]) -> Option<String> {
    interfaces
        .iter()
        .find(|interface| interface.primary)
        .or_else(|| {
            interfaces
                .iter()
                .find(|interface| interface.ipv4.is_some() && interface.gateway.is_some())
        })
        .or_else(|| interfaces.iter().find(|interface| interface.ipv4.is_some()))
        .or_else(|| interfaces.first())
        .map(|interface| interface.name.clone())
}

fn parse_exclusion_list(value: &str) -> Result<Vec<RoutePrefix>, MeshError> {
    let mut routes = Vec::new();
    for token in value.split(|character: char| {
        character == ',' || character == ';' || character.is_ascii_whitespace()
    }) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let (address, prefix_len) = token.split_once('/').ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("full-tunnel exclusion {token:?} must be an address/prefix"),
            )
        })?;
        let address = address.parse::<IpAddr>().map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("full-tunnel exclusion {token:?} has an invalid address"),
            )
        })?;
        if !address.is_ipv4() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "IPv6 traffic is blocked, so a full-tunnel exclusion must be IPv4",
            ));
        }
        let prefix_len = prefix_len.parse::<u8>().map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("full-tunnel exclusion {token:?} has an invalid prefix length"),
            )
        })?;
        if prefix_len == 0 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "a full-tunnel exclusion may not be the default route",
            ));
        }
        routes.push(RoutePrefix::new(address, prefix_len)?);
    }
    Ok(routes)
}

fn host_route(address: Ipv4Addr) -> RoutePrefix {
    RoutePrefix {
        address: IpAddr::V4(address),
        prefix_len: 32,
    }
}

/// Extract `(host, port)` from an endpoint, URL or `host:port` value. A URL
/// without an explicit port uses `default_port`; a bare host is only accepted
/// when a default port is known.
fn endpoint_host(value: &str, default_port: u16) -> Option<(String, u16)> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (authority, has_scheme) = match trimmed.split_once("://") {
        Some((_, rest)) => (rest.split('/').next().unwrap_or(rest), true),
        None => (trimmed, false),
    };
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    if authority.starts_with('[') {
        let close = authority.find(']')?;
        let host = authority[1..close].to_owned();
        let port = authority[close + 1..]
            .strip_prefix(':')
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(default_port);
        return Some((host, port));
    }
    if let Some((host, port)) = authority.rsplit_once(':') {
        if !host.is_empty() {
            if let Ok(port) = port.parse::<u16>() {
                return Some((host.to_owned(), port));
            }
        }
    }
    if has_scheme || default_port > 0 {
        return Some((authority.to_owned(), default_port));
    }
    None
}

async fn resolve_ipv4(
    resolver: &meshvia_connect::endpoint_resolver::EndpointResolver,
    host: &str,
    port: u16,
) -> Result<Vec<Ipv4Addr>, std::io::Error> {
    if let Ok(address) = host.parse::<IpAddr>() {
        return Ok(match address {
            IpAddr::V4(address) => vec![address],
            IpAddr::V6(_) => Vec::new(),
        });
    }
    let resolved = tokio::time::timeout(Duration::from_secs(3), resolver.lookup(host, port))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "DNS lookup timed out"))??;
    Ok(resolved
        .into_iter()
        .filter_map(|address| match address.ip() {
            IpAddr::V4(address) => Some(address),
            IpAddr::V6(_) => None,
        })
        .collect())
}

fn parse_test_scope(value: Option<&str>) -> Result<RouteScope, MeshError> {
    let raw = value.unwrap_or_default();
    let mut prefixes = Vec::new();
    for token in raw.split(|character: char| {
        character == ',' || character == ';' || character.is_ascii_whitespace()
    }) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let (address, prefix_len) = token.split_once('/').ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("exit test route {token:?} must be an address/prefix"),
            )
        })?;
        let address = address.parse::<IpAddr>().map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("exit test route {token:?} has an invalid address"),
            )
        })?;
        let prefix_len = prefix_len.parse::<u8>().map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("exit test route {token:?} has an invalid prefix length"),
            )
        })?;
        if prefix_len == 0 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "exit test routes must not include a default route",
            ));
        }
        prefixes.push(RoutePrefix::new(address, prefix_len)?);
    }
    if prefixes.is_empty() {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "at least one explicit exit test route is required",
        ));
    }
    let scope = RouteScope {
        full_ipv4: false,
        full_ipv6: false,
        prefixes,
    };
    scope.validate()?;
    Ok(scope)
}

#[derive(Clone)]
struct ExitSessionPhase {
    state: String,
    detail: String,
    expires_at_ms: u64,
    grant_generation: u64,
    error: Option<MeshError>,
}

impl ExitSessionPhase {
    fn terminal(&self) -> bool {
        matches!(self.state.as_str(), "expired" | "revoked" | "stopped")
    }
    fn accept_active_status(&mut self, status: &ExitStatusView, detail: String, now: u64) -> bool {
        if self.terminal()
            || status.grant_generation < self.grant_generation
            || status.expires_at_ms <= now
        {
            return false;
        }
        self.state = "active".to_owned();
        self.detail = detail;
        self.error = None;
        self.expires_at_ms = status.expires_at_ms;
        self.grant_generation = status.grant_generation;
        true
    }
}

/// The Desktop-owned Exit session. The `ActiveExit` owns the helper control
/// connection; dropping it makes the helper release PF/NAT, routes and
/// forwarding even if the Desktop crashes.
///
/// `session_id` and `tunnel_ifname` identify the exact MeshVia bridge that
/// authorized the activation. A reconnect that replaces the bridge or its
/// TUN makes the activation stale even though the controller grant is still
/// valid; `exit_reconcile` releases the old resources and rebuilds on the new
/// identity.
pub(crate) struct ExitSessionRuntime {
    network_id: NetworkId,
    grant_id: String,
    role: ExitRole,
    peer: DeviceId,
    session_id: Option<String>,
    tunnel_ifname: String,
    phase: Arc<StdMutex<ExitSessionPhase>>,
    active: Arc<AsyncMutex<Option<ActiveExit>>>,
    /// Latest controller-signed grant. Renewals advance this value; a rebuild
    /// uses it only after the controller proves the grant is still active.
    grant: Arc<StdMutex<SignedByController<ExitNodeGrantBody>>>,
    task: Option<tokio::task::JoinHandle<()>>,
    last_grant_check_ms: u64,
    rebuild_attempts: u32,
    last_rebuild_ms: u64,
    ipc_version: u16,
}

impl Drop for ExitSessionRuntime {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        if let Ok(mut guard) = self.active.try_lock() {
            guard.take();
        }
    }
}

impl ExitSessionRuntime {
    /// True when this activation is bound to the live bridge carrying the
    /// same network, peer, session id and TUN. A path switch or rekey changes
    /// neither identity and must not force a rebuild.
    fn matches_session(&self, mesh: &SessionView) -> bool {
        matches!(mesh.state, SessionState::Connected | SessionState::Degraded)
            && mesh.network == Some(self.network_id)
            && mesh.peer == Some(self.peer)
            && mesh.tun.as_deref() == Some(self.tunnel_ifname.as_str())
            && mesh.session_id.as_deref() == self.session_id.as_deref()
    }
}

/// What the reconciliation loop must do for the current runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExitRecoveryDecision {
    /// The live bridge, helper activation and grant all agree.
    Hold,
    /// The session is gone or not proven; release resources and keep intent.
    ReleaseAndWait,
    /// The bridge/TUN replaced or the helper lost the activation; rebuild.
    ReleaseAndRebuild,
    /// The grant expired or was revoked. Never revive this runtime.
    Stop,
}

/// Pure recovery decision. Keeping it free of I/O makes the stale-TUN and
/// revocation rules testable without a live MeshVia session.
fn exit_recovery_decision(
    runtime: &ExitRuntimeSnapshot,
    mesh: &SessionView,
    helper: Option<&ExitStatusView>,
    now_ms: u64,
) -> ExitRecoveryDecision {
    let phase = runtime
        .phase
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if phase.terminal() {
        return ExitRecoveryDecision::Stop;
    }
    if now_ms > phase.expires_at_ms {
        return ExitRecoveryDecision::Stop;
    }
    let session_ready = matches!(mesh.state, SessionState::Connected | SessionState::Degraded)
        && mesh.network == Some(runtime.network_id)
        && mesh.peer == Some(runtime.peer)
        && mesh.tun.is_some();
    if !session_ready {
        return ExitRecoveryDecision::ReleaseAndWait;
    }
    if phase.state == "recovering" && phase.error.is_some() {
        return ExitRecoveryDecision::ReleaseAndRebuild;
    }
    if runtime.matches_session(mesh) && runtime.helper_matches(helper) {
        return ExitRecoveryDecision::Hold;
    }
    ExitRecoveryDecision::ReleaseAndRebuild
}

fn exit_role_label(role: ExitRole) -> &'static str {
    match role {
        ExitRole::Provider => "provider",
        ExitRole::Consumer => "consumer",
    }
}

impl DesktopService {
    pub async fn exit_session_view(&self) -> ExitSessionView {
        let guard = self.exit_session.lock().await;
        let Some(runtime) = guard.as_ref() else {
            return ExitSessionView::stopped();
        };
        let phase = runtime
            .phase
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        ExitSessionView {
            state: phase.state,
            detail: phase.detail,
            role: Some(exit_role_label(runtime.role).to_owned()),
            grant_id: Some(runtime.grant_id.clone()),
            tunnel_ifname: Some(runtime.tunnel_ifname.clone()),
            expires_at_ms: Some(phase.expires_at_ms),
            grant_generation: Some(phase.grant_generation),
            error: phase.error,
        }
    }

    /// Start the Desktop-managed data plane for an active grant. The mesh
    /// session must already be connected; the helper activation uses that
    /// session's UTUN, so no second TUN is created.
    pub async fn exit_session_start(
        &self,
        network_id: NetworkId,
        grant_id: Option<String>,
    ) -> Result<RemoteExitView, MeshError> {
        let intent_epoch = self
            .exit_intent_epoch
            .load(std::sync::atomic::Ordering::SeqCst);
        self.start_exit_for_intent(network_id, grant_id, intent_epoch)
            .await
    }

    async fn start_exit_for_intent(
        &self,
        network_id: NetworkId,
        grant_id: Option<String>,
        intent_epoch: u64,
    ) -> Result<RemoteExitView, MeshError> {
        let _operation = self.exit_operation.lock().await;
        self.ensure_exit_intent(intent_epoch, grant_id.as_deref().unwrap_or_default())?;
        let view = self.exit_node_view(network_id).await?;
        let grant_view = view
            .grants
            .iter()
            .filter(|grant| {
                grant.status == ExitGrantStatus::Active
                    && grant.network_id == network_id
                    && grant_id
                        .as_deref()
                        .map(|wanted| wanted == grant.grant_id)
                        .unwrap_or(true)
            })
            .max_by_key(|grant| grant.expires_at_ms)
            .cloned()
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "no active Exit grant is available to start",
                )
            })?;
        self.ensure_exit_intent(intent_epoch, &grant_view.grant_id)?;
        let local_device_id = self.identity.identity().device_id();
        let mesh = self.status.get();
        let (role, peer, tunnel_ifname) =
            exit_session_binding(&grant_view, local_device_id, &mesh)?;
        {
            let guard = self.exit_session.lock().await;
            if let Some(runtime) = guard.as_ref() {
                if runtime.grant_id == grant_view.grant_id
                    && runtime.role == role
                    && runtime.matches_session(&self.status.get())
                    && runtime
                        .phase
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .state
                        == "active"
                {
                    drop(guard);
                    return self.exit_node_view(network_id).await;
                }
            }
        }
        self.stop_exit_session_locked(
            meshvia_gateway::exit_platform::ExitReleaseMode::Block,
            false,
        )
        .await?;
        let grant = grant_view.grant.clone();
        let full_tunnel = grant.body.route_scope.full_ipv4;
        let exclude_routes = if role == ExitRole::Consumer && full_tunnel {
            self.exit_full_tunnel_exclusions(&mesh).await?
        } else {
            Vec::new()
        };
        let helper_ipc_version = view.helper_ipc_version;
        let ipc_version = if helper_ipc_version >= 4 {
            EXIT_PLATFORM_IPC_VERSION
        } else {
            2
        };
        let request = exit_activate_request(
            network_id,
            role,
            &grant,
            grant_view.grant_id.clone(),
            tunnel_ifname.clone(),
            ipc_version,
            full_tunnel,
            exclude_routes,
            full_tunnel && !grant.body.route_scope.full_ipv6,
        )?;
        let active = self
            .activate_exit_data_plane(&request, intent_epoch)
            .await?;
        let initial_status = active.status.clone();
        let phase = Arc::new(StdMutex::new(ExitSessionPhase {
            state: "active".to_owned(),
            detail: format!(
                "Desktop {} session active on {}; grant {}; expires {}",
                exit_role_label(role),
                tunnel_ifname,
                grant_view.grant_id,
                initial_status.expires_at_ms
            ),
            expires_at_ms: initial_status.expires_at_ms,
            grant_generation: initial_status.grant_generation,
            error: None,
        }));
        let active_slot = Arc::new(AsyncMutex::new(Some(active)));
        let grant_slot = Arc::new(StdMutex::new(grant));
        let task = self
            .spawn_exit_renewal(
                network_id,
                grant_view.grant_id.clone(),
                role,
                tunnel_ifname.clone(),
                &grant_slot,
                active_slot.clone(),
                phase.clone(),
                ipc_version,
            )
            .await;
        *self.exit_session.lock().await = Some(ExitSessionRuntime {
            network_id,
            grant_id: grant_view.grant_id.clone(),
            role,
            peer,
            session_id: mesh.session_id.clone(),
            tunnel_ifname,
            phase,
            active: active_slot,
            grant: grant_slot,
            task: Some(task),
            last_grant_check_ms: now_ms(),
            rebuild_attempts: 0,
            last_rebuild_ms: 0,
            ipc_version,
        });
        self.exit_node_view(network_id).await
    }

    pub async fn exit_session_stop(
        &self,
        network_id: NetworkId,
    ) -> Result<RemoteExitView, MeshError> {
        self.exit_intent_epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.set_exit_forwarding(None);
        let _operation = self.exit_operation.lock().await;
        let cleanup = self
            .stop_exit_session_locked(meshvia_gateway::exit_platform::ExitReleaseMode::Stop, true)
            .await;
        // An Enable may still be waiting for request/approval IO and have no
        // local runtime yet. Stop its authority as well as its data plane.
        let authority = async {
            let view = self.exit_node_view(network_id).await?;
            let (controller, pin) = self.exit_controller().await?;
            let exit = ExitNodeControlClient::new(&controller, pin);
            for application in view.applications.iter().filter(|application| {
                application.consumer_device_id.to_hex() == view.local_device_id
                    && application.status == ExitApplicationStatus::Pending
            }) {
                exit.deny(
                    network_id,
                    &application.application_id,
                    "desktop session stopped",
                )
                .await?;
            }
            // Approval may have committed while the first status was in flight.
            let view = self.exit_node_view(network_id).await?;
            for grant in view.grants.iter().filter(|grant| {
                grant.consumer_device_id.to_hex() == view.local_device_id
                    && grant.status == ExitGrantStatus::Active
            }) {
                self.remember_stopped_exit_grant(&grant.grant_id).await?;
                exit.revoke(network_id, &grant.grant_id, "desktop session stopped")
                    .await?;
            }
            self.exit_node_view(network_id).await
        }
        .await;
        match (cleanup, authority) {
            (Err(cleanup), Err(authority)) => Err(MeshError::with_context(
                cleanup.code,
                format!("Exit cleanup failed: {cleanup}; Stop authority failed: {authority}"),
            )),
            (Err(error), _) | (_, Err(error)) => Err(error),
            (Ok(()), Ok(view)) => Ok(view),
        }
    }

    async fn stop_exit_session(
        &self,
        revoke: bool,
        mode: meshvia_gateway::exit_platform::ExitReleaseMode,
    ) -> Result<(), MeshError> {
        let _operation = self.exit_operation.lock().await;
        self.stop_exit_session_locked(mode, revoke).await
    }

    async fn stop_exit_session_locked(
        &self,
        mode: meshvia_gateway::exit_platform::ExitReleaseMode,
        revoke: bool,
    ) -> Result<(), MeshError> {
        let runtime = self.exit_session.lock().await.take();
        let Some(runtime) = runtime else {
            // A helper may be fail-closed from a previous desktop crash even
            // though this process has no runtime. Only an explicit user stop
            // restores the original routes and DNS; a rebuild must leave the
            // block in place for `activate_from_blocked`.
            if mode == meshvia_gateway::exit_platform::ExitReleaseMode::Stop {
                self.set_exit_forwarding(None);
                self.exit_platform.deactivate(None, mode).await?;
                self.endpoint_resolver.unpin();
            }
            return Ok(());
        };
        let persistence = if revoke {
            self.remember_stopped_exit_grant(&runtime.grant_id).await
        } else {
            Ok(())
        };
        if let Some(task) = runtime.task.as_ref() {
            task.abort();
        }
        self.set_exit_forwarding(None);
        let owned = runtime
            .active
            .lock()
            .await
            .take()
            .map(|active| active.status.activation_id);
        // Dropping the owned guard closes the activation connection. The
        // explicit deactivate makes cleanup synchronous; the activation id
        // prevents this call from hitting a replacement.
        let cleanup = self.exit_platform.deactivate(owned, mode).await;
        if cleanup.is_ok() && mode == meshvia_gateway::exit_platform::ExitReleaseMode::Stop {
            self.endpoint_resolver.unpin();
        }
        self.set_exit_forwarding(None);
        // Cleanup failure must not prevent revocation, and a revocation
        // failure must not hide failed local route/DNS restoration.
        let revocation = async {
            if revoke {
                let (controller, pin) = self.exit_controller().await?;
                let exit = ExitNodeControlClient::new(&controller, pin);
                exit.revoke(
                    runtime.network_id,
                    &runtime.grant_id,
                    "desktop session stopped",
                )
                .await?;
            }
            Ok(())
        }
        .await;
        let errors: Vec<_> = [
            ("Exit cleanup", cleanup),
            ("Stop persistence", persistence),
            ("Grant revocation", revocation),
        ]
        .into_iter()
        .filter_map(|(label, result)| result.err().map(|error| (label, error)))
        .collect();
        if errors.is_empty() {
            return Ok(());
        }
        let code = errors[0].1.code;
        Err(MeshError::with_context(
            code,
            errors
                .into_iter()
                .map(|(label, error)| format!("{label} failed: {error}"))
                .collect::<Vec<_>>()
                .join("; "),
        ))
    }

    /// Reconcile the Desktop-owned Exit session with the live MeshVia bridge
    /// and the helper. This is the only path that rebuilds a stale activation
    /// after a reconnect; it is serialized with user start/stop so a late
    /// event can never revive a stopped or revoked session.
    pub(crate) async fn exit_reconcile(&self) {
        let _operation = self.exit_operation.lock().await;
        let Some(runtime) = self.exit_runtime_snapshot().await else {
            return;
        };
        let mesh = self.status.get();
        let helper = self.exit_platform.status().await.ok().flatten();
        let now = now_ms();
        let decision = exit_recovery_decision(&runtime, &mesh, helper.as_ref(), now);
        let terminal_persistence = if decision == ExitRecoveryDecision::Stop {
            set_exit_phase(
                &runtime.phase,
                "expired",
                "Exit authorization is terminal; forwarding cannot resume automatically."
                    .to_owned(),
                None,
            );
            self.remember_stopped_exit_grant(&runtime.grant_id).await
        } else {
            Ok(())
        };
        if decision != ExitRecoveryDecision::Hold {
            if let Err(error) = self
                .release_reconciled_activation(&runtime, helper.as_ref())
                .await
            {
                let mut phase = runtime
                    .phase
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if !phase.terminal() {
                    phase.state = "recovering".to_owned();
                }
                phase.detail =
                    format!("Exit remains blocked while prior activation cleanup failed: {error}");
                phase.error = Some(match terminal_persistence {
                    Err(persistence) => MeshError::with_context(error.code, format!("Exit cleanup failed: {error}; Terminal intent persistence failed: {persistence}")),
                    Ok(()) => error,
                });
                return;
            }
        }
        if let Err(error) = terminal_persistence {
            let mut phase = runtime
                .phase
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            phase.detail =
                format!("Exit remains blocked; terminal intent persistence failed: {error}");
            phase.error = Some(error);
            return;
        }
        match decision {
            ExitRecoveryDecision::Hold => {
                if runtime
                    .phase
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .state
                    == "recovering"
                {
                    set_exit_phase(
                        &runtime.phase,
                        "active",
                        format!(
                            "Desktop {} session recovered on {}; grant {}",
                            exit_role_label(runtime.role),
                            runtime.tunnel_ifname,
                            runtime.grant_id
                        ),
                        None,
                    );
                }
                if now.saturating_sub(runtime.last_grant_check_ms) >= 10_000 {
                    self.check_exit_grant_during_reconcile(&runtime).await;
                }
            }
            ExitRecoveryDecision::ReleaseAndWait => {
                set_exit_phase(
                    &runtime.phase,
                    "recovering",
                    format!(
                        "MeshVia 会话中断；已释放旧 TUN 上的 Exit 资源，等待新会话后自动重建（grant {}）。",
                        runtime.grant_id
                    ),
                    None,
                );
            }
            ExitRecoveryDecision::ReleaseAndRebuild => {
                set_exit_phase(
                    &runtime.phase,
                    "recovering",
                    format!(
                        "MeshVia 会话或 TUN 已更换；正在为新会话重建 Exit 数据面（grant {}）。",
                        runtime.grant_id
                    ),
                    None,
                );
                if self.check_exit_grant_during_reconcile(&runtime).await {
                    self.rebuild_exit_activation(&runtime, now).await;
                }
            }
            ExitRecoveryDecision::Stop => {
                let phase = runtime
                    .phase
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                if !phase.terminal() {
                    set_exit_phase(
                        &runtime.phase,
                        "expired",
                        format!(
                            "Exit grant {} reached its expiry without a renewal; helper resources were released.",
                            runtime.grant_id
                        ),
                        None,
                    );
                }
            }
        }
    }

    async fn exit_runtime_snapshot(&self) -> Option<ExitRuntimeSnapshot> {
        let guard = self.exit_session.lock().await;
        let runtime = guard.as_ref()?;
        Some(ExitRuntimeSnapshot {
            network_id: runtime.network_id,
            grant_id: runtime.grant_id.clone(),
            role: runtime.role,
            peer: runtime.peer,
            session_id: runtime.session_id.clone(),
            tunnel_ifname: runtime.tunnel_ifname.clone(),
            phase: runtime.phase.clone(),
            active: runtime.active.clone(),
            grant: runtime.grant.clone(),
            last_grant_check_ms: runtime.last_grant_check_ms,
            rebuild_attempts: runtime.rebuild_attempts,
            last_rebuild_ms: runtime.last_rebuild_ms,
            ipc_version: runtime.ipc_version,
        })
    }

    async fn release_reconciled_activation(
        &self,
        runtime: &ExitRuntimeSnapshot,
        helper: Option<&ExitStatusView>,
    ) -> Result<(), MeshError> {
        self.set_exit_forwarding(None);
        {
            let mut guard = self.exit_session.lock().await;
            if let Some(stored) = guard.as_mut().filter(|stored| {
                stored.grant_id == runtime.grant_id && stored.session_id == runtime.session_id
            }) {
                if let Some(task) = stored.task.take() {
                    task.abort();
                }
            }
        }
        let owned = runtime
            .active
            .lock()
            .await
            .take()
            .map(|active| active.status.activation_id)
            .or_else(|| {
                helper
                    .filter(|status| status.grant_id == runtime.grant_id)
                    .map(|status| status.activation_id)
            });
        let cleanup = if let Some(activation_id) = owned {
            self.exit_platform
                .deactivate(
                    Some(activation_id),
                    meshvia_gateway::exit_platform::ExitReleaseMode::Block,
                )
                .await
        } else {
            Ok(())
        };
        cleanup
    }

    /// Ask the controller whether the grant still exists and is active. A
    /// controller outage is not a revocation: an already-installed helper
    /// activation keeps running until its own signed expiry. Returns true
    /// only when the controller currently reports an active grant.
    async fn check_exit_grant_during_reconcile(&self, runtime: &ExitRuntimeSnapshot) -> bool {
        let now = now_ms();
        let check = self
            .exit_grant_view(runtime.network_id, &runtime.grant_id)
            .await;
        {
            let mut guard = self.exit_session.lock().await;
            if let Some(stored) = guard.as_mut() {
                if stored.grant_id == runtime.grant_id {
                    stored.last_grant_check_ms = now;
                }
            }
        }
        match check {
            Ok(Some(grant)) if grant.status == ExitGrantStatus::Active => {
                // Keep the latest signed generation for a future rebuild.
                *runtime
                    .grant
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = grant.grant;
                true
            }
            Ok(Some(grant)) if grant.status == ExitGrantStatus::Expired => {
                self.seal_exit_grant(&runtime.grant_id);
                set_exit_phase(
                    &runtime.phase,
                    "expired",
                    format!(
                        "Exit grant {} expired; helper resources were released.",
                        runtime.grant_id
                    ),
                    None,
                );
                false
            }
            Ok(_) => {
                self.seal_exit_grant(&runtime.grant_id);
                set_exit_phase(
                    &runtime.phase,
                    "revoked",
                    format!(
                        "Exit grant {} was revoked or withdrawn; late events cannot revive it.",
                        runtime.grant_id
                    ),
                    None,
                );
                false
            }
            Err(error)
                if matches!(
                    error.code,
                    ErrorCode::ControllerUnavailable | ErrorCode::PlatformTimeout
                ) =>
            {
                let mut phase = runtime
                    .phase
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if !phase.terminal() {
                    phase.state = "degraded".to_owned();
                    phase.error = Some(error);
                }
                false
            }
            Err(error)
                if matches!(
                    error.code,
                    ErrorCode::InvalidStateTransition | ErrorCode::NetworkUnauthorized
                ) =>
            {
                self.seal_exit_grant(&runtime.grant_id);
                set_exit_phase(
                    &runtime.phase,
                    "revoked",
                    format!(
                        "Exit grant {} is no longer active on the controller; late events cannot revive it.",
                        runtime.grant_id
                    ),
                    Some(error),
                );
                false
            }
            Err(error) => {
                let mut phase = runtime
                    .phase
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if !phase.terminal() {
                    phase.state = "degraded".to_owned();
                    phase.error = Some(error);
                }
                false
            }
        }
    }

    async fn rebuild_exit_activation(&self, runtime: &ExitRuntimeSnapshot, now: u64) {
        let intent_epoch = self
            .exit_intent_epoch
            .load(std::sync::atomic::Ordering::SeqCst);
        if now.saturating_sub(runtime.last_rebuild_ms)
            < exit_rebuild_backoff(runtime.rebuild_attempts)
        {
            return;
        }
        let phase = runtime
            .phase
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if phase.terminal() {
            return;
        }
        if now > phase.expires_at_ms {
            set_exit_phase(
                &runtime.phase,
                "expired",
                format!(
                    "Exit grant {} expired before the new session was ready.",
                    runtime.grant_id
                ),
                None,
            );
            return;
        }
        let grant = runtime
            .grant
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let mesh = self.status.get();
        let tunnel_ifname = match exit_mesh_binding(&mesh, runtime.network_id, runtime.peer) {
            Ok(tunnel) => tunnel,
            Err(_) => return,
        };
        let full_tunnel = grant.body.route_scope.full_ipv4;
        let exclude_routes = if runtime.role == ExitRole::Consumer && full_tunnel {
            match self.exit_full_tunnel_exclusions(&mesh).await {
                Ok(routes) => routes,
                Err(error) => {
                    set_exit_phase(
                        &runtime.phase,
                        "recovering",
                        format!(
                            "无法解析全隧道下必须保留的 underlay/控制面地址（{}），继续重试。",
                            error.code.name()
                        ),
                        Some(error),
                    );
                    return;
                }
            }
        } else {
            Vec::new()
        };
        let request = match exit_activate_request(
            runtime.network_id,
            runtime.role,
            &grant,
            runtime.grant_id.clone(),
            tunnel_ifname.clone(),
            runtime.ipc_version,
            full_tunnel,
            exclude_routes,
            full_tunnel && !grant.body.route_scope.full_ipv6,
        ) {
            Ok(request) => request,
            Err(error) => {
                set_exit_phase(
                    &runtime.phase,
                    "failed",
                    format!("Exit rebuild request is invalid: {}", error.code.name()),
                    Some(error),
                );
                return;
            }
        };
        match self.activate_exit_data_plane(&request, intent_epoch).await {
            Ok(active) => {
                let status = active.status.clone();
                let mut guard = self.exit_session.lock().await;
                let Some(stored) = guard.as_mut() else {
                    drop(active);
                    return;
                };
                if stored.grant_id != runtime.grant_id {
                    drop(guard);
                    drop(active);
                    return;
                }
                let accepted = stored
                    .phase
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .accept_active_status(
                        &status,
                        format!(
                            "Exit session rebuilt on {}; grant {}; generation {}; expires {}",
                            tunnel_ifname,
                            stored.grant_id,
                            status.grant_generation,
                            status.expires_at_ms
                        ),
                        now_ms(),
                    );
                if !accepted {
                    set_exit_phase(&stored.phase, "recovering", "Helper returned a stale or expired activation receipt; forwarding remains blocked.".to_owned(), Some(MeshError::new(ErrorCode::InvalidStateTransition)));
                    self.set_exit_forwarding(None);
                    drop(guard);
                    drop(active);
                    return;
                }
                *stored.active.lock().await = Some(active);
                stored.session_id = mesh.session_id.clone();
                stored.tunnel_ifname = tunnel_ifname;
                stored.rebuild_attempts = 0;
                stored.last_rebuild_ms = now;
                stored.last_grant_check_ms = now;
                let task = self
                    .spawn_exit_renewal(
                        runtime.network_id,
                        runtime.grant_id.clone(),
                        runtime.role,
                        stored.tunnel_ifname.clone(),
                        &stored.grant,
                        stored.active.clone(),
                        stored.phase.clone(),
                        stored.ipc_version,
                    )
                    .await;
                stored.task = Some(task);
            }
            Err(error) => {
                let mut guard = self.exit_session.lock().await;
                if let Some(stored) = guard.as_mut() {
                    if stored.grant_id == runtime.grant_id {
                        stored.last_rebuild_ms = now;
                        stored.rebuild_attempts = stored.rebuild_attempts.saturating_add(1);
                    }
                }
                set_exit_phase(
                    &runtime.phase,
                    "recovering",
                    format!(
                        "为新会话重建 Exit 数据面失败（{}），将继续重试。",
                        error.code.name()
                    ),
                    Some(error),
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_exit_renewal(
        &self,
        network_id: NetworkId,
        grant_id: String,
        role: ExitRole,
        tunnel_ifname: String,
        grant: &Arc<StdMutex<SignedByController<ExitNodeGrantBody>>>,
        active: Arc<AsyncMutex<Option<ActiveExit>>>,
        phase: Arc<StdMutex<ExitSessionPhase>>,
        ipc_version: u16,
    ) -> tokio::task::JoinHandle<()> {
        let (controller, pin) = match self.exit_controller().await {
            Ok(value) => value,
            Err(error) => {
                set_exit_phase(
                    &phase,
                    "degraded",
                    "Controller is unavailable; the helper lease still enforces expiry.".to_owned(),
                    Some(error),
                );
                // Return a completed task; reconcile will call the controller
                // again when it checks the grant.
                return tokio::spawn(async {});
            }
        };
        let body = grant
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .body
            .clone();
        tokio::spawn(run_exit_renewal(
            network_id,
            grant_id,
            role,
            tunnel_ifname,
            body.exit_node_device_id.to_hex(),
            body.grantee_device_id.to_hex(),
            grant.clone(),
            controller,
            pin,
            active,
            phase,
            self.exit_forwarding.clone(),
            ipc_version,
        ))
    }

    /// IPv4 destinations that must stay on the physical path while a full
    /// tunnel is active: configured management/LAN ranges, the controller,
    /// the current underlay endpoint, and the session's fallback relays.
    /// Resolving any required endpoint
    /// fails the activation instead of installing a tunnel that will strand
    /// its own control or data path.
    async fn exit_full_tunnel_exclusions(
        &self,
        mesh: &SessionView,
    ) -> Result<Vec<RoutePrefix>, MeshError> {
        let (configured, controller_url) = {
            let config = self.config.lock().await;
            if !matches!(
                config.control_plane_proxy,
                meshvia_connect::control_plane::ControlPlaneNetworkPolicy::Direct
            ) {
                return Err(MeshError::with_context(ErrorCode::InvalidConfiguration, "Full tunnel requires MeshVia control-plane Direct mode; the configured control proxy upstream is not managed by this takeover. Existing system application proxy settings were not changed."));
            }
            (
                config.full_tunnel_exclusions.clone(),
                config
                    .controller
                    .as_ref()
                    .map(|controller| controller.url.clone()),
            )
        };
        let mut pins = std::collections::BTreeMap::new();
        let mut routes = Vec::new();
        for value in configured {
            routes.extend(parse_exclusion_list(&value)?);
        }
        if let Some(url) = controller_url {
            let (host, port) = endpoint_host(&url, 443).ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "the controller URL has no resolvable host",
                )
            })?;
            let addresses = resolve_ipv4(&self.endpoint_resolver, &host, port)
                .await
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::ControllerUnavailable,
                        format!("resolving controller {host} failed: {error}"),
                    )
                })?;
            if addresses.is_empty() {
                return Err(MeshError::with_context(
                    ErrorCode::ControllerUnavailable,
                    format!("controller {host} has no IPv4 address to exclude from the tunnel"),
                ));
            }
            pins.insert(
                host.to_ascii_lowercase(),
                addresses.iter().copied().map(IpAddr::V4).collect(),
            );
            routes.extend(addresses.into_iter().map(host_route));
        }
        if let Some(ticket) = mesh.relay_ticket.as_ref() {
            for endpoint in std::iter::once(ticket.relay_endpoint.as_str())
                .chain(ticket.relay_wss_endpoint.as_deref())
                .filter(|endpoint| !endpoint.trim().is_empty())
            {
                let (host, port) = endpoint_host(endpoint, 0).ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "a fallback relay has no resolvable endpoint",
                    )
                })?;
                let addresses = resolve_ipv4(&self.endpoint_resolver, &host, port)
                    .await
                    .map_err(|error| {
                        MeshError::with_context(
                            ErrorCode::PlatformIo,
                            format!("resolving fallback relay {host} failed: {error}"),
                        )
                    })?;
                if addresses.is_empty() {
                    return Err(MeshError::with_context(
                        ErrorCode::NativeHostUnavailable,
                        "a fallback relay has no IPv4 address to keep reachable",
                    ));
                }
                pins.insert(
                    host.to_ascii_lowercase(),
                    addresses.iter().copied().map(IpAddr::V4).collect(),
                );
                // Loopback stays on lo0; installing a physical-gateway
                // exception for a local test relay would be incorrect.
                routes.extend(
                    addresses
                        .into_iter()
                        .filter(|address| !address.is_loopback())
                        .map(host_route),
                );
            }
        }
        if let Some(endpoint) = mesh.endpoint.as_deref() {
            if let Some((host, port)) = endpoint_host(endpoint, 0) {
                let addresses = resolve_ipv4(&self.endpoint_resolver, &host, port)
                    .await
                    .map_err(|error| {
                        MeshError::with_context(
                            ErrorCode::PlatformIo,
                            format!("resolving the current underlay {host} failed: {error}"),
                        )
                    })?;
                if addresses.is_empty() {
                    return Err(MeshError::with_context(
                        ErrorCode::NativeHostUnavailable,
                        format!("current underlay {host} has no IPv4 address to keep reachable"),
                    ));
                }
                routes.extend(addresses.into_iter().map(host_route));
            }
        }
        for candidate in &mesh.direct_candidates {
            let Some((host, port)) = endpoint_host(candidate, 0) else {
                continue;
            };
            if let Ok(addresses) = resolve_ipv4(&self.endpoint_resolver, &host, port).await {
                routes.extend(addresses.into_iter().map(host_route));
            }
        }
        let mut unique: Vec<RoutePrefix> = Vec::new();
        for route in routes {
            if !unique.contains(&route) {
                unique.push(route);
            }
        }
        self.endpoint_resolver.pin_ipv4(pins).map_err(|error| {
            MeshError::with_context(ErrorCode::InvalidConfiguration, error.to_string())
        })?;
        Ok(unique)
    }

    async fn activate_exit_data_plane(
        &self,
        request: &ExitActivateRequest,
        intent_epoch: u64,
    ) -> Result<ActiveExit, MeshError> {
        self.set_exit_forwarding(None);
        let grant: SignedByController<ExitNodeGrantBody> = serde_json::from_str(&request.grant)
            .map_err(|error| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, error.to_string())
            })?;
        if request.full_tunnel != grant.body.route_scope.full_ipv4 {
            return Err(MeshError::new(ErrorCode::InvalidConfiguration));
        }
        self.ensure_exit_intent(intent_epoch, &grant.body.grant_id)?;
        let active = self.exit_platform.activate(request).await?;
        self.ensure_exit_intent(intent_epoch, &grant.body.grant_id)?;
        let status = &active.status;
        let consumer_full = request.role == ExitRole::Consumer && request.full_tunnel;
        if status.role != request.role
            || status.network_id != request.network_id
            || status.exit_node_device_id != request.exit_node_device_id
            || status.grantee_device_id != request.consumer_device_id
            || status.tunnel_ifname != request.tunnel_ifname
            || status.full_tunnel != consumer_full
            || (consumer_full && status.ipv6_blocked != request.block_ipv6)
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "Helper activation does not match the requested data plane",
            ));
        }
        {
            // Serialize permission publication with the synchronous stop latch.
            let mut scope = self
                .exit_forwarding
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.ensure_exit_intent(intent_epoch, &grant.body.grant_id)?;
            *scope = grant_forwarding_scope(request.role, &grant.body.route_scope);
        }
        Ok(active)
    }

    fn seal_exit_grant(&self, grant_id: &str) {
        self.set_exit_forwarding(None);
        self.exit_stopped_grants
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(grant_id.to_owned());
    }

    async fn remember_stopped_exit_grant(&self, grant_id: &str) -> Result<(), MeshError> {
        if !crate::config::valid_stopped_grant_id(grant_id) {
            return Err(MeshError::new(ErrorCode::InvalidConfiguration));
        }
        self.exit_stopped_grants
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(grant_id.to_owned());
        let mut config = self.config.lock().await;
        if config.exit_stopped_grants.contains(grant_id) {
            return Ok(());
        }
        if config.exit_stopped_grants.len() >= crate::config::MAX_STOPPED_EXIT_GRANTS
            && !config.exit_stopped_grants.contains(grant_id)
        {
            return Err(MeshError::with_context(ErrorCode::InvalidConfiguration, "stopped Exit Grant journal is full; local cancellation remains active but could not be persisted"));
        }
        let mut updated = config.clone();
        updated.exit_stopped_grants.insert(grant_id.to_owned());
        updated.save(&self.config_path)?;
        *config = updated;
        Ok(())
    }

    fn ensure_exit_intent(&self, epoch: u64, grant_id: &str) -> Result<(), MeshError> {
        if self
            .exit_intent_epoch
            .load(std::sync::atomic::Ordering::SeqCst)
            != epoch
            || self
                .exit_stopped_grants
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains(grant_id)
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "Exit intent was stopped or revoked; a late callback cannot activate it",
            ));
        }
        Ok(())
    }

    fn set_exit_forwarding(&self, forwarding: Option<meshvia_core::ForwardingScope>) {
        *self
            .exit_forwarding
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = forwarding.unwrap_or_default();
    }

    async fn exit_grant_view(
        &self,
        network_id: NetworkId,
        grant_id: &str,
    ) -> Result<Option<ExitNodeGrantView>, MeshError> {
        let (controller, pin) = self.exit_controller().await?;
        let exit = ExitNodeControlClient::new(&controller, pin);
        let status = exit.status(network_id).await?;
        Ok(status
            .grants
            .into_iter()
            .find(|grant| grant.grant_id == grant_id))
    }
}

/// Immutable copy of the runtime state needed while awaiting controller or
/// helper I/O. The live runtime may be replaced by a user stop during that
/// await; committing a late activation must re-check the grant id.
struct ExitRuntimeSnapshot {
    network_id: NetworkId,
    grant_id: String,
    role: ExitRole,
    peer: DeviceId,
    session_id: Option<String>,
    tunnel_ifname: String,
    phase: Arc<StdMutex<ExitSessionPhase>>,
    active: Arc<AsyncMutex<Option<ActiveExit>>>,
    grant: Arc<StdMutex<SignedByController<ExitNodeGrantBody>>>,
    last_grant_check_ms: u64,
    rebuild_attempts: u32,
    last_rebuild_ms: u64,
    ipc_version: u16,
}

impl ExitRuntimeSnapshot {
    fn matches_session(&self, mesh: &SessionView) -> bool {
        matches!(mesh.state, SessionState::Connected | SessionState::Degraded)
            && mesh.network == Some(self.network_id)
            && mesh.peer == Some(self.peer)
            && mesh.tun.as_deref() == Some(self.tunnel_ifname.as_str())
            && mesh.session_id.as_deref() == self.session_id.as_deref()
    }

    fn helper_matches(&self, helper: Option<&ExitStatusView>) -> bool {
        helper
            .map(|status| {
                status.role == self.role
                    && status.grant_id == self.grant_id
                    && status.tunnel_ifname == self.tunnel_ifname
            })
            .unwrap_or(false)
    }
}

fn exit_rebuild_backoff(attempts: u32) -> u64 {
    let exponent = attempts.min(4);
    2_000u64.saturating_mul(1u64 << exponent).min(30_000)
}

fn set_exit_phase(
    phase: &Arc<StdMutex<ExitSessionPhase>>,
    state: &str,
    detail: String,
    error: Option<MeshError>,
) {
    let mut phase = phase
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if phase.terminal() {
        return;
    }
    phase.state = state.to_owned();
    phase.detail = detail;
    phase.error = error;
}

fn exit_mesh_binding(
    mesh: &SessionView,
    network_id: NetworkId,
    peer: DeviceId,
) -> Result<String, MeshError> {
    if !matches!(mesh.state, SessionState::Connected | SessionState::Degraded) {
        return Err(MeshError::with_context(
            ErrorCode::InvalidStateTransition,
            "the MeshVia session must be connected before enabling the Exit data plane",
        ));
    }
    if mesh.network != Some(network_id) {
        return Err(MeshError::with_context(
            ErrorCode::InvalidStateTransition,
            "the active MeshVia session belongs to another network",
        ));
    }
    if mesh.peer != Some(peer) {
        return Err(MeshError::with_context(
            ErrorCode::InvalidStateTransition,
            "the active MeshVia session is not connected to the Exit peer",
        ));
    }
    mesh.tun.clone().ok_or_else(|| {
        MeshError::with_context(
            ErrorCode::NativeHostUnavailable,
            "the MeshVia session has no UTUN interface",
        )
    })
}

fn exit_session_binding(
    grant: &ExitNodeGrantView,
    local_device_id: DeviceId,
    mesh: &SessionView,
) -> Result<(ExitRole, DeviceId, String), MeshError> {
    let role = if grant.provider_device_id == local_device_id {
        ExitRole::Provider
    } else if grant.consumer_device_id == local_device_id {
        ExitRole::Consumer
    } else {
        return Err(MeshError::with_context(
            ErrorCode::NetworkUnauthorized,
            "the active grant is not bound to this device",
        ));
    };
    let peer = match role {
        ExitRole::Provider => grant.consumer_device_id,
        ExitRole::Consumer => grant.provider_device_id,
    };
    let tunnel = exit_mesh_binding(mesh, grant.network_id, peer)?;
    Ok((role, peer, tunnel))
}

fn exit_grant_egress(grant: &SignedByController<ExitNodeGrantBody>) -> Option<String> {
    match &grant.body.egress {
        EgressKind::PhysicalInterface { interface } => interface.clone(),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn exit_activate_request(
    network_id: NetworkId,
    role: ExitRole,
    grant: &SignedByController<ExitNodeGrantBody>,
    grant_id: String,
    tunnel_ifname: String,
    ipc_version: u16,
    full_tunnel: bool,
    exclude_routes: Vec<RoutePrefix>,
    block_ipv6: bool,
) -> Result<ExitActivateRequest, MeshError> {
    if grant.body.grant_id != grant_id {
        return Err(MeshError::with_context(
            ErrorCode::InvalidSignature,
            "the signed grant does not match the requested grant id",
        ));
    }
    let body = &grant.body;
    Ok(ExitActivateRequest {
        version: ipc_version,
        role,
        grant: serde_json::to_string(grant).map_err(|error| {
            MeshError::with_context(ErrorCode::InternalError, error.to_string())
        })?,
        network_id: network_id.to_hex(),
        exit_node_device_id: body.exit_node_device_id.to_hex(),
        consumer_device_id: body.grantee_device_id.to_hex(),
        tunnel_ifname,
        egress_interface: exit_grant_egress(grant),
        routes: Vec::new(),
        full_tunnel,
        exclude_routes,
        block_ipv6,
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_exit_renewal(
    network_id: NetworkId,
    grant_id: String,
    role: ExitRole,
    tunnel_ifname: String,
    exit_node_device_id: String,
    consumer_device_id: String,
    grant: Arc<StdMutex<SignedByController<ExitNodeGrantBody>>>,
    controller: Arc<ControllerClient>,
    pin: [u8; 32],
    active: Arc<AsyncMutex<Option<ActiveExit>>>,
    phase: Arc<StdMutex<ExitSessionPhase>>,
    forwarding: Arc<std::sync::RwLock<meshvia_core::ForwardingScope>>,
    ipc_version: u16,
) {
    let ttl_ms = grant
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .expires_at_ms
        .saturating_sub(now_ms());
    let interval = Duration::from_millis((ttl_ms / 3).clamp(5_000, 30_000));
    let mut backoff = interval;
    loop {
        tokio::time::sleep(backoff).await;
        let (generation, expires_at_ms, terminal) = {
            let state = phase
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                state.grant_generation,
                state.expires_at_ms,
                state.terminal(),
            )
        };
        if terminal || now_ms() >= expires_at_ms {
            set_exit_phase(&phase, "expired", format!("Exit grant {grant_id} expired without a successful renewal; forwarding remains blocked."), None);
            *forwarding
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Default::default();
            active.lock().await.take();
            return;
        }
        let exit = ExitNodeControlClient::new(&controller, pin);
        match exit.renew(network_id, &grant_id, generation).await {
            Ok(response) => {
                let terminal = phase
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .terminal();
                if terminal {
                    *forwarding
                        .write()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Default::default();
                    active.lock().await.take();
                    return;
                }
                let new_grant = response.grant;
                let encoded = match serde_json::to_string(&new_grant) {
                    Ok(encoded) => encoded,
                    Err(error) => {
                        set_exit_phase(
                            &phase,
                            "degraded",
                            "The renewed Grant could not be encoded; forwarding remains blocked."
                                .to_owned(),
                            Some(MeshError::with_context(
                                ErrorCode::InternalError,
                                error.to_string(),
                            )),
                        );
                        *forwarding
                            .write()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Default::default();
                        active.lock().await.take();
                        return;
                    }
                };
                let request = ExitRenewRequest {
                    version: ipc_version,
                    role,
                    grant: encoded,
                    network_id: network_id.to_hex(),
                    exit_node_device_id: exit_node_device_id.clone(),
                    consumer_device_id: consumer_device_id.clone(),
                    tunnel_ifname: tunnel_ifname.clone(),
                };
                let mut guard = active.lock().await;
                let Some(active_exit) = guard.as_mut() else {
                    return;
                };
                match active_exit.renew(&request).await {
                    Ok(status) => {
                        let terminal = {
                            let mut state = phase
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            if state.accept_active_status(&status, format!("Desktop {} session active; grant {}; generation {}; expires {}", exit_role_label(role), grant_id, status.grant_generation, status.expires_at_ms), now_ms()) {
                                *grant.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = new_grant;
                            }
                            state.terminal()
                        };
                        if terminal {
                            *forwarding
                                .write()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                Default::default();
                            guard.take();
                            return;
                        }
                        backoff = interval;
                    }
                    Err(error) => {
                        set_exit_phase(&phase, "degraded", format!("helper rejected renewal for grant {}: {}; the signed lease still enforces expiry", grant_id, error.code.name()), Some(error));
                        let terminal = phase
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .terminal();
                        if terminal {
                            *forwarding
                                .write()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                Default::default();
                            guard.take();
                            return;
                        }
                        backoff = (backoff * 2).min(Duration::from_secs(30));
                    }
                }
            }
            Err(error) => {
                let rejected = matches!(
                    error.code,
                    ErrorCode::InvalidStateTransition | ErrorCode::NetworkUnauthorized
                );
                if rejected {
                    set_exit_phase(&phase, "revoked", format!("Controller reports grant {} is no longer active ({}); forwarding remains blocked.", grant_id, error.code.name()), Some(error));
                } else {
                    set_exit_phase(&phase, "degraded", format!("controller renewal failed for grant {}: {}; signed expiry remains enforced", grant_id, error.code.name()), Some(error));
                }
                let terminal = phase
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .terminal();
                if terminal {
                    *forwarding
                        .write()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Default::default();
                    active.lock().await.take();
                    return;
                }
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interface(
        name: &str,
        ipv4: Option<Ipv4Addr>,
        gateway: Option<Ipv4Addr>,
        primary: bool,
    ) -> PhysicalEgressView {
        PhysicalEgressView {
            name: name.to_owned(),
            kind: "Ethernet".to_owned(),
            ipv4,
            gateway,
            primary,
        }
    }

    #[test]
    fn exit_auto_approval_is_limited_to_personal_or_explicit_shared_exit() {
        let network = NetworkId::from_bytes([7; 16]);
        let device = DeviceId::from_public(&[8u8; 32]);
        let mut config = crate::config::DesktopConfig {
            networks: vec![crate::config::JoinedNetwork {
                network_id: network,
                name: "Personal Mesh".to_owned(),
                role: "admin".to_owned(),
                joined_at_ms: 1,
                personal: false,
            }],
            ..Default::default()
        };
        assert!(!exit_auto_approval_allowed(&config, network));
        config.mark_personal(network);
        assert!(exit_auto_approval_allowed(&config, network));

        let shared = NetworkId::from_bytes([9; 16]);
        config.networks.push(crate::config::JoinedNetwork {
            network_id: shared,
            name: "Shared 1234".to_owned(),
            role: "admin".to_owned(),
            joined_at_ms: 1,
            personal: false,
        });
        config.upsert_shared_access(crate::config::SharedAccess {
            network_id: shared,
            device_id: device,
            display_name: "Requester".to_owned(),
            direction: crate::config::SharedDirection::GrantedByMe,
            services: vec![ShareService::Terminal],
            granted_at_ms: 1,
        });
        assert!(!exit_auto_approval_allowed(&config, shared));
        config.upsert_shared_access(crate::config::SharedAccess {
            network_id: shared,
            device_id: device,
            display_name: "Requester".to_owned(),
            direction: crate::config::SharedDirection::GrantedToMe,
            services: vec![ShareService::Exit],
            granted_at_ms: 1,
        });
        assert!(!exit_auto_approval_allowed(&config, shared));
        config.upsert_shared_access(crate::config::SharedAccess {
            network_id: shared,
            device_id: device,
            display_name: "Requester".to_owned(),
            direction: crate::config::SharedDirection::GrantedByMe,
            services: vec![ShareService::Exit],
            granted_at_ms: 1,
        });
        assert!(exit_auto_approval_allowed(&config, shared));
    }

    #[test]
    fn default_egress_skips_an_empty_first_interface() {
        let interfaces = vec![
            interface("en0", None, None, false),
            interface("en3", None, None, false),
            interface(
                "en1",
                Some(Ipv4Addr::new(10, 9, 9, 104)),
                Some(Ipv4Addr::new(10, 9, 9, 1)),
                false,
            ),
        ];
        assert_eq!(default_egress(&interfaces).as_deref(), Some("en1"));
    }

    #[test]
    fn default_egress_keeps_an_explicit_primary_interface() {
        let interfaces = vec![
            interface(
                "en0",
                Some(Ipv4Addr::new(172, 20, 54, 1)),
                Some(Ipv4Addr::new(172, 20, 54, 1)),
                false,
            ),
            interface(
                "en1",
                Some(Ipv4Addr::new(10, 9, 9, 104)),
                Some(Ipv4Addr::new(10, 9, 9, 1)),
                true,
            ),
        ];
        assert_eq!(default_egress(&interfaces).as_deref(), Some("en1"));
    }

    fn test_device(byte: u8) -> DeviceId {
        DeviceId::from_public(&[byte; 32])
    }

    fn test_network() -> NetworkId {
        NetworkId::from_hex(&hex::encode([0x22u8; 16])).unwrap()
    }

    fn test_phase(state: &str, expires_at_ms: u64) -> Arc<StdMutex<ExitSessionPhase>> {
        Arc::new(StdMutex::new(ExitSessionPhase {
            state: state.to_owned(),
            detail: String::new(),
            expires_at_ms,
            grant_generation: 1,
            error: None,
        }))
    }

    fn test_runtime(
        state: &str,
        expires_at_ms: u64,
        session_id: &str,
        tunnel: &str,
    ) -> ExitRuntimeSnapshot {
        let body = ExitNodeGrantBody {
            network_id: test_network(),
            exit_node_device_id: test_device(2),
            grantee_device_id: test_device(3),
            grant_id: "grant-1".to_owned(),
            application_id: "application-1".to_owned(),
            generation: 1,
            grant_generation: 1,
            route_scope: RouteScope {
                full_ipv4: false,
                full_ipv6: false,
                prefixes: vec![RoutePrefix::new("1.1.1.1".parse().unwrap(), 32).unwrap()],
            },
            egress: EgressKind::PhysicalInterface {
                interface: Some("en1".to_owned()),
            },
            dns_servers: Vec::new(),
            consumer_ipv4: Some(Ipv4Addr::new(10, 213, 77, 10)),
            consumer_ipv6: None,
            allow_tcp: true,
            allow_udp: true,
            allow_icmp: true,
        };
        ExitRuntimeSnapshot {
            network_id: test_network(),
            grant_id: "grant-1".to_owned(),
            role: ExitRole::Consumer,
            peer: test_device(2),
            session_id: Some(session_id.to_owned()),
            tunnel_ifname: tunnel.to_owned(),
            phase: test_phase(state, expires_at_ms),
            active: Arc::new(AsyncMutex::new(None)),
            grant: Arc::new(StdMutex::new(SignedByController {
                version: 1,
                kind: "exit-node-grant".to_owned(),
                issued_at_ms: 0,
                expires_at_ms,
                body,
                controller_public: hex::encode([4u8; 32]),
                signature: hex::encode([5u8; 64]),
            })),
            last_grant_check_ms: 0,
            rebuild_attempts: 0,
            last_rebuild_ms: 0,
            ipc_version: 4,
        }
    }

    fn test_mesh(session_id: &str, tunnel: &str, state: SessionState) -> SessionView {
        SessionView {
            state,
            network: Some(test_network()),
            peer: Some(test_device(2)),
            session_id: Some(session_id.to_owned()),
            tun: Some(tunnel.to_owned()),
            ..Default::default()
        }
    }

    fn test_helper(role: ExitRole, grant_id: &str, tunnel: &str) -> ExitStatusView {
        ExitStatusView {
            role,
            activation_id: 7,
            network_id: test_network().to_hex(),
            exit_node_device_id: test_device(2).to_hex(),
            grantee_device_id: test_device(3).to_hex(),
            grant_id: grant_id.to_owned(),
            generation: 1,
            grant_generation: 1,
            expires_at_ms: now_ms().saturating_add(60_000),
            tunnel_ifname: tunnel.to_owned(),
            overlay_ipv4: Ipv4Addr::new(10, 213, 77, 10),
            egress_interface: None,
            egress_gateway: None,
            anchor: "com.apple/250.meshvia-exit".to_owned(),
            routes: Vec::new(),
            activated_at_ms: 0,
            forwarding_initial: false,
            forwarding_changed: false,
            full_tunnel: false,
            ipv6_blocked: false,
            dns_servers: Vec::new(),
            exclude_routes: Vec::new(),
            default_route_interface: None,
        }
    }

    #[test]
    fn recovery_holds_the_same_session_and_helper_activation() {
        let runtime = test_runtime("active", now_ms() + 60_000, "session-1", "utun9");
        let mesh = test_mesh("session-1", "utun9", SessionState::Connected);
        let helper = test_helper(ExitRole::Consumer, "grant-1", "utun9");
        assert_eq!(
            exit_recovery_decision(&runtime, &mesh, Some(&helper), now_ms()),
            ExitRecoveryDecision::Hold
        );
    }

    #[test]
    fn recovery_rebuilds_when_the_mesh_session_or_tunnel_is_replaced() {
        let runtime = test_runtime("active", now_ms() + 60_000, "session-1", "utun9");
        let helper = test_helper(ExitRole::Consumer, "grant-1", "utun9");
        // A reconnect gives the bridge a new session id even if the OS reuses
        // the same utun name.
        let new_session = test_mesh("session-2", "utun9", SessionState::Connected);
        assert_eq!(
            exit_recovery_decision(&runtime, &new_session, Some(&helper), now_ms()),
            ExitRecoveryDecision::ReleaseAndRebuild
        );
        let new_tunnel = test_mesh("session-1", "utun10", SessionState::Connected);
        assert_eq!(
            exit_recovery_decision(&runtime, &new_tunnel, Some(&helper), now_ms()),
            ExitRecoveryDecision::ReleaseAndRebuild
        );
        // The helper lost the activation (crash/restart) while the session
        // stayed up.
        let same_session = test_mesh("session-1", "utun9", SessionState::Connected);
        assert_eq!(
            exit_recovery_decision(&runtime, &same_session, None, now_ms()),
            ExitRecoveryDecision::ReleaseAndRebuild
        );
    }

    #[test]
    fn recovery_releases_resources_while_the_session_is_down() {
        let runtime = test_runtime("active", now_ms() + 60_000, "session-1", "utun9");
        let mesh = test_mesh("session-1", "utun9", SessionState::Reconnecting);
        assert_eq!(
            exit_recovery_decision(&runtime, &mesh, None, now_ms()),
            ExitRecoveryDecision::ReleaseAndWait
        );
    }

    #[test]
    fn recovery_never_revives_expired_or_revoked_sessions() {
        let mesh = test_mesh("session-1", "utun9", SessionState::Connected);
        let helper = test_helper(ExitRole::Consumer, "grant-1", "utun9");
        let expired = test_runtime("active", now_ms().saturating_sub(1), "session-1", "utun9");
        assert_eq!(
            exit_recovery_decision(&expired, &mesh, Some(&helper), now_ms()),
            ExitRecoveryDecision::Stop
        );
        let revoked = test_runtime("revoked", now_ms() + 60_000, "session-1", "utun9");
        assert_eq!(
            exit_recovery_decision(&revoked, &mesh, Some(&helper), now_ms()),
            ExitRecoveryDecision::Stop
        );
    }

    #[test]
    fn full_tunnel_exclusion_parsing_rejects_default_and_ipv6() {
        let parsed =
            parse_exclusion_list("203.0.113.50/32, 100.64.0.0/10").expect("valid exclusions");
        assert_eq!(parsed.len(), 2);
        assert!(parsed.iter().any(|route| route.prefix_len == 10));
        assert!(parse_exclusion_list("0.0.0.0/0").is_err());
        assert!(parse_exclusion_list("fd7a:115c:a1e0::/48").is_err());
        assert!(parse_exclusion_list("not-a-cidr").is_err());
        assert_eq!(
            endpoint_host("https://controller.example.com/path", 443),
            Some(("controller.example.com".to_owned(), 443))
        );
        assert_eq!(
            endpoint_host("wss://relay.example.com:8443/meshvia/relay", 443),
            Some(("relay.example.com".to_owned(), 8443))
        );
        assert_eq!(
            endpoint_host("198.51.100.7:41000", 0),
            Some(("198.51.100.7".to_owned(), 41000))
        );
        assert_eq!(
            endpoint_host("[2001:db8::1]:51820", 0),
            Some(("2001:db8::1".to_owned(), 51820))
        );
    }

    #[tokio::test]
    async fn full_tunnel_keeps_fallback_relays_reachable_while_direct_is_active() {
        use meshvia_connect::relay_ticket::{
            RelayRegistrationState, RelayTicketState, RelayTicketStatus,
        };
        let directory = std::env::temp_dir().join(format!(
            "meshvia-exit-fallback-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let service = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        let mut mesh = test_mesh("direct-session", "utun-test", SessionState::Connected);
        mesh.endpoint = Some("198.51.100.40:50000".to_owned());
        mesh.relay_ticket = Some(RelayTicketStatus {
            relay_endpoint: "203.0.113.41:41000".to_owned(),
            relay_wss_endpoint: Some("203.0.113.42:443".to_owned()),
            state: RelayTicketState::Valid,
            generation: 1,
            expires_at_ms: now_ms() + 60_000,
            remaining_ms: 60_000,
            renew_at_ms: now_ms() + 30_000,
            renewals: 0,
            renewal_failures: 0,
            last_renewal_at_ms: None,
            registration: RelayRegistrationState::NotAttempted,
            last_registration_at_ms: None,
            last_error: None,
        });
        let routes = service.exit_full_tunnel_exclusions(&mesh).await.unwrap();
        drop(service);
        std::fs::remove_dir_all(directory).unwrap();
        for address in ["198.51.100.40", "203.0.113.41", "203.0.113.42"] {
            assert!(
                routes.contains(&host_route(address.parse().unwrap())),
                "missing current/fallback transport exception for {address}"
            );
        }
    }

    #[tokio::test]
    async fn full_tunnel_rejects_an_unmanaged_control_plane_proxy_before_takeover() {
        let directory = std::path::PathBuf::from(format!(
            "/tmp/mv-proxy-conflict-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let service = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        {
            let mut config = service.config.lock().await;
            config.controller = Some(crate::config::ControllerConfig {
                url: "http://127.0.0.1:8080".to_owned(),
                pinned_public_hex: hex::encode([4; 32]),
            });
            config.control_plane_proxy =
                meshvia_connect::control_plane::ControlPlaneNetworkPolicy::Environment;
        }
        let result = service
            .exit_full_tunnel_exclusions(&test_mesh(
                "session",
                "utun-test",
                SessionState::Connected,
            ))
            .await;
        drop(service);
        std::fs::remove_dir_all(directory).unwrap();
        assert!(
            result.is_err(),
            "full tunnel accepted a control proxy whose upstream is outside the managed exclusions"
        );
    }

    #[tokio::test]
    async fn recovery_exclusions_do_not_depend_on_managed_dns() {
        let directory = std::path::PathBuf::from(format!(
            "/tmp/mv-pinned-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let service = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        service.config.lock().await.controller = Some(crate::config::ControllerConfig {
            url: "https://pinned-controller.meshvia.invalid".to_owned(),
            pinned_public_hex: hex::encode([4; 32]),
        });
        service
            .endpoint_resolver
            .pin_ipv4(std::collections::BTreeMap::from([(
                "pinned-controller.meshvia.invalid".to_owned(),
                vec!["198.51.100.41".parse().unwrap()],
            )]))
            .unwrap();
        let mesh = test_mesh("new-session", "utun-new", SessionState::Connected);
        let result = service.exit_full_tunnel_exclusions(&mesh).await;
        drop(service);
        std::fs::remove_dir_all(directory).unwrap();
        assert!(result
            .expect("recovery queried managed DNS instead of shared pins")
            .contains(&host_route("198.51.100.41".parse().unwrap())));
    }

    #[test]
    fn full_tunnel_forwarding_scope_denies_the_mesh_overlay_and_management_range() {
        let scope = full_tunnel_forwarding_scope(ExitRole::Consumer);
        assert!(!scope.is_peer_only());
        assert_eq!(scope.peer_destinations.len(), 1);
        assert_eq!(scope.peer_destinations[0].prefix_len, 0);
        assert!(scope.denied_destinations.iter().any(|route| {
            route.destination.to_string() == "10.213.77.0" && route.prefix_len == 24
        }));
        assert!(scope
            .denied_destinations
            .iter()
            .any(|route| route.destination.to_string() == "100.64.0.0"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn explicit_stop_reports_cleanup_failure_without_reviving_forwarding() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        for (with_runtime, revoke) in [(false, false), (true, false), (true, true)] {
            let directory = std::path::PathBuf::from(format!(
                "/tmp/mv-stop-{}-{}",
                std::process::id(),
                now_ms()
            ));
            std::fs::create_dir_all(&directory).unwrap();
            let path = directory.join("h.sock");
            let listener = tokio::net::UnixListener::bind(&path).unwrap();
            let service = DesktopService::open_with_exit_platform(
                &directory,
                true,
                crate::exit_platform::ExitPlatformClient::new(path),
            )
            .await
            .unwrap();
            if with_runtime {
                let runtime =
                    test_runtime("recovering", now_ms() + 60_000, "old-session", "utun-old");
                *service.exit_session.lock().await = Some(ExitSessionRuntime {
                    network_id: runtime.network_id,
                    grant_id: runtime.grant_id,
                    role: runtime.role,
                    peer: runtime.peer,
                    session_id: runtime.session_id,
                    tunnel_ifname: runtime.tunnel_ifname,
                    phase: runtime.phase,
                    active: runtime.active,
                    grant: runtime.grant,
                    task: None,
                    last_grant_check_ms: 0,
                    rebuild_attempts: 0,
                    last_rebuild_ms: 0,
                    ipc_version: 4,
                });
            }
            // A failed activation can leave no runtime; explicit stop must still
            // narrow the bridge and report the Helper's failed route/DNS cleanup.
            service.set_exit_forwarding(Some(full_tunnel_forwarding_scope(ExitRole::Consumer)));
            let helper = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["op"], "exit_deactivate");
                let reply = serde_json::json!({
                    "ok": false,
                    "error": MeshError::new(ErrorCode::RouteRevertFailed),
                });
                reader
                    .get_mut()
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
            });
            let result = service
                .stop_exit_session_locked(
                    meshvia_gateway::exit_platform::ExitReleaseMode::Stop,
                    revoke,
                )
                .await;
            helper.await.unwrap();
            let stopped_scope = service.exit_forwarding.read().unwrap().clone();
            let stopped_grant_rejected = service.ensure_exit_intent(0, "grant-1").is_err();
            drop(service);
            std::fs::remove_dir_all(directory).unwrap();
            assert!(
                result.is_err(),
                "cleanup failure lost: runtime={with_runtime}, revoke={revoke}"
            );
            let error = result.unwrap_err();
            assert_eq!(error.code, ErrorCode::RouteRevertFailed);
            if revoke {
                assert!(
                    stopped_grant_rejected,
                    "a failed revoke allowed the stopped grant to be started again"
                );
                assert!(
                    error
                        .context
                        .unwrap()
                        .contains(ErrorCode::ControllerUnavailable.name()),
                    "revocation failure must also be reported after cleanup failed"
                );
            }
            assert!(
                stopped_scope.is_peer_only(),
                "stopped Exit retained test-target forwarding permission"
            );
        }
    }

    #[test]
    fn daily_enable_does_not_reuse_a_bounded_or_different_provider_grant() {
        let mut grant = test_runtime("active", now_ms() + 60_000, "session", "utun-test")
            .grant
            .lock()
            .unwrap()
            .body
            .clone();
        let offer = meshvia_gateway::exit_node::ExitNodeAdvertisementBody {
            version: 1,
            network_id: grant.network_id,
            device_id: grant.exit_node_device_id,
            generation: grant.generation,
            issued_at_ms: now_ms(),
            expires_at_ms: now_ms() + 60_000,
            display_name: "Home Studio".to_owned(),
            mtu: 1280,
            capabilities: ExitNodeCapabilities {
                ipv4: true,
                ipv6: false,
                tcp: true,
                udp: true,
                icmp: true,
                dns: true,
                egress: grant.egress.clone(),
                data_plane_ready: true,
            },
            route_scope: RouteScope {
                full_ipv4: true,
                full_ipv6: false,
                prefixes: Vec::new(),
            },
            dns_servers: vec!["223.5.5.5".parse().unwrap()],
        };
        assert!(
            !grant_matches_offer(&grant, &offer),
            "daily full-tunnel enable reused the old bounded Grant"
        );
        grant.route_scope = offer.route_scope.clone();
        grant.dns_servers = offer.dns_servers.clone();
        assert!(grant_matches_offer(&grant, &offer));
        grant.exit_node_device_id = test_device(9);
        assert!(
            !grant_matches_offer(&grant, &offer),
            "selected home device was ignored"
        );
        grant.exit_node_device_id = offer.device_id;
        grant.generation += 1;
        assert!(
            !grant_matches_offer(&grant, &offer),
            "advertisement generation was ignored"
        );
    }

    #[test]
    fn bounded_forwarding_uses_only_the_current_grant_and_role() {
        let signed_scope = RouteScope {
            full_ipv4: false,
            full_ipv6: false,
            prefixes: vec![RoutePrefix {
                address: "93.184.216.34".parse().unwrap(),
                prefix_len: 32,
            }],
        };
        for role in [ExitRole::Consumer, ExitRole::Provider] {
            let scope = grant_forwarding_scope(role, &signed_scope);
            let (destinations, sources, forbidden_destinations, forbidden_sources) = match role {
                ExitRole::Consumer => (
                    &scope.peer_destinations,
                    &scope.peer_sources,
                    &scope.local_destinations,
                    &scope.local_sources,
                ),
                ExitRole::Provider => (
                    &scope.local_destinations,
                    &scope.local_sources,
                    &scope.peer_destinations,
                    &scope.peer_sources,
                ),
            };
            assert_eq!(
                destinations.len(),
                1,
                "the active grant must replace the standing four-target list"
            );
            assert_eq!(destinations[0].destination.to_string(), "93.184.216.34");
            assert_eq!(sources, destinations);
            assert!(
                forbidden_destinations.is_empty() && forbidden_sources.is_empty(),
                "grant forwarding admitted the wrong role"
            );
        }
    }

    #[tokio::test]
    async fn revoke_intent_is_locally_final_even_when_the_controller_is_unavailable() {
        let directory = std::path::PathBuf::from(format!(
            "/tmp/mv-revoke-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let service = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        let epoch = service
            .exit_intent_epoch
            .load(std::sync::atomic::Ordering::SeqCst);
        service.set_exit_forwarding(Some(full_tunnel_forwarding_scope(ExitRole::Consumer)));
        let operation = service.exit_operation.lock().await;
        let mut revoke =
            Box::pin(service.exit_node_revoke(test_network(), "grant-1".to_owned(), None));
        assert!(tokio::time::timeout(Duration::from_millis(10), &mut revoke)
            .await
            .is_err());
        let blocked_before_network_io = service.exit_forwarding.read().unwrap().is_peer_only();
        drop(operation);
        let result = revoke.await;
        assert!(
            result.is_err(),
            "offline revocation must not claim Controller success"
        );
        let rejected = service.ensure_exit_intent(epoch, "grant-1").is_err();
        let rejected_in_next_epoch = service
            .ensure_exit_intent(
                service
                    .exit_intent_epoch
                    .load(std::sync::atomic::Ordering::SeqCst),
                "grant-1",
            )
            .is_err();
        drop(service);
        let reopened = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        let rejected_after_restart = reopened.ensure_exit_intent(0, "grant-1").is_err();
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
        assert!(
            blocked_before_network_io,
            "revocation waited behind network IO with forwarding still authorized"
        );
        assert!(
            rejected_after_restart,
            "Desktop restart forgot the stopped Grant while Controller revoke was unavailable"
        );
        assert!(
            rejected && rejected_in_next_epoch,
            "a failed Controller revoke lost the local terminal intent"
        );
    }

    #[tokio::test]
    async fn failed_stop_persistence_is_reported_without_losing_local_cancellation() {
        let directory = std::path::PathBuf::from(format!(
            "/tmp/mv-persist-fail-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let service = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        if service.config_path.exists() {
            std::fs::remove_file(&service.config_path).unwrap();
        }
        std::fs::create_dir(&service.config_path).unwrap();
        service.set_exit_forwarding(Some(full_tunnel_forwarding_scope(ExitRole::Consumer)));
        let error = service
            .exit_node_revoke(test_network(), "grant-1".to_owned(), None)
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::PlatformIo);
        let context = error.context.unwrap();
        assert!(
            context.contains("Stop persistence failed")
                && context.contains("Grant revocation failed")
        );
        assert!(service.exit_forwarding.read().unwrap().is_peer_only());
        assert!(service.ensure_exit_intent(1, "grant-1").is_err());
        drop(service);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn user_stop_cancels_forwarding_before_waiting_for_inflight_enable() {
        let directory = std::path::PathBuf::from(format!(
            "/tmp/mv-stop-race-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let service = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        service.set_exit_forwarding(Some(full_tunnel_forwarding_scope(ExitRole::Consumer)));
        let operation = service.exit_operation.lock().await;
        let mut stop = Box::pin(service.exit_session_stop(test_network()));
        assert!(tokio::time::timeout(Duration::from_millis(10), &mut stop)
            .await
            .is_err());
        let scope = service.exit_forwarding.read().unwrap().clone();
        drop(stop);
        drop(operation);
        drop(service);
        std::fs::remove_dir_all(directory).unwrap();
        assert!(
            scope.is_peer_only(),
            "user stop waited behind network IO with forwarding still authorized"
        );
    }

    #[tokio::test]
    async fn recovery_cancels_a_stalled_renewal_before_waiting_for_its_control_socket() {
        let directory = std::path::PathBuf::from(format!(
            "/tmp/mv-renew-cancel-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let service = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        let runtime = test_runtime("active", now_ms() + 60_000, "old-session", "utun-old");
        let active = runtime.active.clone();
        let entered = Arc::new(tokio::sync::Notify::new());
        let task_entered = entered.clone();
        let task = tokio::spawn(async move {
            let _guard = active.lock().await;
            task_entered.notify_one();
            std::future::pending::<()>().await;
        });
        let abort = task.abort_handle();
        entered.notified().await;
        *service.exit_session.lock().await = Some(ExitSessionRuntime {
            network_id: runtime.network_id,
            grant_id: runtime.grant_id,
            role: runtime.role,
            peer: runtime.peer,
            session_id: runtime.session_id,
            tunnel_ifname: runtime.tunnel_ifname,
            phase: runtime.phase,
            active: runtime.active,
            grant: runtime.grant,
            task: Some(task),
            last_grant_check_ms: 0,
            rebuild_attempts: 0,
            last_rebuild_ms: 0,
            ipc_version: 4,
        });
        let snapshot = service.exit_runtime_snapshot().await.unwrap();
        let result = tokio::time::timeout(
            Duration::from_millis(100),
            service.release_reconciled_activation(&snapshot, None),
        )
        .await;
        abort.abort();
        drop(service);
        std::fs::remove_dir_all(directory).unwrap();
        assert!(
            result.is_ok(),
            "recovery waited for a stuck renewal before cancelling it"
        );
        result.unwrap().unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn repeated_terminal_events_do_not_rewrite_persisted_config() {
        use std::os::unix::fs::MetadataExt;
        let directory = std::path::PathBuf::from(format!(
            "/tmp/mv-terminal-once-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let service = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        service
            .remember_stopped_exit_grant("grant-1")
            .await
            .unwrap();
        let before = std::fs::metadata(&service.config_path).unwrap().ino();
        service
            .remember_stopped_exit_grant("grant-1")
            .await
            .unwrap();
        let after = std::fs::metadata(&service.config_path).unwrap().ino();
        drop(service);
        std::fs::remove_dir_all(directory).unwrap();
        assert_eq!(
            before, after,
            "duplicate terminal events rewrote the durable configuration"
        );
    }

    #[test]
    fn late_phase_errors_never_replace_terminal_intents() {
        for terminal in ["revoked", "expired", "stopped"] {
            let phase = test_phase(terminal, now_ms() + 60_000);
            let before = phase.lock().unwrap().clone();
            set_exit_phase(
                &phase,
                "degraded",
                "late controller error".to_owned(),
                Some(MeshError::new(ErrorCode::ControllerUnavailable)),
            );
            let after = phase.lock().unwrap();
            assert_eq!(
                after.state, before.state,
                "late errors reopened a terminal Exit intent"
            );
            assert_eq!(after.detail, before.detail);
        }
    }

    #[test]
    fn late_helper_receipts_cannot_revive_terminal_or_downgrade_a_newer_lease() {
        for terminal in ["revoked", "expired", "stopped"] {
            let phase = test_phase(terminal, now_ms() + 60_000);
            let mut phase = phase.lock().unwrap();
            let before = phase.clone();
            let status = test_helper(ExitRole::Consumer, "grant-1", "utun-test");
            assert!(
                !phase.accept_active_status(&status, "late renewal".to_owned(), now_ms()),
                "late renewal revived {terminal}"
            );
            assert_eq!(phase.state, before.state);
            assert_eq!(phase.expires_at_ms, before.expires_at_ms);
        }
        let phase = test_phase("active", now_ms() + 60_000);
        let mut phase = phase.lock().unwrap();
        phase.grant_generation = 3;
        let mut status = test_helper(ExitRole::Consumer, "grant-1", "utun-test");
        status.grant_generation = 2;
        assert!(!phase.accept_active_status(&status, "old generation".to_owned(), now_ms()));
        assert_eq!(phase.grant_generation, 3);
        status.grant_generation = 4;
        status.expires_at_ms = now_ms() - 1;
        assert!(!phase.accept_active_status(&status, "expired receipt".to_owned(), now_ms()));
        status.expires_at_ms = now_ms() + 90_000;
        assert!(phase.accept_active_status(&status, "fresh renewal".to_owned(), now_ms()));
        assert_eq!(phase.grant_generation, 4);
    }

    #[test]
    fn cleanup_failure_cannot_hold_matching_but_unproven_activation_metadata() {
        let runtime = test_runtime("recovering", now_ms() + 60_000, "old-session", "utun-old");
        runtime.phase.lock().unwrap().error = Some(MeshError::new(ErrorCode::RouteRevertFailed));
        let mesh = test_mesh("old-session", "utun-old", SessionState::Connected);
        let helper = test_helper(ExitRole::Consumer, "grant-1", "utun-old");
        assert_eq!(exit_recovery_decision(&runtime, &mesh, Some(&helper), now_ms()), ExitRecoveryDecision::ReleaseAndRebuild,
            "matching metadata hid the failed cleanup and could claim active with peer-only forwarding");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_recovery_cleanup_is_visible_and_keeps_terminal_intents_final() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        for initial_phase in ["active", "revoked"] {
            let directory = std::path::PathBuf::from(format!(
                "/tmp/mv-reconcile-fail-{}-{}",
                std::process::id(),
                now_ms()
            ));
            std::fs::create_dir_all(&directory).unwrap();
            let socket = directory.join("h.sock");
            let listener = tokio::net::UnixListener::bind(&socket).unwrap();
            let service = DesktopService::open_with_exit_platform(
                &directory,
                true,
                crate::exit_platform::ExitPlatformClient::new(socket),
            )
            .await
            .unwrap();
            let runtime = test_runtime(initial_phase, now_ms() + 60_000, "old-session", "utun-old");
            *service.exit_session.lock().await = Some(ExitSessionRuntime {
                network_id: runtime.network_id,
                grant_id: runtime.grant_id,
                role: runtime.role,
                peer: runtime.peer,
                session_id: runtime.session_id,
                tunnel_ifname: runtime.tunnel_ifname,
                phase: runtime.phase,
                active: runtime.active,
                grant: runtime.grant,
                task: None,
                last_grant_check_ms: 0,
                rebuild_attempts: 0,
                last_rebuild_ms: 0,
                ipc_version: 4,
            });
            service.status.update(|view| {
                *view = test_mesh("new-session", "utun-new", SessionState::Connected)
            });
            service.set_exit_forwarding(Some(full_tunnel_forwarding_scope(ExitRole::Consumer)));
            let helper = tokio::spawn(async move {
                for op in ["exit_status", "exit_deactivate"] {
                    let (stream, _) = listener.accept().await.unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(request["op"], op);
                    let response = if op == "exit_status" {
                        serde_json::json!({"ok": true, "exit_status": test_helper(ExitRole::Consumer, "grant-1", "utun-old")})
                    } else {
                        serde_json::json!({"ok": false, "error": MeshError::new(ErrorCode::RouteRevertFailed)})
                    };
                    reader
                        .get_mut()
                        .write_all(format!("{response}\n").as_bytes())
                        .await
                        .unwrap();
                }
            });
            service.exit_reconcile().await;
            helper.await.unwrap();
            let view = service.exit_session_view().await;
            let narrowed = service.exit_forwarding.read().unwrap().is_peer_only();
            let stopped_grant_rejected = service.ensure_exit_intent(0, "grant-1").is_err();
            drop(service);
            std::fs::remove_dir_all(directory).unwrap();
            assert_eq!(
                view.error.map(|error| error.code),
                Some(ErrorCode::RouteRevertFailed),
                "recovery hid the failed local cleanup behind a later step"
            );
            assert!(narrowed);
            if initial_phase == "revoked" {
                assert!(
                    stopped_grant_rejected,
                    "remote terminal Grant remained eligible for automatic Provider sync"
                );
            }
            assert_eq!(
                view.state,
                if initial_phase == "revoked" {
                    "revoked"
                } else {
                    "recovering"
                }
            );
        }
    }

    #[tokio::test]
    async fn losing_the_tunnel_removes_all_exit_forwarding_permission() {
        let directory =
            std::path::PathBuf::from(format!("/tmp/mv-lost-{}-{}", std::process::id(), now_ms()));
        let service = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        service.set_exit_forwarding(Some(full_tunnel_forwarding_scope(ExitRole::Consumer)));
        let runtime = test_runtime("recovering", now_ms() + 60_000, "old-session", "utun-old");
        service
            .release_reconciled_activation(&runtime, None)
            .await
            .unwrap();
        let scope = service.exit_forwarding.read().unwrap().clone();
        drop(service);
        std::fs::remove_dir_all(directory).unwrap();
        assert!(
            scope.is_peer_only(),
            "lost TUN retained Internet forwarding permission"
        );
    }

    // Real signed local Controller; only Helper IPC is a test double. No OS
    // routes or production identities are touched by this concurrency test.
    #[cfg(unix)]
    #[tokio::test]
    async fn stopping_an_inflight_enable_leaves_no_late_active_authority() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        for (case, path, after_handler) in [
            (0, "/p1/exit/status", false),
            (1, "/p1/exit/request", true),
            (2, "/p1/exit/approve", false),
            (3, "/p1/exit/approve", true),
            (4, "/p1/exit/request", false),
        ] {
            let directory = std::path::PathBuf::from(format!(
                "/tmp/mv-stop-approval-{}-{}-{case}",
                std::process::id(),
                now_ms()
            ));
            std::fs::create_dir_all(&directory).unwrap();
            let socket = directory.join("h.sock");
            let listener = tokio::net::UnixListener::bind(&socket).unwrap();
            let helper = tokio::spawn(async move {
                loop {
                    let (stream, _) = listener.accept().await.unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let response = match request["op"].as_str().unwrap() {
                        "exit_capabilities" => serde_json::json!({"ok":true,"capabilities":{
                            "ipc_version":4,"exit_supported":true,"controller_trust_configured":true,
                            "forwarding_enabled":false,"pf_available":true,"physical_interfaces":[{
                                "name":"en1","kind":"test-only","ipv4":"10.9.9.104","gateway":"10.9.9.1","primary":true
                            }],"limitations":[],"dns_servers":[],"blocked":false
                        }}),
                        "exit_status" | "exit_deactivate" => serde_json::json!({"ok":true}),
                        other => {
                            panic!("unexpected privileged operation in cancellation test: {other}")
                        }
                    };
                    reader
                        .get_mut()
                        .write_all(format!("{response}\n").as_bytes())
                        .await
                        .unwrap();
                }
            });
            let controller = meshvia_controller::Controller::open(
                directory.join("controller.json"),
                directory.join("controller.key"),
                "",
            )
            .unwrap();
            let public = hex::encode(controller.controller_public());
            let hold = Arc::new(AtomicBool::new(false));
            let entered = Arc::new(tokio::sync::Notify::new());
            let release = Arc::new(tokio::sync::Notify::new());
            let middleware = {
                let hold = hold.clone();
                let entered = entered.clone();
                let release = release.clone();
                axum::middleware::from_fn(
                    move |request: axum::extract::Request, next: axum::middleware::Next| {
                        let hold = hold.clone();
                        let entered = entered.clone();
                        let release = release.clone();
                        async move {
                            let paused =
                                request.uri().path() == path && hold.swap(false, Ordering::SeqCst);
                            if paused && !after_handler {
                                entered.notify_one();
                                release.notified().await;
                            }
                            let response = next.run(request).await;
                            if paused && after_handler {
                                entered.notify_one();
                                release.notified().await;
                            }
                            response
                        }
                    },
                )
            };
            let app = meshvia_controller::router(controller).layer(middleware);
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            let a = DesktopService::open_with_exit_platform(
                directory.join("a"),
                true,
                crate::exit_platform::ExitPlatformClient::new(socket.clone()),
            )
            .await
            .unwrap();
            let b = DesktopService::open_with_exit_platform(
                directory.join("b"),
                true,
                crate::exit_platform::ExitPlatformClient::new(socket),
            )
            .await
            .unwrap();
            a.set_controller(url.clone(), public.clone()).await.unwrap();
            b.set_controller(url, public).await.unwrap();
            let network = a
                .create_network("stop approval race".to_owned())
                .await
                .unwrap()
                .network_id;
            let invite = a.create_invite(network).await.unwrap();
            let joined = b.request_join(invite.code).await.unwrap();
            a.approve_join(network, joined.pending_id.clone())
                .await
                .unwrap();
            b.join_status(network, joined.pending_id).await.unwrap();
            let offered = b
                .exit_node_publish(
                    network,
                    "test home".to_owned(),
                    Some("1.1.1.1/32".to_owned()),
                    Some("en1".to_owned()),
                )
                .await
                .unwrap();
            let egress = offered.nodes[0].egress_id.clone();
            hold.store(true, Ordering::SeqCst);
            let enabling = {
                let a = a.clone();
                tokio::spawn(async move { a.exit_session_enable(network, Some(egress)).await })
            };
            tokio::time::timeout(Duration::from_secs(5), entered.notified())
                .await
                .expect("target HTTP operation was not reached");
            let stop = a.exit_session_stop(network).await;
            release.notify_one();
            let enabled = tokio::time::timeout(Duration::from_secs(5), enabling)
                .await
                .unwrap()
                .unwrap();
            let final_view = a.exit_node_view(network).await.unwrap();
            let active = final_view
                .grants
                .iter()
                .filter(|grant| grant.status == ExitGrantStatus::Active)
                .count();
            let pending = final_view
                .applications
                .iter()
                .filter(|application| application.status == ExitApplicationStatus::Pending)
                .count();
            let state = a.exit_session_view().await.state;
            drop(a);
            drop(b);
            server.abort();
            helper.abort();
            std::fs::remove_dir_all(directory).unwrap();
            stop.unwrap();
            assert!(enabled.is_err(), "case {case} enabled after Stop");
            assert_eq!(state, "stopped");
            assert_eq!(active, 0, "case {case} left a late active grant after Stop; its Provider could automatically forward");
            assert_eq!(
                pending, 0,
                "case {case} left a pending request that could later be approved after Stop"
            );
        }
    }

    #[tokio::test]
    async fn idle_exit_has_no_internet_forwarding_permission() {
        let directory =
            std::path::PathBuf::from(format!("/tmp/mv-idle-{}-{}", std::process::id(), now_ms()));
        let service = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        let scope = service.exit_forwarding.read().unwrap().clone();
        drop(service);
        std::fs::remove_dir_all(directory).unwrap();
        assert!(
            scope.is_peer_only(),
            "an idle Desktop retained Internet forwarding permission"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn full_forwarding_waits_for_a_successful_helper_activation() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        for (helper_ok, status_full, cancel, success) in [
            (false, false, false, false),
            (true, true, false, true),
            (true, false, false, false),
            (true, true, true, false),
        ] {
            let directory = std::path::PathBuf::from(format!(
                "/tmp/mv-start-{}-{}",
                std::process::id(),
                now_ms()
            ));
            std::fs::create_dir_all(&directory).unwrap();
            let path = directory.join("h.sock");
            let listener = tokio::net::UnixListener::bind(&path).unwrap();
            let service = DesktopService::open_with_exit_platform(
                &directory,
                true,
                crate::exit_platform::ExitPlatformClient::new(path),
            )
            .await
            .unwrap();
            service.set_exit_forwarding(Some(full_tunnel_forwarding_scope(ExitRole::Consumer)));
            let forwarding = service.exit_forwarding.clone();
            let cancelling_service = service.clone();
            let helper = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["op"], "exit_activate");
                let observed = !forwarding.read().unwrap().is_peer_only();
                if cancel {
                    cancelling_service
                        .exit_intent_epoch
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                let reply = if helper_ok {
                    let mut status = test_helper(ExitRole::Consumer, "grant-1", "utun-test");
                    status.full_tunnel = status_full;
                    status.ipv6_blocked = status_full;
                    serde_json::json!({"ok": true, "exit_status": status})
                } else {
                    serde_json::json!({"ok": false, "error": MeshError::new(ErrorCode::RouteApplyFailed)})
                };
                reader
                    .get_mut()
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
                observed
            });
            let runtime = test_runtime("recovering", now_ms() + 60_000, "session", "utun-test");
            let mut grant = runtime.grant.lock().unwrap().clone();
            grant.body.route_scope = RouteScope {
                full_ipv4: true,
                full_ipv6: false,
                prefixes: Vec::new(),
            };
            let request = exit_activate_request(
                test_network(),
                ExitRole::Consumer,
                &grant,
                "grant-1".to_owned(),
                "utun-test".to_owned(),
                4,
                true,
                Vec::new(),
                true,
            )
            .unwrap();
            let result = service.activate_exit_data_plane(&request, 0).await;
            let pending_forwarding = helper.await.unwrap();
            let active_forwarding = !service.exit_forwarding.read().unwrap().is_peer_only();
            assert_eq!(result.is_ok(), success);
            drop(result);
            drop(service);
            std::fs::remove_dir_all(directory).unwrap();
            assert!(
                !pending_forwarding,
                "full forwarding was enabled before the Helper acknowledged activation"
            );
            assert_eq!(
                active_forwarding, success,
                "a failed activation left full forwarding enabled"
            );
        }
    }

    #[test]
    fn full_tunnel_carries_assigned_overlay_sources_and_internet_replies() {
        let policy = |local: &str, peer: &str, role: ExitRole| {
            meshvia_core::PacketPolicy::new(
                test_network(),
                meshvia_types::DeviceId::from_bytes([2; 32]),
                vec![local.parse().unwrap()],
                vec![peer.parse().unwrap()],
                1280,
            )
            .unwrap()
            .with_forwarding_scope(full_tunnel_forwarding_scope(role))
            .unwrap()
        };
        let packet = |source: &str, destination: &str| {
            meshvia_core::packet::build_echo_request(
                meshvia_types::IpFamily::V4,
                source.parse().unwrap(),
                destination.parse().unwrap(),
                7,
                1,
                b"exit-packet-regression",
            )
            .unwrap()
            .packet
        };
        let consumer = policy("10.213.77.1", "10.213.77.2", ExitRole::Consumer);
        let provider = policy("10.213.77.2", "10.213.77.1", ExitRole::Provider);
        let request = packet("10.213.77.1", "93.184.216.34");
        consumer.validate_outbound(&request).unwrap();
        provider.validate_inbound(&request).unwrap();
        let response = packet("93.184.216.34", "10.213.77.1");
        provider.validate_outbound(&response).unwrap();
        consumer.validate_inbound(&response).unwrap();
        let mesh = packet("10.213.77.1", "10.213.77.2");
        consumer.validate_outbound(&mesh).unwrap();
        provider.validate_inbound(&mesh).unwrap();
        for source in [
            "10.213.77.2",
            "10.213.77.99",
            "100.122.109.61",
            "93.184.216.34",
        ] {
            assert_eq!(
                consumer
                    .validate_outbound(&packet(source, "93.184.216.34"))
                    .unwrap_err()
                    .code,
                ErrorCode::PacketSourceUnauthorized
            );
        }
        assert_eq!(
            consumer
                .validate_outbound(&packet("10.213.77.1", "10.213.77.99"))
                .unwrap_err()
                .code,
            ErrorCode::PacketDestinationUnauthorized
        );
        assert_eq!(
            consumer
                .validate_inbound(&packet("10.213.77.1", "10.213.77.1"))
                .unwrap_err()
                .code,
            ErrorCode::PacketSourceUnauthorized
        );
        assert_eq!(
            provider
                .validate_inbound(&packet("93.184.216.34", "1.1.1.1"))
                .unwrap_err()
                .code,
            ErrorCode::PacketSourceUnauthorized
        );
        assert_eq!(
            consumer
                .validate_inbound(&packet("93.184.216.34", "1.1.1.1"))
                .unwrap_err()
                .code,
            ErrorCode::PacketDestinationUnauthorized
        );
        assert_eq!(
            provider
                .validate_outbound(&packet("10.213.77.2", "1.1.1.1"))
                .unwrap_err()
                .code,
            ErrorCode::PacketDestinationUnauthorized
        );
    }

    #[test]
    fn rebuild_backoff_is_bounded() {
        assert_eq!(exit_rebuild_backoff(0), 2_000);
        assert_eq!(exit_rebuild_backoff(1), 4_000);
        assert_eq!(exit_rebuild_backoff(4), 30_000);
        assert_eq!(exit_rebuild_backoff(99), 30_000);
    }
}
