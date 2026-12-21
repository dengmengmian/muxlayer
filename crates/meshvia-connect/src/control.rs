//! Controller (CTRL/1) P1 wire types and HTTP client.
//!
//! Every mutating request is a `SignedRequest` by the device's Ed25519 key.
//! The controller verifies the signature, membership and replay window. All
//! responses are typed JSON; errors are `MeshError` JSON with an HTTP status.

use base64::Engine;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

use meshvia_types::{ErrorCode, MeshError, NetworkId};

use crate::candidates::Candidate;
use crate::control_plane::ControlPlaneNetworkPolicy;
use crate::identity::{DeviceId, DeviceIdentity, DeviceRecord};
use crate::wire::{
    random_token_hex, SessionId, SignedByController, SignedRequest, P1_WIRE_VERSION,
};

pub const CONTROLLER_PROTOCOL: &str = "CTRL/1-P1";
pub const INVITE_TTL_MS: u64 = 10 * 60 * 1000;
pub const OFFER_TTL_MS: u64 = 60 * 1000;
pub const RELAY_TICKET_TTL_MS: u64 = 2 * 60 * 1000;
/// Shortest ticket lifetime accepted from an operator/test override. The
/// production default stays at two minutes; a shorter value exercises the
/// renewal state machine without weakening any authorization check.
pub const MIN_RELAY_TICKET_TTL_MS: u64 = 5_000;
pub const MAX_CONTROL_BODY: usize = 64 * 1024;
/// Default upper bound on controller-issued membership authorization. A device
/// that cannot renew this lease fails closed instead of keeping an old grant
/// forever.
pub const AUTHORIZATION_LEASE_MS: u64 = 30_000;
pub const MIN_AUTHORIZATION_LEASE_MS: u64 = 5_000;
pub const MAX_AUTHORIZATION_LEASE_MS: u64 = 5 * 60 * 1000;
pub const EVENT_LONG_POLL_MS: u64 = 15_000;
pub const RESPONSE_TTL_MS: u64 = 120_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ControllerInfo {
    pub protocol: String,
    pub controller_public: String,
    pub version: String,
    /// 0 means the controller predates the exit-node control plane. A new
    /// client must not call exit endpoints against such a controller.
    #[serde(default)]
    pub exit_node_api: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetworkInfo {
    pub network_id: NetworkId,
    pub name: String,
    pub role: String,
    pub epoch: u64,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemberInfo {
    pub device: DeviceRecord,
    pub role: String,
    pub joined_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreateNetworkRequest {
    pub name: String,
    pub device: DeviceRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreateNetworkResponse {
    pub network: NetworkInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InviteRequest {
    pub network_id: NetworkId,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InviteResponse {
    pub network_id: NetworkId,
    pub invite_code: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InviteCode {
    pub version: u16,
    pub network_id: NetworkId,
    pub invite_id: String,
    pub token: String,
    pub expires_at_ms: u64,
}

impl InviteCode {
    pub fn encode(&self) -> Result<String, MeshError> {
        let bytes = serde_json::to_vec(self)
            .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))?;
        if bytes.len() > 2048 {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
    }

    pub fn decode(value: &str) -> Result<Self, MeshError> {
        if value.len() > 4096 {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(value.trim())
            .map_err(|_| {
                MeshError::with_context(
                    ErrorCode::PairingInviteInvalid,
                    "invite code is not valid base64",
                )
            })?;
        let code: Self = serde_json::from_slice(&bytes).map_err(|_| {
            MeshError::with_context(
                ErrorCode::PairingInviteInvalid,
                "invite code is not valid JSON",
            )
        })?;
        if code.version != P1_WIRE_VERSION {
            return Err(MeshError::new(ErrorCode::ProtocolVersionMismatch));
        }
        Ok(code)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JoinRequest {
    pub invite_code: String,
    pub device: DeviceRecord,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JoinResponse {
    pub network_id: NetworkId,
    pub pending_id: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JoinStatusRequest {
    pub network_id: NetworkId,
    pub pending_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JoinStatusResponse {
    pub network_id: NetworkId,
    pub pending_id: String,
    pub status: String,
    pub network: Option<NetworkInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApproveJoinRequest {
    pub network_id: NetworkId,
    pub pending_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApproveJoinResponse {
    pub network_id: NetworkId,
    pub member: MemberInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RejectJoinResponse {
    pub network_id: NetworkId,
    pub pending_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RejectJoinRequest {
    pub network_id: NetworkId,
    pub pending_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingJoinsRequest {
    pub network_id: NetworkId,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingJoinInfo {
    pub pending_id: String,
    pub device: DeviceRecord,
    pub display_name: String,
    pub requested_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingJoinsResponse {
    pub network_id: NetworkId,
    pub pending: Vec<PendingJoinInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MembersRequest {
    pub network_id: NetworkId,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MembersResponse {
    pub network: NetworkInfo,
    pub members: Vec<MemberInfo>,
    pub revoked: Vec<DeviceId>,
    pub server_time_ms: u64,
    pub lease_ttl_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetworkEventsRequest {
    pub network_id: NetworkId,
    pub after_epoch: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevokeRequest {
    pub network_id: NetworkId,
    pub device_id: DeviceId,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RevokeResponse {
    pub network_id: NetworkId,
    pub revoked: DeviceId,
    pub epoch: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelayRevocationNotice {
    pub version: u16,
    pub network_id: NetworkId,
    pub device_id: DeviceId,
    pub epoch: u64,
    pub issued_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateDeviceRequest {
    pub network_id: NetworkId,
    pub device: DeviceRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateDeviceResponse {
    pub network: NetworkInfo,
    pub member: MemberInfo,
}

/// Services that can be granted through the fixed-device-code share flow.
/// The wire enum is intentionally separate from the desktop's local policy
/// type so the Controller does not depend on desktop configuration.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ShareService {
    Terminal,
    Files,
    Desktop,
    Exit,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SharePurpose {
    /// Isolated two-device network: the owner explicitly approves each
    /// requester and grants selected services.
    #[default]
    Shared,
    /// One-time personal pairing: the requester joins the owner's existing
    /// personal group after the owner's short-lived intent auto-approves it.
    Personal,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SetShareCodeRequest {
    pub device: DeviceRecord,
    /// SHA-256 of the normalized code. The Controller never stores the code.
    pub code_hash: String,
    pub purpose: SharePurpose,
    /// Required for `Personal`: the owner's existing personal network.
    pub network_id: Option<NetworkId>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SetShareCodeResponse {
    pub owner_device_id: DeviceId,
    pub purpose: SharePurpose,
    pub configured: bool,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClearShareCodeRequest {
    pub device: DeviceRecord,
    #[serde(default)]
    pub purpose: Option<SharePurpose>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClearShareCodeResponse {
    pub owner_device_id: DeviceId,
    pub configured: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShareRequestBody {
    pub device: DeviceRecord,
    pub display_name: String,
    pub code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShareRequestResponse {
    pub request_id: String,
    pub owner_device_id: DeviceId,
    pub owner_name: String,
    pub requester_device_id: DeviceId,
    pub purpose: SharePurpose,
    pub status: String,
    pub requested_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShareStatusRequest {
    pub device: DeviceRecord,
    pub request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShareStatusResponse {
    pub request_id: String,
    pub status: String,
    pub purpose: SharePurpose,
    pub owner_device_id: DeviceId,
    pub owner_name: String,
    pub requester_device_id: DeviceId,
    pub requested_at_ms: u64,
    pub decided_at_ms: Option<u64>,
    pub network: Option<NetworkInfo>,
    pub owner: Option<MemberInfo>,
    pub services: Vec<ShareService>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingShareRequestsRequest {
    pub device: DeviceRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingShareRequestInfo {
    pub request_id: String,
    pub requester_device_id: DeviceId,
    pub display_name: String,
    pub purpose: SharePurpose,
    pub requested_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingShareRequestsResponse {
    pub requests: Vec<PendingShareRequestInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApproveShareRequest {
    pub device: DeviceRecord,
    pub request_id: String,
    pub services: Vec<ShareService>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApproveShareResponse {
    pub request: ShareStatusResponse,
    pub network: NetworkInfo,
    pub owner: MemberInfo,
    pub requester: MemberInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RejectShareRequest {
    pub device: DeviceRecord,
    pub request_id: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RejectShareResponse {
    pub request_id: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublishCandidatesRequest {
    pub network_id: NetworkId,
    pub candidates: Vec<Candidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CandidateQueryRequest {
    pub network_id: NetworkId,
    pub peer_id: DeviceId,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CandidateQueryResponse {
    pub network_id: NetworkId,
    pub requester: DeviceId,
    pub peer_id: DeviceId,
    pub candidates: Vec<Candidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectOfferRequest {
    pub network_id: NetworkId,
    pub peer_id: DeviceId,
    pub candidates: Vec<Candidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectOfferResponse {
    pub network_id: NetworkId,
    pub peer_id: DeviceId,
    pub session_id: SessionId,
    pub token: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingOffersRequest {
    pub network_id: NetworkId,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingOffer {
    pub session_id: SessionId,
    pub token: String,
    pub initiator: DeviceId,
    pub initiator_name: String,
    pub candidates: Vec<Candidate>,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingOffersResponse {
    pub network_id: NetworkId,
    pub offers: Vec<PendingOffer>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AcceptOfferRequest {
    pub network_id: NetworkId,
    pub session_id: SessionId,
    pub candidates: Vec<Candidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AcceptOfferResponse {
    pub network_id: NetworkId,
    pub session_id: SessionId,
    pub accepted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OfferStatusRequest {
    pub network_id: NetworkId,
    pub session_id: SessionId,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OfferStatusResponse {
    pub network_id: NetworkId,
    pub session_id: SessionId,
    pub accepted: bool,
    pub peer_candidates: Vec<Candidate>,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelayTicketRequest {
    pub network_id: NetworkId,
    pub session_id: SessionId,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelayTicketBody {
    pub version: u16,
    pub network_id: NetworkId,
    pub session_id: SessionId,
    pub relay_token: String,
    pub relay_endpoint: String,
    /// Optional WSS fallback advertised by the controller. It is a transport
    /// endpoint only: the ticket, relay token and device signature still
    /// authenticate the session at the relay. Older tickets without this field
    /// remain valid and simply have no WSS fallback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_wss_url: Option<String>,
    pub device_id: DeviceId,
    pub device_public: String,
    pub slot: u8,
    pub expires_at_ms: u64,
    /// Monotonic authorization generation for this relay session. The relay
    /// token stays stable for the session lifetime; a renewal advances the
    /// generation and expiry. Tickets issued before this field existed decode
    /// as generation 0 and remain usable only until their own expiry.
    #[serde(default)]
    pub ticket_generation: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelayTicketResponse {
    pub ticket: SignedByController<RelayTicketBody>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AckResponse {
    pub network_id: NetworkId,
}

#[derive(Clone)]
pub struct ControllerClient {
    base: String,
    http: reqwest::Client,
    identity: Arc<DeviceIdentity>,
    pinned_controller: Option<[u8; 32]>,
    network_policy: ControlPlaneNetworkPolicy,
}

impl ControllerClient {
    /// Build a controller client with the default control-plane policy:
    /// direct egress, ignoring unrelated proxy environment variables.
    pub fn new(
        base: impl Into<String>,
        identity: Arc<DeviceIdentity>,
        pinned_controller: Option<[u8; 32]>,
    ) -> Result<Self, MeshError> {
        Self::with_network_policy(
            base,
            identity,
            pinned_controller,
            ControlPlaneNetworkPolicy::Direct,
        )
    }

    /// Build a controller client with an explicit egress policy. Every
    /// controller request on this client uses the same policy, so membership,
    /// leases and relay tickets cannot disagree about their network path.
    pub fn with_network_policy(
        base: impl Into<String>,
        identity: Arc<DeviceIdentity>,
        pinned_controller: Option<[u8; 32]>,
        network_policy: ControlPlaneNetworkPolicy,
    ) -> Result<Self, MeshError> {
        Self::with_network_policy_and_resolver(
            base,
            identity,
            pinned_controller,
            network_policy,
            None,
        )
    }

    pub fn with_network_policy_and_resolver(
        base: impl Into<String>,
        identity: Arc<DeviceIdentity>,
        pinned_controller: Option<[u8; 32]>,
        network_policy: ControlPlaneNetworkPolicy,
        resolver: Option<Arc<crate::endpoint_resolver::EndpointResolver>>,
    ) -> Result<Self, MeshError> {
        let base = base.into();
        let base = base.trim_end_matches('/').to_owned();
        if base.is_empty() || (!base.starts_with("http://") && !base.starts_with("https://")) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "controller URL must start with http:// or https://",
            ));
        }
        let http = network_policy.build_client_with_resolver(Duration::from_secs(10), resolver)?;
        Ok(Self {
            base,
            http,
            identity,
            pinned_controller,
            network_policy,
        })
    }

    pub fn network_policy(&self) -> &ControlPlaneNetworkPolicy {
        &self.network_policy
    }

    pub fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }

    pub async fn controller_info(&self) -> Result<ControllerInfo, MeshError> {
        let response = self
            .http
            .get(format!("{}/p1/controller", self.base))
            .send()
            .await
            .map_err(controller_http_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(self.response_error(response).await);
        }
        response.json().await.map_err(|error| {
            MeshError::with_context(ErrorCode::ControllerRejected, error.to_string())
        })
    }

    pub async fn verify_controller_public(&self) -> Result<[u8; 32], MeshError> {
        let info = self.controller_info().await?;
        let public: [u8; 32] = hex::decode(&info.controller_public)
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
        if let Some(pinned) = self.pinned_controller {
            if pinned != public {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidSignature,
                    "controller public key does not match the pinned key",
                ));
            }
        }
        Ok(public)
    }

    async fn post_signed<T: Serialize, R: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: T,
    ) -> Result<R, MeshError> {
        let request = SignedRequest::sign(body, &self.identity)?;
        let response = self
            .http
            .post(format!("{}{}", self.base, path))
            .header("x-meshvia-p1", "1")
            .json(&request)
            .send()
            .await
            .map_err(controller_http_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(self.response_error(response).await);
        }
        response.json().await.map_err(|error| {
            MeshError::with_context(ErrorCode::ControllerRejected, error.to_string())
        })
    }

    async fn response_error(&self, response: reqwest::Response) -> MeshError {
        let status = response.status();
        let bytes = response.bytes().await.unwrap_or_default();
        if let Ok(error) = serde_json::from_slice::<MeshError>(&bytes) {
            return error;
        }
        MeshError::with_context(
            ErrorCode::ControllerRejected,
            format!("controller returned HTTP {status}"),
        )
    }

    async fn post_verified<T: Serialize, R: Serialize + DeserializeOwned>(
        &self,
        path: &str,
        body: T,
        kind: &str,
    ) -> Result<R, MeshError> {
        let signed: SignedByController<R> = self.post_signed(path, body).await?;
        signed.verify(self.pinned_controller.as_ref(), kind)?;
        Ok(signed.body)
    }

    /// Send one device-signed control request to a fixed controller endpoint.
    /// The caller owns the endpoint semantics and must verify the response.
    /// This is used by the exit-node control adapter without moving its wire
    /// types into this crate.
    pub async fn signed_control_request<T: Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        body: T,
    ) -> Result<R, MeshError> {
        self.post_signed(path, body).await
    }

    /// Send one signed control request and verify the controller's signed
    /// response with the client's pinned key and the expected response kind.
    pub async fn verified_control_request<T: Serialize, R: Serialize + DeserializeOwned>(
        &self,
        path: &str,
        body: T,
        kind: &str,
    ) -> Result<R, MeshError> {
        self.post_verified(path, body, kind).await
    }

    async fn post_signed_with_timeout<T: Serialize, R: DeserializeOwned>(
        &self,
        path: &str,
        body: T,
        timeout: Duration,
    ) -> Result<R, MeshError> {
        let request = SignedRequest::sign(body, &self.identity)?;
        let response = self
            .http
            .post(format!("{}{}", self.base, path))
            .header("x-meshvia-p1", "1")
            .timeout(timeout)
            .json(&request)
            .send()
            .await
            .map_err(controller_http_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(self.response_error(response).await);
        }
        response.json().await.map_err(|error| {
            MeshError::with_context(ErrorCode::ControllerRejected, error.to_string())
        })
    }

    pub async fn create_network(
        &self,
        name: impl Into<String>,
        device: DeviceRecord,
    ) -> Result<CreateNetworkResponse, MeshError> {
        self.post_verified(
            "/p1/network/create",
            CreateNetworkRequest {
                name: name.into(),
                device,
            },
            crate::wire::CONTROLLER_KIND_CREATE,
        )
        .await
    }

    pub async fn create_invite(&self, network_id: NetworkId) -> Result<InviteResponse, MeshError> {
        let response: InviteResponse = self
            .post_verified(
                "/p1/invite/create",
                InviteRequest { network_id },
                crate::wire::CONTROLLER_KIND_INVITE,
            )
            .await?;
        if response.network_id != network_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "invite response is for another network",
            ));
        }
        Ok(response)
    }

    pub async fn join(&self, request: JoinRequest) -> Result<JoinResponse, MeshError> {
        self.post_verified(
            "/p1/join/request",
            request,
            crate::wire::CONTROLLER_KIND_JOIN,
        )
        .await
    }

    pub async fn join_status(
        &self,
        network_id: NetworkId,
        pending_id: String,
    ) -> Result<JoinStatusResponse, MeshError> {
        let response: JoinStatusResponse = self
            .post_verified(
                "/p1/join/status",
                JoinStatusRequest {
                    network_id,
                    pending_id: pending_id.clone(),
                },
                crate::wire::CONTROLLER_KIND_JOIN_STATUS,
            )
            .await?;
        if response.network_id != network_id || response.pending_id != pending_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "join status response does not match the request",
            ));
        }
        Ok(response)
    }

    pub async fn pending_joins(
        &self,
        network_id: NetworkId,
    ) -> Result<PendingJoinsResponse, MeshError> {
        let response: PendingJoinsResponse = self
            .post_verified(
                "/p1/join/pending",
                PendingJoinsRequest { network_id },
                crate::wire::CONTROLLER_KIND_PENDING_JOINS,
            )
            .await?;
        if response.network_id != network_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "pending-joins response is for another network",
            ));
        }
        Ok(response)
    }

    pub async fn approve_join(
        &self,
        network_id: NetworkId,
        pending_id: String,
    ) -> Result<ApproveJoinResponse, MeshError> {
        let response: ApproveJoinResponse = self
            .post_verified(
                "/p1/join/approve",
                ApproveJoinRequest {
                    network_id,
                    pending_id,
                },
                crate::wire::CONTROLLER_KIND_APPROVE,
            )
            .await?;
        if response.network_id != network_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "approve response is for another network",
            ));
        }
        Ok(response)
    }

    pub async fn reject_join(
        &self,
        network_id: NetworkId,
        pending_id: String,
    ) -> Result<(), MeshError> {
        let response: RejectJoinResponse = self
            .post_verified(
                "/p1/join/reject",
                RejectJoinRequest {
                    network_id,
                    pending_id: pending_id.clone(),
                },
                crate::wire::CONTROLLER_KIND_REJECT,
            )
            .await?;
        if response.network_id != network_id || response.pending_id != pending_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "reject response does not match the request",
            ));
        }
        Ok(())
    }

    pub async fn members(&self, network_id: NetworkId) -> Result<MembersResponse, MeshError> {
        let response: MembersResponse = self
            .post_verified(
                "/p1/network/members",
                MembersRequest { network_id },
                crate::wire::CONTROLLER_KIND_MEMBERS,
            )
            .await?;
        if response.network.network_id != network_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "members response is for another network",
            ));
        }
        Ok(response)
    }

    /// Long-poll the controller's signed membership event stream. The server
    /// returns immediately on a membership change and otherwise returns the
    /// current snapshot at the wait deadline, which also renews the lease.
    pub async fn events(
        &self,
        network_id: NetworkId,
        after_epoch: u64,
    ) -> Result<MembersResponse, MeshError> {
        let signed: SignedByController<MembersResponse> = self
            .post_signed_with_timeout(
                "/p1/network/events",
                NetworkEventsRequest {
                    network_id,
                    after_epoch,
                },
                Duration::from_millis(EVENT_LONG_POLL_MS + 10_000),
            )
            .await?;
        signed.verify(
            self.pinned_controller.as_ref(),
            crate::wire::CONTROLLER_KIND_EVENTS,
        )?;
        if signed.body.network.network_id != network_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "event response is for another network",
            ));
        }
        Ok(signed.body)
    }

    pub async fn update_device(
        &self,
        network_id: NetworkId,
        device: DeviceRecord,
    ) -> Result<UpdateDeviceResponse, MeshError> {
        let response: UpdateDeviceResponse = self
            .post_verified(
                "/p1/device/update",
                UpdateDeviceRequest { network_id, device },
                crate::wire::CONTROLLER_KIND_UPDATE_DEVICE,
            )
            .await?;
        if response.network.network_id != network_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "device-update response is for another network",
            ));
        }
        Ok(response)
    }

    pub async fn set_share_code(
        &self,
        device: DeviceRecord,
        code_hash: String,
        purpose: SharePurpose,
        network_id: Option<NetworkId>,
    ) -> Result<SetShareCodeResponse, MeshError> {
        self.post_verified(
            "/p1/share/code/set",
            SetShareCodeRequest {
                device,
                code_hash,
                purpose,
                network_id,
            },
            crate::wire::CONTROLLER_KIND_SHARE_CODE_SET,
        )
        .await
    }

    pub async fn clear_share_code(
        &self,
        device: DeviceRecord,
        purpose: Option<SharePurpose>,
    ) -> Result<ClearShareCodeResponse, MeshError> {
        self.post_verified(
            "/p1/share/code/clear",
            ClearShareCodeRequest { device, purpose },
            crate::wire::CONTROLLER_KIND_SHARE_CODE_CLEAR,
        )
        .await
    }

    pub async fn share_request(
        &self,
        device: DeviceRecord,
        display_name: String,
        code: String,
    ) -> Result<ShareRequestResponse, MeshError> {
        self.post_verified(
            "/p1/share/request",
            ShareRequestBody {
                device,
                display_name,
                code,
            },
            crate::wire::CONTROLLER_KIND_SHARE_REQUEST,
        )
        .await
    }

    pub async fn share_status(
        &self,
        device: DeviceRecord,
        request_id: String,
    ) -> Result<ShareStatusResponse, MeshError> {
        self.post_verified(
            "/p1/share/status",
            ShareStatusRequest { device, request_id },
            crate::wire::CONTROLLER_KIND_SHARE_STATUS,
        )
        .await
    }

    pub async fn pending_share_requests(
        &self,
        device: DeviceRecord,
    ) -> Result<PendingShareRequestsResponse, MeshError> {
        self.post_verified(
            "/p1/share/pending",
            PendingShareRequestsRequest { device },
            crate::wire::CONTROLLER_KIND_SHARE_PENDING,
        )
        .await
    }

    pub async fn approve_share(
        &self,
        device: DeviceRecord,
        request_id: String,
        services: Vec<ShareService>,
    ) -> Result<ApproveShareResponse, MeshError> {
        self.post_verified(
            "/p1/share/approve",
            ApproveShareRequest {
                device,
                request_id,
                services,
            },
            crate::wire::CONTROLLER_KIND_SHARE_APPROVE,
        )
        .await
    }

    pub async fn reject_share(
        &self,
        device: DeviceRecord,
        request_id: String,
        reason: Option<String>,
    ) -> Result<RejectShareResponse, MeshError> {
        self.post_verified(
            "/p1/share/reject",
            RejectShareRequest {
                device,
                request_id,
                reason,
            },
            crate::wire::CONTROLLER_KIND_SHARE_REJECT,
        )
        .await
    }

    pub async fn revoke(
        &self,
        network_id: NetworkId,
        device_id: DeviceId,
    ) -> Result<RevokeResponse, MeshError> {
        let response: RevokeResponse = self
            .post_verified(
                "/p1/network/revoke",
                RevokeRequest {
                    network_id,
                    device_id,
                },
                crate::wire::CONTROLLER_KIND_REVOKE,
            )
            .await?;
        if response.network_id != network_id || response.revoked != device_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "revoke response does not match the request",
            ));
        }
        Ok(response)
    }

    pub async fn publish_candidates(
        &self,
        network_id: NetworkId,
        candidates: Vec<Candidate>,
    ) -> Result<(), MeshError> {
        let response: AckResponse = self
            .post_verified(
                "/p1/candidates/publish",
                PublishCandidatesRequest {
                    network_id,
                    candidates,
                },
                crate::wire::CONTROLLER_KIND_PUBLISH_CANDIDATES,
            )
            .await?;
        if response.network_id != network_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "candidate response is for another network",
            ));
        }
        Ok(())
    }

    pub async fn candidates(
        &self,
        network_id: NetworkId,
        peer_id: DeviceId,
    ) -> Result<CandidateQueryResponse, MeshError> {
        let response: CandidateQueryResponse = self
            .post_verified(
                "/p1/candidates/get",
                CandidateQueryRequest {
                    network_id,
                    peer_id,
                },
                crate::wire::CONTROLLER_KIND_CANDIDATES,
            )
            .await?;
        if response.network_id != network_id
            || response.peer_id != peer_id
            || response.requester != self.identity.device_id()
        {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "candidate response does not match the request",
            ));
        }
        Ok(response)
    }

    pub async fn offer_connection(
        &self,
        network_id: NetworkId,
        peer_id: DeviceId,
        candidates: Vec<Candidate>,
    ) -> Result<ConnectOfferResponse, MeshError> {
        let response: ConnectOfferResponse = self
            .post_verified(
                "/p1/connect/offer",
                ConnectOfferRequest {
                    network_id,
                    peer_id,
                    candidates,
                },
                crate::wire::CONTROLLER_KIND_OFFER,
            )
            .await?;
        if response.network_id != network_id || response.peer_id != peer_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "offer response does not match the request",
            ));
        }
        Ok(response)
    }

    pub async fn pending_offers(
        &self,
        network_id: NetworkId,
    ) -> Result<PendingOffersResponse, MeshError> {
        let response: PendingOffersResponse = self
            .post_verified(
                "/p1/connect/pending",
                PendingOffersRequest { network_id },
                crate::wire::CONTROLLER_KIND_PENDING_OFFERS,
            )
            .await?;
        if response.network_id != network_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "pending-offers response is for another network",
            ));
        }
        Ok(response)
    }

    pub async fn accept_offer(
        &self,
        network_id: NetworkId,
        session_id: SessionId,
        candidates: Vec<Candidate>,
    ) -> Result<AcceptOfferResponse, MeshError> {
        let response: AcceptOfferResponse = self
            .post_verified(
                "/p1/connect/accept",
                AcceptOfferRequest {
                    network_id,
                    session_id,
                    candidates,
                },
                crate::wire::CONTROLLER_KIND_ACCEPT_OFFER,
            )
            .await?;
        if response.network_id != network_id || response.session_id != session_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "accept-offer response does not match the request",
            ));
        }
        Ok(response)
    }

    pub async fn offer_status(
        &self,
        network_id: NetworkId,
        session_id: SessionId,
    ) -> Result<OfferStatusResponse, MeshError> {
        let response: OfferStatusResponse = self
            .post_verified(
                "/p1/connect/status",
                OfferStatusRequest {
                    network_id,
                    session_id,
                },
                crate::wire::CONTROLLER_KIND_OFFER_STATUS,
            )
            .await?;
        if response.network_id != network_id || response.session_id != session_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "offer-status response does not match the request",
            ));
        }
        Ok(response)
    }

    pub async fn relay_ticket(
        &self,
        network_id: NetworkId,
        session_id: SessionId,
    ) -> Result<RelayTicketResponse, MeshError> {
        let response: RelayTicketResponse = self
            .post_signed(
                "/p1/relay/ticket",
                RelayTicketRequest {
                    network_id,
                    session_id,
                },
            )
            .await?;
        response.ticket.verify(
            self.pinned_controller.as_ref(),
            crate::wire::CONTROLLER_KIND_RELAY_TICKET,
        )?;
        if response.ticket.body.network_id != network_id
            || response.ticket.body.session_id != session_id
            || response.ticket.body.device_id != self.identity.device_id()
        {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "relay ticket does not match the request",
            ));
        }
        Ok(response)
    }
}

/// Asynchronous source of renewed relay tickets and peer candidates.
///
/// A live connection owns the relay authorization lifecycle but must not own a
/// controller HTTP client: the CLI, tests and future hosts all provide their
/// own source. The traits keep the session free of a second identity or trust
/// root; implementations delegate to the same pinned `ControllerClient`.
pub type RelayTicketFuture<'a> = std::pin::Pin<
    Box<
        dyn std::future::Future<Output = Result<SignedByController<RelayTicketBody>, MeshError>>
            + Send
            + 'a,
    >,
>;

pub trait RelayTicketSource: Send + Sync {
    fn fetch(&self, network_id: NetworkId, session_id: SessionId) -> RelayTicketFuture<'_>;
}

pub type PeerCandidateFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Vec<Candidate>, MeshError>> + Send + 'a>,
>;

pub trait PeerCandidateSource: Send + Sync {
    fn fetch(&self, network_id: NetworkId, peer_id: DeviceId) -> PeerCandidateFuture<'_>;
}

pub type PublishCandidatesFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), MeshError>> + Send + 'a>>;

/// Publishes this device's current underlay candidates to the controller. A
/// live session refreshes them before their TTL expires so a peer that changes
/// networks can still discover the new path.
pub trait LocalCandidatePublisher: Send + Sync {
    fn publish(
        &self,
        network_id: NetworkId,
        candidates: Vec<Candidate>,
    ) -> PublishCandidatesFuture<'_>;
}

pub struct ControllerRelayTicketSource {
    client: Arc<ControllerClient>,
}

impl ControllerRelayTicketSource {
    pub fn new(client: Arc<ControllerClient>) -> Self {
        Self { client }
    }
}

impl RelayTicketSource for ControllerRelayTicketSource {
    fn fetch(&self, network_id: NetworkId, session_id: SessionId) -> RelayTicketFuture<'_> {
        Box::pin(async move {
            self.client
                .relay_ticket(network_id, session_id)
                .await
                .map(|response| response.ticket)
        })
    }
}

pub struct ControllerPeerCandidateSource {
    client: Arc<ControllerClient>,
}

impl ControllerPeerCandidateSource {
    pub fn new(client: Arc<ControllerClient>) -> Self {
        Self { client }
    }
}

impl PeerCandidateSource for ControllerPeerCandidateSource {
    fn fetch(&self, network_id: NetworkId, peer_id: DeviceId) -> PeerCandidateFuture<'_> {
        Box::pin(async move {
            self.client
                .candidates(network_id, peer_id)
                .await
                .map(|response| response.candidates)
        })
    }
}

pub struct ControllerCandidatePublisher {
    client: Arc<ControllerClient>,
}

impl ControllerCandidatePublisher {
    pub fn new(client: Arc<ControllerClient>) -> Self {
        Self { client }
    }
}

impl LocalCandidatePublisher for ControllerCandidatePublisher {
    fn publish(
        &self,
        network_id: NetworkId,
        candidates: Vec<Candidate>,
    ) -> PublishCandidatesFuture<'_> {
        Box::pin(async move { self.client.publish_candidates(network_id, candidates).await })
    }
}

fn controller_http_error(error: reqwest::Error) -> MeshError {
    MeshError::with_context(
        ErrorCode::ControllerUnavailable,
        format!("controller request failed: {error}"),
    )
}

pub fn validate_client_candidates(candidates: &[Candidate]) -> Result<(), MeshError> {
    if candidates.len() > crate::candidates::MAX_CANDIDATES {
        return Err(MeshError::new(ErrorCode::FrameTooLarge));
    }
    for candidate in candidates {
        if candidate.kind == crate::candidates::CandidateKind::Relay {
            return Err(MeshError::with_context(
                ErrorCode::CandidateInvalid,
                "clients may not publish relay candidates",
            ));
        }
        candidate.validate()?;
    }
    Ok(())
}

pub fn new_invite_code(
    network_id: NetworkId,
    invite_id: impl Into<String>,
) -> Result<InviteCode, MeshError> {
    Ok(InviteCode {
        version: P1_WIRE_VERSION,
        network_id,
        invite_id: invite_id.into(),
        token: random_token_hex(),
        expires_at_ms: crate::wire::now_ms() + INVITE_TTL_MS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_code_round_trips_and_rejects_garbage() {
        let code = new_invite_code(NetworkId::from_bytes([1; 16]), "invite-1").unwrap();
        let encoded = code.encode().unwrap();
        assert_eq!(InviteCode::decode(&encoded).unwrap(), code);
        assert!(InviteCode::decode("not-base64").is_err());
        assert!(InviteCode::decode("e30").is_err());
    }

    #[test]
    fn client_candidate_validation_rejects_relay_and_invalid() {
        let mut candidate = Candidate::host("127.0.0.1:5000".parse().unwrap(), "lo", 10);
        validate_client_candidates(&[candidate.clone()]).unwrap();
        candidate.kind = crate::candidates::CandidateKind::Relay;
        assert_eq!(
            validate_client_candidates(&[candidate]).unwrap_err().code,
            ErrorCode::CandidateInvalid
        );
    }
    #[tokio::test]
    async fn existing_controller_client_uses_shared_pins_after_takeover() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let resolver = Arc::new(crate::endpoint_resolver::EndpointResolver::default());
        let client = ControllerClient::with_network_policy_and_resolver(
            format!("http://meshvia-pinned.invalid:{port}"),
            Arc::new(DeviceIdentity::generate()),
            None,
            ControlPlaneNetworkPolicy::Direct,
            Some(resolver.clone()),
        )
        .unwrap();
        resolver
            .pin_ipv4(std::collections::BTreeMap::from([(
                "meshvia-pinned.invalid".to_owned(),
                vec!["127.0.0.1".parse().unwrap()],
            )]))
            .unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let count = stream.read(&mut request).await.unwrap();
            let request = std::str::from_utf8(&request[..count]).unwrap();
            assert!(request.starts_with("GET /p1/controller HTTP/1.1"));
            assert!(request.contains(&format!("meshvia-pinned.invalid:{port}")));
            let body = serde_json::json!({"protocol": CONTROLLER_PROTOCOL, "controller_public": hex::encode([7u8; 32]), "version": "isolated-pins", "exit_node_api": 1}).to_string();
            stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        });
        let response = client.controller_info().await;
        server.abort();
        assert_eq!(
            response
                .expect("existing Controller client ignored the pinned endpoint")
                .version,
            "isolated-pins"
        );
    }
}
