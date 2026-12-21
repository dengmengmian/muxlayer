//! Exit-node control-plane API types and the typed client adapter.
//!
//! The controller owns advertising, applications, grants and revocations.
//! Discovery is not authorization: the view exposes a signed advertisement,
//! the caller's own application/grant state, and a provider readiness flag.
//! The client must still verify every nested signature and must not mark a
//! remote exit available when `data_plane_ready` is false.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use meshvia_connect::control::ControllerClient;
use meshvia_connect::identity::DeviceId;
use meshvia_connect::wire::{now_ms, SignedByController};
use meshvia_types::{ErrorCode, MeshError, NetworkId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::exit_node::{
    EgressKind, ExitNodeAdvertisementBody, ExitNodeCapabilities, ExitNodeGrantBody,
    ExitNodeGrantRevocationBody, ExitNodeRevocationBody, RouteScope, SignedExitNodeAdvertisement,
    EXIT_NODE_GRANT_KIND, EXIT_NODE_GRANT_REVOCATION_KIND, EXIT_NODE_REVOCATION_KIND,
};

pub const EXIT_NODE_API_VERSION: u16 = 2;
pub const DEFAULT_EXIT_GRANT_TTL_MS: u64 = 5 * 60 * 1000;
pub const MAX_EXIT_GRANT_TTL_MS: u64 = 10 * 60 * 1000;
pub const MAX_EXIT_NODES_PER_NETWORK: usize = 64;
pub const MAX_EXIT_APPLICATIONS_PER_NETWORK: usize = 512;
pub const MAX_EXIT_GRANTS_PER_EGRESS: usize = 256;
pub const MAX_EXIT_AUDIT_RECORDS: usize = 1024;

pub const EXIT_NODE_KIND_PUBLISH: &str = "exit-node-publish-v1";
pub const EXIT_NODE_KIND_WITHDRAW: &str = "exit-node-withdraw-v1";
pub const EXIT_NODE_KIND_LIST: &str = "exit-node-list-v1";
pub const EXIT_NODE_KIND_GET: &str = "exit-node-get-v1";
pub const EXIT_NODE_KIND_REQUEST: &str = "exit-node-request-v1";
pub const EXIT_NODE_KIND_APPROVE: &str = "exit-node-approve-v1";
pub const EXIT_NODE_KIND_DENY: &str = "exit-node-deny-v1";
pub const EXIT_NODE_KIND_REVOKE: &str = "exit-node-revoke-v1";
pub const EXIT_NODE_KIND_RENEW: &str = "exit-node-renew-v1";
pub const EXIT_NODE_KIND_STATUS: &str = "exit-node-status-v1";

/// Stable egress identity for one provider in one network. A provider that
/// republishes with a new generation keeps the same egress id.
pub fn egress_id(network_id: NetworkId, provider: DeviceId) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"meshvia-exit-node-egress-v1");
    hasher.update(network_id.as_bytes());
    hasher.update(provider.as_bytes());
    let digest = hasher.finalize();
    format!("eg_{}", hex::encode(&digest[..8]))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteExitType {
    RemotePhysicalNetwork,
    RemoteSystemNetwork,
    RemoteNativeProxy,
    RemoteExternalProxy,
    RemoteRoutingPolicy,
    RemoteSubnet,
    Unknown,
}

impl RemoteExitType {
    pub fn from_egress(egress: &EgressKind) -> Self {
        match egress {
            EgressKind::PhysicalInterface { .. } => Self::RemotePhysicalNetwork,
            EgressKind::SystemDefault => Self::RemoteSystemNetwork,
            EgressKind::ManagedProxy { .. } => Self::RemoteNativeProxy,
            EgressKind::Unknown => Self::Unknown,
        }
    }

    pub fn is_implemented(self) -> bool {
        matches!(self, Self::RemotePhysicalNetwork)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitNodeAvailability {
    /// A valid advertisement exists, but the provider has not claimed a real
    /// forwarding data plane.
    Advertised,
    /// The provider claims a real data plane and the egress type is
    /// implemented. This is still not proof that this consumer's data path is
    /// working; the registry marks Available only after its own check.
    DataPlaneReady,
    /// The egress type is not implemented by this client.
    UnsupportedType,
    Withdrawn,
    Expired,
}

impl ExitNodeAvailability {
    pub fn from_advertisement(
        capabilities: &ExitNodeCapabilities,
        withdrawn: bool,
        expires_at_ms: u64,
        now: u64,
    ) -> Self {
        if withdrawn {
            return Self::Withdrawn;
        }
        if now > expires_at_ms {
            return Self::Expired;
        }
        let kind = RemoteExitType::from_egress(&capabilities.egress);
        if !kind.is_implemented() {
            return Self::UnsupportedType;
        }
        if capabilities.data_plane_ready {
            Self::DataPlaneReady
        } else {
            Self::Advertised
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitApplicationStatus {
    Pending,
    Approved,
    Denied,
    Revoked,
    Expired,
    Withdrawn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitGrantStatus {
    Active,
    Revoked,
    Expired,
    Withdrawn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeAdvertisementView {
    pub egress_id: String,
    pub network_id: NetworkId,
    pub provider_device_id: DeviceId,
    pub advertisement: SignedExitNodeAdvertisement,
    pub remote_type: RemoteExitType,
    pub availability: ExitNodeAvailability,
    pub received_at_ms: u64,
    pub withdrawn: bool,
    /// Whole-egress revocation signed by the controller, if the provider
    /// withdrew or an administrator revoked the egress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revocation: Option<SignedByController<ExitNodeRevocationBody>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeApplicationView {
    pub application_id: String,
    pub network_id: NetworkId,
    pub egress_id: String,
    pub provider_device_id: DeviceId,
    pub consumer_device_id: DeviceId,
    pub status: ExitApplicationStatus,
    pub requested_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_ms: Option<u64>,
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumer_ipv4: Option<Ipv4Addr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumer_ipv6: Option<Ipv6Addr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeGrantView {
    pub grant_id: String,
    pub application_id: String,
    pub network_id: NetworkId,
    pub egress_id: String,
    pub provider_device_id: DeviceId,
    pub consumer_device_id: DeviceId,
    /// Advertisement generation the grant was issued against.
    pub generation: u64,
    /// Monotonic issuance counter for this grant id.
    #[serde(default)]
    pub grant_generation: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub status: ExitGrantStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub grant: SignedByController<ExitNodeGrantBody>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revocation: Option<SignedByController<ExitNodeGrantRevocationBody>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishExitNodeRequest {
    pub network_id: NetworkId,
    pub advertisement: SignedExitNodeAdvertisement,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithdrawExitNodeRequest {
    pub network_id: NetworkId,
    pub egress_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListExitNodesRequest {
    pub network_id: NetworkId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetExitNodeRequest {
    pub network_id: NetworkId,
    pub egress_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestExitNodeRequest {
    pub network_id: NetworkId,
    pub egress_id: String,
    pub consumer_ipv4: Option<Ipv4Addr>,
    pub consumer_ipv6: Option<Ipv6Addr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApproveExitNodeRequest {
    pub network_id: NetworkId,
    pub application_id: String,
    /// Bounded by the controller; `None` uses the controller default.
    pub ttl_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DenyExitNodeRequest {
    pub network_id: NetworkId,
    pub application_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokeExitNodeRequest {
    pub network_id: NetworkId,
    pub grant_id: String,
    pub reason: String,
}

/// Ask the controller to extend an existing active grant. `grant_generation`
/// is the issuance counter the caller currently holds; the controller only
/// mints a newer grant when it matches, and refuses entirely after revocation,
/// withdrawal or expiry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenewExitNodeRequest {
    pub network_id: NetworkId,
    pub grant_id: String,
    pub grant_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeStatusRequest {
    pub network_id: NetworkId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodePublishResponse {
    pub network_id: NetworkId,
    pub egress_id: String,
    pub advertisement: SignedExitNodeAdvertisement,
    pub availability: ExitNodeAvailability,
    pub received_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeWithdrawResponse {
    pub network_id: NetworkId,
    pub egress_id: String,
    pub revocation: SignedByController<ExitNodeRevocationBody>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeListResponse {
    pub network_id: NetworkId,
    pub nodes: Vec<ExitNodeAdvertisementView>,
    pub my_applications: Vec<ExitNodeApplicationView>,
    pub my_grants: Vec<ExitNodeGrantView>,
    pub server_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeGetResponse {
    pub network_id: NetworkId,
    pub node: ExitNodeAdvertisementView,
    pub my_application: Option<ExitNodeApplicationView>,
    pub my_grant: Option<ExitNodeGrantView>,
    pub server_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeApplicationResponse {
    pub network_id: NetworkId,
    pub application: ExitNodeApplicationView,
    pub server_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeApprovalResponse {
    pub network_id: NetworkId,
    pub application: ExitNodeApplicationView,
    pub grant: SignedByController<ExitNodeGrantBody>,
    pub server_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeAck {
    pub network_id: NetworkId,
    pub application_id: Option<String>,
    pub grant_id: Option<String>,
    pub status: String,
    pub server_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeRenewalResponse {
    pub network_id: NetworkId,
    pub grant: SignedByController<ExitNodeGrantBody>,
    pub server_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeStatusResponse {
    pub network_id: NetworkId,
    pub nodes: Vec<ExitNodeAdvertisementView>,
    pub applications: Vec<ExitNodeApplicationView>,
    pub grants: Vec<ExitNodeGrantView>,
    pub server_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeAuditRecord {
    pub at_ms: u64,
    pub network_id: NetworkId,
    pub actor_device_id: DeviceId,
    pub action: String,
    pub egress_id: Option<String>,
    pub consumer_device_id: Option<DeviceId>,
    pub result: String,
}

pub struct ExitNodeControlClient<'a> {
    controller: &'a ControllerClient,
    controller_public: [u8; 32],
}

impl<'a> ExitNodeControlClient<'a> {
    pub fn new(controller: &'a ControllerClient, controller_public: [u8; 32]) -> Self {
        Self {
            controller,
            controller_public,
        }
    }

    pub async fn publish(
        &self,
        request: PublishExitNodeRequest,
    ) -> Result<ExitNodePublishResponse, MeshError> {
        let network = request.network_id;
        let provider = request.advertisement.body.device_id;
        let response: ExitNodePublishResponse = self
            .controller
            .verified_control_request("/p1/exit/publish", request, EXIT_NODE_KIND_PUBLISH)
            .await?;
        if response.network_id != network
            || response.advertisement.body.network_id != network
            || response.advertisement.body.device_id != provider
        {
            return Err(protocol_error(
                "publish response belongs to another network or device",
            ));
        }
        response
            .advertisement
            .verify(now_ms())
            .map_err(|error| protocol_error(error.to_string()))?;
        Ok(response)
    }

    pub async fn withdraw(
        &self,
        network: NetworkId,
        egress: impl Into<String>,
        reason: impl Into<String>,
    ) -> Result<ExitNodeWithdrawResponse, MeshError> {
        let egress = egress.into();
        let response: ExitNodeWithdrawResponse = self
            .controller
            .verified_control_request(
                "/p1/exit/withdraw",
                WithdrawExitNodeRequest {
                    network_id: network,
                    egress_id: egress.clone(),
                    reason: reason.into(),
                },
                EXIT_NODE_KIND_WITHDRAW,
            )
            .await?;
        if response.network_id != network || response.egress_id != egress {
            return Err(protocol_error(
                "withdraw response belongs to another egress",
            ));
        }
        self.verify_egress_revocation(&response.revocation, network)?;
        Ok(response)
    }

    pub async fn list(&self, network: NetworkId) -> Result<ExitNodeListResponse, MeshError> {
        let response: ExitNodeListResponse = self
            .controller
            .verified_control_request(
                "/p1/exit/list",
                ListExitNodesRequest {
                    network_id: network,
                },
                EXIT_NODE_KIND_LIST,
            )
            .await?;
        if response.network_id != network {
            return Err(protocol_error("list response belongs to another network"));
        }
        self.verify_views(&response.nodes)?;
        self.verify_grants(&response.my_grants, network)?;
        self.verify_applications(&response.my_applications, network)?;
        Ok(response)
    }

    pub async fn get(
        &self,
        network: NetworkId,
        egress: &str,
    ) -> Result<ExitNodeGetResponse, MeshError> {
        let response: ExitNodeGetResponse = self
            .controller
            .verified_control_request(
                "/p1/exit/get",
                GetExitNodeRequest {
                    network_id: network,
                    egress_id: egress.to_owned(),
                },
                EXIT_NODE_KIND_GET,
            )
            .await?;
        if response.network_id != network || response.node.egress_id != egress {
            return Err(protocol_error("get response belongs to another egress"));
        }
        self.verify_views(std::slice::from_ref(&response.node))?;
        if let Some(grant) = &response.my_grant {
            self.verify_grants(std::slice::from_ref(grant), network)?;
        }
        if let Some(application) = &response.my_application {
            self.verify_applications(std::slice::from_ref(application), network)?;
        }
        Ok(response)
    }

    pub async fn request(
        &self,
        request: RequestExitNodeRequest,
    ) -> Result<ExitNodeApplicationResponse, MeshError> {
        let network = request.network_id;
        let response: ExitNodeApplicationResponse = self
            .controller
            .verified_control_request("/p1/exit/request", request, EXIT_NODE_KIND_REQUEST)
            .await?;
        if response.network_id != network {
            return Err(protocol_error(
                "request response belongs to another network",
            ));
        }
        self.verify_applications(std::slice::from_ref(&response.application), network)?;
        Ok(response)
    }

    pub async fn approve(
        &self,
        network: NetworkId,
        application_id: &str,
        ttl_ms: Option<u64>,
    ) -> Result<ExitNodeApprovalResponse, MeshError> {
        let response: ExitNodeApprovalResponse = self
            .controller
            .verified_control_request(
                "/p1/exit/approve",
                ApproveExitNodeRequest {
                    network_id: network,
                    application_id: application_id.to_owned(),
                    ttl_ms,
                },
                EXIT_NODE_KIND_APPROVE,
            )
            .await?;
        if response.network_id != network || response.application.application_id != application_id {
            return Err(protocol_error(
                "approval response belongs to another application",
            ));
        }
        self.verify_grants(
            std::slice::from_ref(&response_grant_view(&response)),
            network,
        )?;
        Ok(response)
    }

    pub async fn deny(
        &self,
        network: NetworkId,
        application_id: &str,
        reason: &str,
    ) -> Result<ExitNodeAck, MeshError> {
        let response: ExitNodeAck = self
            .controller
            .verified_control_request(
                "/p1/exit/deny",
                DenyExitNodeRequest {
                    network_id: network,
                    application_id: application_id.to_owned(),
                    reason: reason.to_owned(),
                },
                EXIT_NODE_KIND_DENY,
            )
            .await?;
        if response.network_id != network
            || response.application_id.as_deref() != Some(application_id)
        {
            return Err(protocol_error(
                "deny response belongs to another application",
            ));
        }
        Ok(response)
    }

    pub async fn revoke(
        &self,
        network: NetworkId,
        grant_id: &str,
        reason: &str,
    ) -> Result<ExitNodeAck, MeshError> {
        let response: ExitNodeAck = self
            .controller
            .verified_control_request(
                "/p1/exit/revoke",
                RevokeExitNodeRequest {
                    network_id: network,
                    grant_id: grant_id.to_owned(),
                    reason: reason.to_owned(),
                },
                EXIT_NODE_KIND_REVOKE,
            )
            .await?;
        if response.network_id != network || response.grant_id.as_deref() != Some(grant_id) {
            return Err(protocol_error("revoke response belongs to another grant"));
        }
        Ok(response)
    }

    pub async fn renew(
        &self,
        network: NetworkId,
        grant_id: &str,
        grant_generation: u64,
    ) -> Result<ExitNodeRenewalResponse, MeshError> {
        let response: ExitNodeRenewalResponse = self
            .controller
            .verified_control_request(
                "/p1/exit/renew",
                RenewExitNodeRequest {
                    network_id: network,
                    grant_id: grant_id.to_owned(),
                    grant_generation,
                },
                EXIT_NODE_KIND_RENEW,
            )
            .await?;
        if response.network_id != network || response.grant.body.grant_id != grant_id {
            return Err(protocol_error(
                "renewal response belongs to another network or grant",
            ));
        }
        response
            .grant
            .verify(Some(&self.controller_public), EXIT_NODE_GRANT_KIND)
            .map_err(|error| protocol_error(error.to_string()))?;
        if response.grant.body.grant_generation < grant_generation {
            return Err(protocol_error(
                "renewal response did not advance the grant generation",
            ));
        }
        Ok(response)
    }

    pub async fn status(&self, network: NetworkId) -> Result<ExitNodeStatusResponse, MeshError> {
        let response: ExitNodeStatusResponse = self
            .controller
            .verified_control_request(
                "/p1/exit/status",
                ExitNodeStatusRequest {
                    network_id: network,
                },
                EXIT_NODE_KIND_STATUS,
            )
            .await?;
        if response.network_id != network {
            return Err(protocol_error("status response belongs to another network"));
        }
        self.verify_views(&response.nodes)?;
        self.verify_applications(&response.applications, network)?;
        self.verify_grants(&response.grants, network)?;
        Ok(response)
    }

    fn verify_views(&self, nodes: &[ExitNodeAdvertisementView]) -> Result<(), MeshError> {
        for node in nodes {
            // Expired advertisements remain visible as `expired`; they are
            // still signature-checked, but their age is a fact rather than a
            // reason to reject the whole status response.
            node.advertisement
                .verify_signature()
                .map_err(|error| protocol_error(error.to_string()))?;
            if node.advertisement.body.network_id != node.network_id
                || node.advertisement.body.device_id != node.provider_device_id
                || egress_id(node.network_id, node.provider_device_id) != node.egress_id
            {
                return Err(protocol_error("exit-node view identity is inconsistent"));
            }
            if let Some(revocation) = &node.revocation {
                self.verify_egress_revocation(revocation, node.network_id)?;
            }
        }
        Ok(())
    }

    fn verify_applications(
        &self,
        applications: &[ExitNodeApplicationView],
        network: NetworkId,
    ) -> Result<(), MeshError> {
        for application in applications {
            if application.network_id != network {
                return Err(protocol_error(
                    "exit-node application belongs to another network",
                ));
            }
        }
        Ok(())
    }

    fn verify_grants(
        &self,
        grants: &[ExitNodeGrantView],
        network: NetworkId,
    ) -> Result<(), MeshError> {
        for view in grants {
            if view.network_id != network || view.grant_id != view.grant.body.grant_id {
                return Err(protocol_error(
                    "exit-node grant view identity is inconsistent",
                ));
            }
            view.grant
                .verify_signature_only(Some(&self.controller_public), EXIT_NODE_GRANT_KIND)
                .map_err(|error| protocol_error(error.to_string()))?;
            let body = &view.grant.body;
            if body.network_id != network
                || body.exit_node_device_id != view.provider_device_id
                || body.grantee_device_id != view.consumer_device_id
                || body.generation != view.generation
                || body.grant_generation != view.grant_generation
            {
                return Err(protocol_error(
                    "exit-node grant view belongs to another identity",
                ));
            }
            if let Some(revocation) = &view.revocation {
                revocation
                    .verify_persistent(
                        Some(&self.controller_public),
                        EXIT_NODE_GRANT_REVOCATION_KIND,
                    )
                    .map_err(|error| protocol_error(error.to_string()))?;
                if revocation.body.grant_id != view.grant_id {
                    return Err(protocol_error("grant revocation does not match the grant"));
                }
            }
        }
        Ok(())
    }

    fn verify_egress_revocation(
        &self,
        revocation: &SignedByController<ExitNodeRevocationBody>,
        network: NetworkId,
    ) -> Result<(), MeshError> {
        revocation
            .verify_persistent(Some(&self.controller_public), EXIT_NODE_REVOCATION_KIND)
            .map_err(|error| protocol_error(error.to_string()))?;
        if revocation.body.network_id != network {
            return Err(protocol_error(
                "exit-node revocation belongs to another network",
            ));
        }
        Ok(())
    }
}

fn response_grant_view(response: &ExitNodeApprovalResponse) -> ExitNodeGrantView {
    let body = &response.grant.body;
    ExitNodeGrantView {
        grant_id: body.grant_id.clone(),
        application_id: body.application_id.clone(),
        network_id: body.network_id,
        egress_id: egress_id(body.network_id, body.exit_node_device_id),
        provider_device_id: body.exit_node_device_id,
        consumer_device_id: body.grantee_device_id,
        generation: body.generation,
        grant_generation: body.grant_generation,
        issued_at_ms: response.grant.issued_at_ms,
        expires_at_ms: response.grant.expires_at_ms,
        status: ExitGrantStatus::Active,
        revoked_at_ms: None,
        reason: None,
        grant: response.grant.clone(),
        revocation: None,
    }
}

fn protocol_error(detail: impl Into<String>) -> MeshError {
    MeshError::with_context(ErrorCode::ControllerRejected, detail.into())
}

/// Validate an overlay consumer address before requesting a grant. The
/// controller repeats this check; both sides must reject out-of-range input.
pub fn valid_consumer_addresses(
    ipv4: Option<Ipv4Addr>,
    ipv6: Option<Ipv6Addr>,
) -> Result<(), MeshError> {
    if ipv4.is_none() && ipv6.is_none() {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "an exit-node application needs at least one consumer overlay address",
        ));
    }
    if let Some(address) = ipv4 {
        let octets = address.octets();
        if octets[0] != 10 || octets[1] != 213 || octets[2] != 77 || octets[3] < 2 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "consumer IPv4 is outside the MeshVia development overlay",
            ));
        }
    }
    if let Some(address) = ipv6 {
        let segments = address.segments();
        if segments[0] != 0xfd7d || segments[1] != 0x0213 || segments[2] != 0x0077 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "consumer IPv6 is outside the MeshVia development overlay",
            ));
        }
    }
    Ok(())
}

/// Inputs for a provider advertisement. Keeping these together prevents a
/// call site from accidentally swapping the validation-relevant values.
#[derive(Debug, Clone)]
pub struct AdvertisementSpec {
    pub display_name: String,
    pub capabilities: ExitNodeCapabilities,
    pub route_scope: RouteScope,
    pub dns_servers: Vec<IpAddr>,
    pub mtu: u16,
    pub generation: u64,
    pub ttl_ms: u64,
}

/// Build a provider advertisement. The provider must set `data_plane_ready`
/// only after its own system forwarding path is genuinely available.
pub fn build_advertisement(
    network: NetworkId,
    identity: &meshvia_connect::identity::DeviceIdentity,
    spec: AdvertisementSpec,
) -> Result<SignedExitNodeAdvertisement, MeshError> {
    let now = now_ms();
    let ttl_ms = spec
        .ttl_ms
        .clamp(1_000, crate::exit_node::MAX_ADVERT_TTL_MS);
    let body = ExitNodeAdvertisementBody {
        version: crate::exit_node::EXIT_NODE_ADVERT_VERSION,
        network_id: network,
        device_id: identity.device_id(),
        generation: spec.generation,
        issued_at_ms: now,
        expires_at_ms: now + ttl_ms,
        display_name: spec.display_name,
        capabilities: spec.capabilities,
        route_scope: spec.route_scope,
        dns_servers: spec.dns_servers,
        mtu: spec.mtu,
    };
    SignedExitNodeAdvertisement::sign_with_identity(body, identity).map_err(|error| {
        MeshError::with_context(ErrorCode::InvalidConfiguration, error.to_string())
    })
}
