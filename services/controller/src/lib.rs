//! MeshVia P1 controller: device registration, pairing approval, membership,
//! candidate signaling, connection offers and controller-signed relay tickets.
//!
//! The controller never sees a device private key or a data-session key. It
//! verifies Ed25519-signed requests, stores public device records, and signs
//! short-lived relay tickets with its own service key. The state file contains
//! public membership plus one-time invite tokens; it is written with 0600.

mod voice;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use ed25519_dalek::SigningKey;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use subtle::ConstantTimeEq;
use tokio::sync::Notify;

use meshvia_connect::candidates::Candidate;
use meshvia_connect::control::*;
use meshvia_connect::identity::{DeviceId, DeviceRecord};
use meshvia_connect::wire::{now_ms, random_token_hex, SignedByController, SignedRequest};
use meshvia_gateway::exit_control as exit;
use meshvia_gateway::exit_node as exit_contract;
use meshvia_types::{ErrorCode, MeshError, NetworkId};

/// v1 stored membership, invites and pending joins. v2 added connection
/// offers and relay grants. v3 adds exit-node advertisements, applications,
/// grants, revocations and a bounded audit trail. v4 adds the fixed-device
/// share code registry and pending share requests.
const STATE_VERSION: u16 = 4;
const MAX_SHARE_REQUESTS: usize = 4096;
const SHARE_REQUEST_RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const REPLAY_WINDOW_MS: u64 = 5 * 60 * 1000;
const RATE_WINDOW_MS: u64 = 60 * 1000;
const RATE_LIMIT: usize = 120;
const MAX_NAME_LEN: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredInvite {
    id: String,
    network_id: NetworkId,
    token: String,
    created_by: DeviceId,
    expires_at_ms: u64,
    used_by: Option<DeviceId>,
    reserved_by: Option<DeviceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredShareCode {
    owner: DeviceRecord,
    code_hash: String,
    #[serde(default)]
    purpose: SharePurpose,
    #[serde(default)]
    network_id: Option<NetworkId>,
    updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredShareRequest {
    id: String,
    owner: DeviceRecord,
    requester: DeviceRecord,
    display_name: String,
    #[serde(default)]
    purpose: SharePurpose,
    status: String,
    requested_at_ms: u64,
    decided_at_ms: Option<u64>,
    network_id: Option<NetworkId>,
    services: Vec<ShareService>,
    reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingJoin {
    id: String,
    network_id: NetworkId,
    device: DeviceRecord,
    display_name: String,
    requested_at_ms: u64,
    invite_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredNetwork {
    network_id: NetworkId,
    name: String,
    epoch: u64,
    created_at_ms: u64,
    members: BTreeMap<String, MemberInfo>,
    revoked: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedState {
    version: u16,
    networks: BTreeMap<String, StoredNetwork>,
    invites: BTreeMap<String, StoredInvite>,
    pending: BTreeMap<String, PendingJoin>,
    /// Short-lived connection offers. They are transport hints plus the
    /// one-time token; they are not membership. v1 files load with an empty
    /// map and simply have no offers to recover.
    #[serde(default)]
    offers: HashMap<String, OfferRecord>,
    /// Accepted-session relay grants, including the stable token, generation
    /// and expiry. Retention after expiry mirrors the in-memory rule: an
    /// expired grant can only be refreshed into a newly signed ticket for a
    /// device that is still an active member.
    #[serde(default)]
    grants: HashMap<String, RelayGrant>,
    #[serde(default)]
    exit_nodes: BTreeMap<String, StoredExitNode>,
    #[serde(default)]
    exit_applications: BTreeMap<String, StoredExitApplication>,
    #[serde(default)]
    exit_grants: BTreeMap<String, StoredExitGrant>,
    #[serde(default)]
    exit_audit: Vec<exit::ExitNodeAuditRecord>,
    /// Fixed share code per owner device. Only the SHA-256 of the code is
    /// stored; the plaintext lives in the owner's local 0600 configuration.
    #[serde(default)]
    share_codes: BTreeMap<String, StoredShareCode>,
    /// Pending/decided "connect to someone else's device" requests. Approval
    /// creates an isolated two-member network, so sharing one Mac never makes
    /// different requesters visible to each other.
    #[serde(default)]
    share_requests: BTreeMap<String, StoredShareRequest>,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            networks: BTreeMap::new(),
            invites: BTreeMap::new(),
            pending: BTreeMap::new(),
            offers: HashMap::new(),
            grants: HashMap::new(),
            exit_nodes: BTreeMap::new(),
            exit_applications: BTreeMap::new(),
            exit_grants: BTreeMap::new(),
            exit_audit: Vec::new(),
            share_codes: BTreeMap::new(),
            share_requests: BTreeMap::new(),
        }
    }
}

#[derive(Default)]
struct SecurityState {
    replay: HashMap<(String, String), u64>,
    rates: HashMap<String, VecDeque<u64>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OfferRecord {
    network_id: NetworkId,
    session_id: meshvia_connect::wire::SessionId,
    initiator: DeviceId,
    responder: DeviceId,
    initiator_name: String,
    token: String,
    initiator_candidates: Vec<Candidate>,
    responder_candidates: Vec<Candidate>,
    accepted: bool,
    expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RelayGrant {
    network_id: NetworkId,
    session_id: meshvia_connect::wire::SessionId,
    token: String,
    generation: u64,
    expires_at_ms: u64,
    initiator: DeviceId,
    responder: DeviceId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredExitNode {
    network_id: NetworkId,
    provider_device_id: DeviceId,
    egress_id: String,
    advertisement: exit_contract::SignedExitNodeAdvertisement,
    received_at_ms: u64,
    withdrawn: bool,
    #[serde(default)]
    revocation: Option<SignedByController<exit_contract::ExitNodeRevocationBody>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredExitApplication {
    application_id: String,
    network_id: NetworkId,
    egress_id: String,
    provider_device_id: DeviceId,
    consumer_device_id: DeviceId,
    status: exit::ExitApplicationStatus,
    requested_at_ms: u64,
    #[serde(default)]
    decided_at_ms: Option<u64>,
    generation: u64,
    #[serde(default)]
    grant_id: Option<String>,
    #[serde(default)]
    consumer_ipv4: Option<std::net::Ipv4Addr>,
    #[serde(default)]
    consumer_ipv6: Option<std::net::Ipv6Addr>,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredExitGrant {
    grant_id: String,
    application_id: String,
    network_id: NetworkId,
    egress_id: String,
    provider_device_id: DeviceId,
    consumer_device_id: DeviceId,
    generation: u64,
    #[serde(default)]
    grant_generation: u64,
    #[serde(default)]
    ttl_ms: u64,
    issued_at_ms: u64,
    expires_at_ms: u64,
    status: exit::ExitGrantStatus,
    #[serde(default)]
    revoked_at_ms: Option<u64>,
    #[serde(default)]
    reason: Option<String>,
    grant: SignedByController<exit_contract::ExitNodeGrantBody>,
    #[serde(default)]
    revocation: Option<SignedByController<exit_contract::ExitNodeGrantRevocationBody>>,
}

/// An expired grant is retained briefly so a controller-side refresh reuses the
/// session's relay token instead of rotating it. The token alone is not an
/// authorization; every registration must also carry a fresh signed ticket.
const GRANT_RETENTION_MS: u64 = 10 * 60 * 1000;

pub struct Controller {
    signing_key: SigningKey,
    controller_public: [u8; 32],
    state_path: PathBuf,
    relay_endpoint: String,
    relay_wss_url: Mutex<Option<String>>,
    state: Mutex<PersistedState>,
    security: Mutex<SecurityState>,
    candidates: Mutex<HashMap<String, (Vec<Candidate>, u64)>>,
    events: Notify,
    lease_ttl_ms: AtomicU64,
    event_wait_ms: AtomicU64,
    /// Relay ticket lifetime. Production default is the protocol TTL (2 min);
    /// an explicit longer value is a controlled test parameter for long soaks
    /// while automatic re-ticketing remains unimplemented.
    relay_ticket_ttl_ms: AtomicU64,
    offer_ttl_ms: AtomicU64,
    exit_grant_ttl_ms: AtomicU64,
    relay_admin: Mutex<Option<String>>,
    voice_rooms: Mutex<voice::VoiceRooms>,
    voice_stun: Option<String>,
}

impl std::fmt::Debug for Controller {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Controller")
            .field("controller_public", &hex::encode(self.controller_public))
            .field("state_path", &self.state_path)
            .field("relay_endpoint", &self.relay_endpoint)
            .field(
                "relay_wss_url",
                &self
                    .relay_wss_url
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            )
            .finish_non_exhaustive()
    }
}

impl Controller {
    pub fn open(
        state_path: impl Into<PathBuf>,
        key_path: impl AsRef<Path>,
        relay_endpoint: impl Into<String>,
    ) -> Result<Arc<Self>, MeshError> {
        let state_path = state_path.into();
        let signing_key = load_or_create_controller_key(key_path.as_ref())?;
        let controller_public = signing_key.verifying_key().to_bytes();
        let mut state: PersistedState = match std::fs::read(&state_path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!(
                        "controller state {} is invalid: {error}",
                        state_path.display()
                    ),
                )
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => PersistedState::default(),
            Err(error) => {
                return Err(MeshError::with_context(
                    ErrorCode::IdentityStoreFailed,
                    format!("reading {} failed: {error}", state_path.display()),
                ));
            }
        };
        if state.version != 1
            && state.version != 2
            && state.version != 3
            && state.version != STATE_VERSION
        {
            return Err(MeshError::with_context(
                ErrorCode::ProtocolVersionMismatch,
                format!("unsupported controller state version {}", state.version),
            ));
        }
        let migrated = state.version < STATE_VERSION;
        // v1 had no durable offers/grants. v2 had no exit-node state. v3 had
        // no share-code registry. All migrate in place: new maps default to
        // empty, and the membership model is unchanged.
        state.version = STATE_VERSION;
        let now = now_ms();
        state.offers.retain(|_, offer| offer.expires_at_ms > now);
        state
            .grants
            .retain(|_, grant| grant.expires_at_ms.saturating_add(GRANT_RETENTION_MS) > now);
        prune_exit_state(&mut state);
        prune_share_state(&mut state);
        let controller = Arc::new(Self {
            signing_key,
            controller_public,
            state_path,
            relay_endpoint: relay_endpoint.into(),
            relay_wss_url: Mutex::new(None),
            state: Mutex::new(state),
            security: Mutex::new(SecurityState::default()),
            candidates: Mutex::new(HashMap::new()),
            events: Notify::new(),
            lease_ttl_ms: AtomicU64::new(meshvia_connect::control::AUTHORIZATION_LEASE_MS),
            event_wait_ms: AtomicU64::new(meshvia_connect::control::EVENT_LONG_POLL_MS),
            relay_ticket_ttl_ms: AtomicU64::new(meshvia_connect::control::RELAY_TICKET_TTL_MS),
            offer_ttl_ms: AtomicU64::new(meshvia_connect::control::OFFER_TTL_MS),
            exit_grant_ttl_ms: AtomicU64::new(exit::DEFAULT_EXIT_GRANT_TTL_MS),
            relay_admin: Mutex::new(None),
            voice_rooms: Mutex::new(voice::VoiceRooms::default()),
            voice_stun: voice::stun_from_env()?,
        });
        if migrated {
            let state = controller
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            controller.save(&state)?;
        }
        Ok(controller)
    }

    pub fn controller_public(&self) -> [u8; 32] {
        self.controller_public
    }

    pub fn set_lease_ttl_ms(&self, ttl_ms: u64) {
        self.lease_ttl_ms.store(ttl_ms, Ordering::Relaxed);
    }

    /// Advertises the optional WSS relay endpoint in every newly issued relay
    /// ticket. The URL is a transport hint, not a trust root; the relay still
    /// verifies the controller-signed ticket and device registration.
    pub fn set_relay_wss_url(&self, url: Option<String>) {
        let mut slot = self
            .relay_wss_url
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = url.filter(|value| !value.trim().is_empty());
    }

    pub fn set_event_wait_ms(&self, wait_ms: u64) {
        self.event_wait_ms
            .store(wait_ms.max(100), Ordering::Relaxed);
    }

    /// Overrides the relay ticket lifetime. The protocol default stays at two
    /// minutes; shorter values exercise automatic renewal in tests, longer
    /// values are controlled soak parameters. Neither bypasses signing,
    /// membership checks, revocation or the relay's own expiry enforcement.
    pub fn set_relay_ticket_ttl_ms(&self, ttl_ms: u64) {
        self.relay_ticket_ttl_ms.store(
            ttl_ms.clamp(
                meshvia_connect::control::MIN_RELAY_TICKET_TTL_MS,
                24 * 60 * 60 * 1000,
            ),
            Ordering::Relaxed,
        );
    }

    /// Test/ops override for the connection-offer lifetime. The production
    /// default remains one minute; a short value verifies that an accepted
    /// relay grant outlives the offer it was created from.
    pub fn set_offer_ttl_ms(&self, ttl_ms: u64) {
        self.offer_ttl_ms
            .store(ttl_ms.clamp(1_000, 10 * 60 * 1000), Ordering::Relaxed);
    }

    /// Exit-node grants have a bounded lifetime. A controller that cannot be
    /// reached before this expires must not leave the data plane authorized.
    pub fn set_exit_grant_ttl_ms(&self, ttl_ms: u64) {
        self.exit_grant_ttl_ms.store(
            ttl_ms.clamp(1_000, exit::MAX_EXIT_GRANT_TTL_MS),
            Ordering::Relaxed,
        );
    }

    fn exit_grant_ttl_ms(&self) -> u64 {
        self.exit_grant_ttl_ms
            .load(Ordering::Relaxed)
            .clamp(1_000, exit::MAX_EXIT_GRANT_TTL_MS)
    }

    fn offer_ttl_ms(&self) -> u64 {
        self.offer_ttl_ms.load(Ordering::Relaxed)
    }

    fn relay_ticket_ttl_ms(&self) -> u64 {
        self.relay_ticket_ttl_ms.load(Ordering::Relaxed)
    }

    fn event_wait_ms(&self) -> u64 {
        self.event_wait_ms
            .load(Ordering::Relaxed)
            .clamp(100, meshvia_connect::control::EVENT_LONG_POLL_MS)
    }

    pub fn set_relay_admin(&self, endpoint: impl Into<String>) {
        let mut admin = self
            .relay_admin
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *admin = Some(endpoint.into());
    }

    fn lease_ttl_ms(&self) -> u64 {
        self.lease_ttl_ms.load(Ordering::Relaxed).clamp(
            meshvia_connect::control::MIN_AUTHORIZATION_LEASE_MS,
            meshvia_connect::control::MAX_AUTHORIZATION_LEASE_MS,
        )
    }

    fn notify_change(&self) {
        self.events.notify_waiters();
    }

    /// Best-effort push of a revocation to the relay admin endpoint. The relay
    /// verifies the controller signature; the node-side authorization lease is
    /// the fail-closed fallback if this push is lost.
    fn notify_relay_revocation(&self, network_id: NetworkId, device_id: DeviceId, epoch: u64) {
        let admin = self
            .relay_admin
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let Some(admin) = admin else {
            return;
        };
        let notice = RelayRevocationNotice {
            version: meshvia_connect::wire::P1_WIRE_VERSION,
            network_id,
            device_id,
            epoch,
            issued_at_ms: now_ms(),
        };
        let Ok(signed) = SignedByController::sign(
            notice,
            meshvia_connect::wire::CONTROLLER_KIND_RELAY_REVOCATION,
            60_000,
            &self.signing_key,
        ) else {
            return;
        };
        let url = format!("{}/p1/revoke", admin.trim_end_matches('/'));
        tokio::spawn(async move {
            let _ = reqwest::Client::new()
                .post(url)
                .timeout(std::time::Duration::from_secs(2))
                .json(&signed)
                .send()
                .await;
        });
    }

    fn signed<T: Serialize>(
        &self,
        kind: &str,
        ttl_ms: u64,
        body: T,
    ) -> Result<SignedByController<T>, ApiError> {
        SignedByController::sign(body, kind, ttl_ms, &self.signing_key).map_err(ApiError::from_mesh)
    }

    fn membership_snapshot(&self, network: &StoredNetwork, role: &str) -> MembersResponse {
        MembersResponse {
            network: network_info(network, role),
            members: member_infos(network),
            revoked: network
                .revoked
                .iter()
                .filter_map(|device| DeviceId::parse(device).ok())
                .collect(),
            server_time_ms: now_ms(),
            lease_ttl_ms: self.lease_ttl_ms(),
        }
    }

    fn save(&self, state: &PersistedState) -> Result<(), MeshError> {
        if let Some(parent) = self.state_path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                MeshError::with_context(
                    ErrorCode::IdentityStoreFailed,
                    format!("creating {} failed: {error}", parent.display()),
                )
            })?;
        }
        let temporary = self.state_path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(state).map_err(|error| {
            MeshError::with_context(ErrorCode::IdentityStoreFailed, error.to_string())
        })?;
        std::fs::write(&temporary, bytes).map_err(|error| {
            MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("writing {} failed: {error}", temporary.display()),
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&temporary, &self.state_path).map_err(|error| {
            MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("renaming {} failed: {error}", self.state_path.display()),
            )
        })
    }

    fn check_replay_rate(&self, device_id: &DeviceId, nonce: &str) -> Result<(), MeshError> {
        let now = now_ms();
        let mut security = self
            .security
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        security
            .replay
            .retain(|_, timestamp| now.saturating_sub(*timestamp) <= REPLAY_WINDOW_MS);
        let key = (device_id.to_hex(), nonce.to_owned());
        if security.replay.contains_key(&key) {
            return Err(MeshError::with_context(
                ErrorCode::ReplayDetected,
                "control request nonce was already used",
            ));
        }
        security.replay.insert(key, now);

        let rate_key = device_id.to_hex();
        let entries = security.rates.entry(rate_key).or_default();
        while entries
            .front()
            .map(|timestamp| now.saturating_sub(*timestamp) > RATE_WINDOW_MS)
            .unwrap_or(false)
        {
            entries.pop_front();
        }
        if entries.len() >= RATE_LIMIT {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "controller rate limit exceeded",
            ));
        }
        entries.push_back(now);
        Ok(())
    }
}

pub fn router(controller: Arc<Controller>) -> Router {
    Router::new()
        .route("/healthz", get(health))
        .route("/p1/controller", get(controller_info))
        .route("/p1/network/create", post(create_network))
        .route("/p1/invite/create", post(create_invite))
        .route("/p1/join/request", post(join_request))
        .route("/p1/join/status", post(join_status))
        .route("/p1/join/pending", post(pending_joins))
        .route("/p1/join/approve", post(approve_join))
        .route("/p1/join/reject", post(reject_join))
        .route("/p1/network/members", post(network_members))
        .route("/p1/network/events", post(network_events))
        .route("/p1/network/revoke", post(revoke_device))
        .route("/p1/device/update", post(update_device))
        .route("/p1/share/code/set", post(set_share_code))
        .route("/p1/share/code/clear", post(clear_share_code))
        .route("/p1/share/request", post(share_request))
        .route("/p1/share/status", post(share_status))
        .route("/p1/share/pending", post(pending_share_requests))
        .route("/p1/share/approve", post(approve_share))
        .route("/p1/share/reject", post(reject_share))
        .route("/p1/candidates/publish", post(publish_candidates))
        .route("/p1/candidates/get", post(get_candidates))
        .route("/p1/connect/offer", post(create_offer))
        .route("/p1/connect/pending", post(pending_offers))
        .route("/p1/connect/accept", post(accept_offer))
        .route("/p1/connect/status", post(offer_status))
        .route("/p1/relay/ticket", post(relay_ticket))
        .route("/p1/exit/publish", post(exit_publish))
        .route("/p1/exit/withdraw", post(exit_withdraw))
        .route("/p1/exit/list", post(exit_list))
        .route("/p1/exit/get", post(exit_get))
        .route("/p1/exit/request", post(exit_request))
        .route("/p1/exit/approve", post(exit_approve))
        .route("/p1/exit/deny", post(exit_deny))
        .route("/p1/exit/revoke", post(exit_revoke))
        .route("/p1/exit/renew", post(exit_renew))
        .route("/p1/exit/status", post(exit_status))
        .route(meshvia_connect::voice::VOICE_PATH, post(voice::exchange))
        .layer(DefaultBodyLimit::max(MAX_CONTROL_BODY))
        .with_state(controller)
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "service": "controller",
        "service_version": env!("CARGO_PKG_VERSION"),
        "protocol_domain": CONTROLLER_PROTOCOL,
        "status": "p1-ready",
        "state_version": STATE_VERSION,
        "exit_node_api": exit::EXIT_NODE_API_VERSION,
        "build": meshvia_types::BuildIdentity::current(env!("CARGO_PKG_VERSION")),
    }))
}

async fn controller_info(State(controller): State<Arc<Controller>>) -> Json<ControllerInfo> {
    Json(ControllerInfo {
        protocol: CONTROLLER_PROTOCOL.to_owned(),
        controller_public: hex::encode(controller.controller_public),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        exit_node_api: exit::EXIT_NODE_API_VERSION,
    })
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    error: MeshError,
}

impl ApiError {
    fn new(status: StatusCode, error: MeshError) -> Self {
        Self { status, error }
    }

    fn from_mesh(error: MeshError) -> Self {
        let status = match error.code {
            ErrorCode::InvalidSignature
            | ErrorCode::UntrustedDevice
            | ErrorCode::NetworkUnauthorized
            | ErrorCode::DeviceRevoked
            | ErrorCode::RelayRejected
            | ErrorCode::PairingDenied => StatusCode::FORBIDDEN,
            ErrorCode::PairingInviteInvalid
            | ErrorCode::InvalidConfiguration
            | ErrorCode::InvalidDeviceId
            | ErrorCode::CandidateInvalid
            | ErrorCode::ProtocolVersionMismatch
            | ErrorCode::InvalidFrame
            | ErrorCode::FrameTooLarge => StatusCode::BAD_REQUEST,
            ErrorCode::PairingPending | ErrorCode::ReplayDetected => StatusCode::CONFLICT,
            ErrorCode::ControllerRejected => StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::ControllerUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self::new(status, error)
    }

    fn not_found(context: impl AsRef<str>) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            MeshError::with_context(ErrorCode::ControllerRejected, context),
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self.error)).into_response()
    }
}

fn verified_creator<T: Serialize + DeserializeOwned>(
    controller: &Controller,
    request: &SignedRequest<T>,
    record: &DeviceRecord,
) -> Result<(), ApiError> {
    record.verify().map_err(ApiError::from_mesh)?;
    request.verify_with(record).map_err(ApiError::from_mesh)?;
    if request.device_id != record.device_id {
        return Err(ApiError::from_mesh(MeshError::new(
            ErrorCode::UntrustedDevice,
        )));
    }
    controller
        .check_replay_rate(&request.device_id, &request.nonce)
        .map_err(ApiError::from_mesh)
}

fn verified_member<T: Serialize + DeserializeOwned>(
    controller: &Controller,
    store: &PersistedState,
    request: &SignedRequest<T>,
    network_id: NetworkId,
    require_admin: bool,
) -> Result<(StoredNetwork, MemberInfo), ApiError> {
    let network = store
        .networks
        .get(&network_id.to_hex())
        .ok_or_else(|| ApiError::not_found("network not found"))?;
    if network.revoked.contains(&request.device_id.to_hex()) {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::DeviceRevoked,
            "device was revoked from this network",
        )));
    }
    let member = network
        .members
        .get(&request.device_id.to_hex())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::FORBIDDEN,
                MeshError::with_context(
                    ErrorCode::NetworkUnauthorized,
                    "device is not a member of this network",
                ),
            )
        })?
        .clone();
    if require_admin && member.role != "admin" {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            MeshError::with_context(ErrorCode::NetworkUnauthorized, "admin role required"),
        ));
    }
    request
        .verify_with(&member.device)
        .map_err(ApiError::from_mesh)?;
    controller
        .check_replay_rate(&request.device_id, &request.nonce)
        .map_err(ApiError::from_mesh)?;
    Ok((network.clone(), member))
}

fn network_info(network: &StoredNetwork, role: &str) -> NetworkInfo {
    NetworkInfo {
        network_id: network.network_id,
        name: network.name.clone(),
        role: role.to_owned(),
        epoch: network.epoch,
        created_at_ms: network.created_at_ms,
    }
}

fn member_infos(network: &StoredNetwork) -> Vec<MemberInfo> {
    network.members.values().cloned().collect()
}

fn valid_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    if name.is_empty()
        || name.len() > MAX_NAME_LEN
        || name.chars().any(|character| {
            !(character.is_ascii_alphanumeric() || matches!(character, ' ' | '-' | '_' | '.'))
        })
    {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "network name must be 1..=64 printable ascii characters",
        )));
    }
    Ok(name.to_owned())
}

/// Device display names are user-facing and may contain non-ASCII characters
/// (for example a macOS computer name). They still must be bounded and free of
/// control characters. Network names stay ASCII for protocol/CLI stability.
fn valid_device_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_NAME_LEN
        || name.chars().any(|character| character.is_control())
    {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "device name must be 1..=64 printable characters",
        )));
    }
    Ok(name.to_owned())
}

fn random_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS randomness");
    hex::encode(bytes)
}

fn prune_offers(offers: &mut HashMap<String, OfferRecord>) {
    let now = now_ms();
    offers.retain(|_, offer| offer.expires_at_ms > now);
}

fn prune_grants(grants: &mut HashMap<String, RelayGrant>) {
    let now = now_ms();
    grants.retain(|_, grant| grant.expires_at_ms.saturating_add(GRANT_RETENTION_MS) > now);
}

fn prune_share_state(state: &mut PersistedState) {
    let now = now_ms();
    state.share_requests.retain(|_, request| {
        request.status == "pending"
            || request
                .requested_at_ms
                .saturating_add(SHARE_REQUEST_RETENTION_MS)
                > now
    });
    while state.share_requests.len() > MAX_SHARE_REQUESTS {
        let oldest = state
            .share_requests
            .iter()
            .min_by_key(|(_, request)| request.requested_at_ms)
            .map(|(id, _)| id.clone());
        let Some(oldest) = oldest else {
            break;
        };
        state.share_requests.remove(&oldest);
    }
}

fn prune_exit_state(state: &mut PersistedState) {
    let now = now_ms();
    const RETENTION_MS: u64 = 24 * 60 * 60 * 1000;
    state.exit_nodes.retain(|_, node| {
        now < node.advertisement.body.expires_at_ms
            || node.received_at_ms.saturating_add(RETENTION_MS) > now
    });
    state.exit_applications.retain(|_, application| {
        application.status == exit::ExitApplicationStatus::Pending
            || application.requested_at_ms.saturating_add(RETENTION_MS) > now
    });
    state.exit_grants.retain(|_, grant| {
        now < grant.expires_at_ms || grant.issued_at_ms.saturating_add(RETENTION_MS) > now
    });
    if state.exit_audit.len() > exit::MAX_EXIT_AUDIT_RECORDS {
        let excess = state.exit_audit.len() - exit::MAX_EXIT_AUDIT_RECORDS;
        state.exit_audit.drain(0..excess);
    }
}

async fn create_network(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<CreateNetworkRequest>>,
) -> Result<Json<SignedByController<CreateNetworkResponse>>, ApiError> {
    let device = request.body.device.clone();
    verified_creator(&controller, &request, &device)?;
    let mut device = device;
    device.display_name = valid_device_name(&device.display_name)?;
    let name = valid_name(&request.body.name)?;
    let network_id = NetworkId::from_bytes({
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).expect("OS randomness");
        bytes
    });
    let now = now_ms();
    let member = MemberInfo {
        device: device.clone(),
        role: "admin".to_owned(),
        joined_at_ms: now,
    };
    let mut members = BTreeMap::new();
    members.insert(device.device_id.to_hex(), member);
    let stored = StoredNetwork {
        network_id,
        name,
        epoch: 1,
        created_at_ms: now,
        members,
        revoked: BTreeSet::new(),
    };
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.networks.insert(network_id.to_hex(), stored.clone());
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    let body = CreateNetworkResponse {
        network: network_info(&stored, "admin"),
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_CREATE,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn create_invite(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<InviteRequest>>,
) -> Result<Json<SignedByController<InviteResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (_, member) =
        verified_member(&controller, &state, &request, request.body.network_id, true)?;
    let invite_id = random_id();
    let code =
        new_invite_code(request.body.network_id, invite_id.clone()).map_err(ApiError::from_mesh)?;
    let encoded = code.encode().map_err(ApiError::from_mesh)?;
    state.invites.insert(
        invite_id.clone(),
        StoredInvite {
            id: invite_id,
            network_id: code.network_id,
            token: code.token,
            created_by: member.device.device_id,
            expires_at_ms: code.expires_at_ms,
            used_by: None,
            reserved_by: None,
        },
    );
    controller.save(&state).map_err(ApiError::from_mesh)?;
    let body = InviteResponse {
        network_id: request.body.network_id,
        invite_code: encoded,
        expires_at_ms: code.expires_at_ms,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_INVITE,
        meshvia_connect::control::INVITE_TTL_MS,
        body,
    )?))
}

async fn join_request(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<JoinRequest>>,
) -> Result<Json<SignedByController<JoinResponse>>, ApiError> {
    let device = request.body.device.clone();
    verified_creator(&controller, &request, &device)?;
    let mut device = device;
    device.display_name = valid_device_name(&device.display_name)?;
    let display_name = valid_device_name(&request.body.display_name)?;
    let code = InviteCode::decode(&request.body.invite_code).map_err(ApiError::from_mesh)?;
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = now_ms();
    let invite = state
        .invites
        .get(&code.invite_id)
        .cloned()
        .ok_or_else(|| ApiError::from_mesh(MeshError::new(ErrorCode::PairingInviteInvalid)))?;
    let stored_token = hex::decode(&invite.token)
        .map_err(|_| ApiError::from_mesh(MeshError::new(ErrorCode::PairingInviteInvalid)))?;
    let provided_token = hex::decode(&code.token)
        .map_err(|_| ApiError::from_mesh(MeshError::new(ErrorCode::PairingInviteInvalid)))?;
    if stored_token.len() != provided_token.len()
        || stored_token.ct_eq(&provided_token).unwrap_u8() != 1
    {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::PairingInviteInvalid,
            "invite token mismatch",
        )));
    }
    if invite.network_id != code.network_id
        || invite.expires_at_ms <= now
        || invite.used_by.is_some()
    {
        return Err(ApiError::from_mesh(MeshError::new(
            ErrorCode::PairingInviteInvalid,
        )));
    }
    if let Some(reserved) = &invite.reserved_by {
        if reserved != &device.device_id {
            return Err(ApiError::from_mesh(MeshError::with_context(
                ErrorCode::PairingInviteInvalid,
                "invite is reserved by another pending device",
            )));
        }
    }
    let network = state
        .networks
        .get(&code.network_id.to_hex())
        .ok_or_else(|| ApiError::not_found("network not found"))?;
    if network.members.contains_key(&device.device_id.to_hex()) {
        let body = JoinResponse {
            network_id: code.network_id,
            pending_id: "already-member".to_owned(),
            status: "approved".to_owned(),
        };
        return Ok(Json(controller.signed(
            meshvia_connect::wire::CONTROLLER_KIND_JOIN,
            meshvia_connect::control::RESPONSE_TTL_MS,
            body,
        )?));
    }
    if let Some(existing) = state.pending.values().find(|pending| {
        pending.network_id == code.network_id && pending.device.device_id == device.device_id
    }) {
        let body = JoinResponse {
            network_id: code.network_id,
            pending_id: existing.id.clone(),
            status: "pending".to_owned(),
        };
        return Ok(Json(controller.signed(
            meshvia_connect::wire::CONTROLLER_KIND_JOIN,
            meshvia_connect::control::RESPONSE_TTL_MS,
            body,
        )?));
    }
    let pending_id = random_id();
    state.pending.insert(
        pending_id.clone(),
        PendingJoin {
            id: pending_id.clone(),
            network_id: code.network_id,
            device,
            display_name,
            requested_at_ms: now,
            invite_id: invite.id.clone(),
        },
    );
    if let Some(stored) = state.invites.get_mut(&invite.id) {
        stored.reserved_by = Some(request.device_id);
    }
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    let body = JoinResponse {
        network_id: code.network_id,
        pending_id,
        status: "pending".to_owned(),
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_JOIN,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn join_status(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<JoinStatusRequest>>,
) -> Result<Json<SignedByController<JoinStatusResponse>>, ApiError> {
    let state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let network = state
        .networks
        .get(&request.body.network_id.to_hex())
        .ok_or_else(|| ApiError::not_found("network not found"))?;
    if let Some(member) = network.members.get(&request.device_id.to_hex()) {
        request
            .verify_with(&member.device)
            .map_err(ApiError::from_mesh)?;
        controller
            .check_replay_rate(&request.device_id, &request.nonce)
            .map_err(ApiError::from_mesh)?;
        let body = JoinStatusResponse {
            network_id: request.body.network_id,
            pending_id: request.body.pending_id.clone(),
            status: "approved".to_owned(),
            network: Some(network_info(network, &member.role)),
        };
        return Ok(Json(controller.signed(
            meshvia_connect::wire::CONTROLLER_KIND_JOIN_STATUS,
            meshvia_connect::control::RESPONSE_TTL_MS,
            body,
        )?));
    }
    let pending = state
        .pending
        .get(&request.body.pending_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("pending join not found"))?;
    if pending.network_id != request.body.network_id
        || pending.device.device_id != request.device_id
    {
        return Err(ApiError::not_found("pending join does not match"));
    }
    request
        .verify_with(&pending.device)
        .map_err(ApiError::from_mesh)?;
    controller
        .check_replay_rate(&request.device_id, &request.nonce)
        .map_err(ApiError::from_mesh)?;
    let body = JoinStatusResponse {
        network_id: request.body.network_id,
        pending_id: request.body.pending_id,
        status: "pending".to_owned(),
        network: None,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_JOIN_STATUS,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn pending_joins(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<PendingJoinsRequest>>,
) -> Result<Json<SignedByController<PendingJoinsResponse>>, ApiError> {
    let state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = verified_member(&controller, &state, &request, request.body.network_id, true)?;
    let pending = state
        .pending
        .values()
        .filter(|pending| pending.network_id == request.body.network_id)
        .map(|pending| PendingJoinInfo {
            pending_id: pending.id.clone(),
            device: pending.device.clone(),
            display_name: pending.display_name.clone(),
            requested_at_ms: pending.requested_at_ms,
        })
        .collect();
    let body = PendingJoinsResponse {
        network_id: request.body.network_id,
        pending,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_PENDING_JOINS,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn approve_join(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<ApproveJoinRequest>>,
) -> Result<Json<SignedByController<ApproveJoinResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = verified_member(&controller, &state, &request, request.body.network_id, true)?;
    let pending = state
        .pending
        .get(&request.body.pending_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("pending join not found"))?;
    if pending.network_id != request.body.network_id {
        return Err(ApiError::not_found("pending join is for another network"));
    }
    let member = MemberInfo {
        device: pending.device.clone(),
        role: "member".to_owned(),
        joined_at_ms: now_ms(),
    };
    let network = state
        .networks
        .get_mut(&pending.network_id.to_hex())
        .ok_or_else(|| ApiError::not_found("network not found"))?;
    network
        .members
        .insert(pending.device.device_id.to_hex(), member.clone());
    network.epoch = network.epoch.saturating_add(1);
    state.pending.remove(&request.body.pending_id);
    if let Some(invite) = state.invites.get_mut(&pending.invite_id) {
        invite.used_by = Some(pending.device.device_id);
        invite.reserved_by = None;
    }
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    let body = ApproveJoinResponse {
        network_id: request.body.network_id,
        member,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_APPROVE,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn reject_join(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<RejectJoinRequest>>,
) -> Result<Json<SignedByController<RejectJoinResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = verified_member(&controller, &state, &request, request.body.network_id, true)?;
    let pending = state
        .pending
        .get(&request.body.pending_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("pending join not found"))?;
    if pending.network_id != request.body.network_id {
        return Err(ApiError::not_found("pending join is for another network"));
    }
    state.pending.remove(&request.body.pending_id);
    if let Some(invite) = state.invites.get_mut(&pending.invite_id) {
        if invite.reserved_by == Some(pending.device.device_id) {
            invite.reserved_by = None;
        }
    }
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    let body = RejectJoinResponse {
        network_id: request.body.network_id,
        pending_id: request.body.pending_id,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_REJECT,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn network_members(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<MembersRequest>>,
) -> Result<Json<SignedByController<MembersResponse>>, ApiError> {
    let state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (network, member) = verified_member(
        &controller,
        &state,
        &request,
        request.body.network_id,
        false,
    )?;
    let body = controller.membership_snapshot(&network, &member.role);
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_MEMBERS,
        controller.lease_ttl_ms() + meshvia_connect::wire::MAX_CONTROL_CLOCK_SKEW_MS,
        body,
    )?))
}

async fn network_events(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<NetworkEventsRequest>>,
) -> Result<Json<SignedByController<MembersResponse>>, ApiError> {
    let network_id = request.body.network_id;
    let after_epoch = request.body.after_epoch;
    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_millis(controller.event_wait_ms());
    // The signed request and its nonce are verified once; the long poll only
    // observes state changes afterwards.
    {
        let state = controller
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = verified_member(&controller, &state, &request, network_id, false)?;
    }
    loop {
        let notified = controller.events.notified();
        {
            let state = controller
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let network = state
                .networks
                .get(&network_id.to_hex())
                .ok_or_else(|| ApiError::not_found("network not found"))?;
            let role = network
                .members
                .get(&request.device_id.to_hex())
                .map(|member| member.role.clone())
                .unwrap_or_else(|| "member".to_owned());
            let changed = network.epoch > after_epoch
                || network.revoked.contains(&request.device_id.to_hex())
                || !network.members.contains_key(&request.device_id.to_hex());
            if changed || tokio::time::Instant::now() >= deadline {
                let body = controller.membership_snapshot(network, &role);
                return Ok(Json(controller.signed(
                    meshvia_connect::wire::CONTROLLER_KIND_EVENTS,
                    controller.lease_ttl_ms() + meshvia_connect::wire::MAX_CONTROL_CLOCK_SKEW_MS,
                    body,
                )?));
            }
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            continue;
        }
        let _ = tokio::time::timeout(remaining, notified).await;
    }
}

async fn update_device(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<UpdateDeviceRequest>>,
) -> Result<Json<SignedByController<UpdateDeviceResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (_network, member) = verified_member(
        &controller,
        &state,
        &request,
        request.body.network_id,
        false,
    )?;
    let device = request.body.device.clone();
    device.verify().map_err(ApiError::from_mesh)?;
    if device.device_id != member.device.device_id
        || device.identity_public != member.device.identity_public
    {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidDeviceId,
            "device update cannot replace the long-term identity",
        )));
    }
    if device.certificate.issued_at_ms <= member.device.certificate.issued_at_ms {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::ControllerRejected,
            "device update requires a strictly newer certificate",
        )));
    }
    let display_name = valid_device_name(&device.display_name)?;
    let mut updated = device;
    updated.display_name = display_name.clone();
    let network_entry = state
        .networks
        .get_mut(&request.body.network_id.to_hex())
        .ok_or_else(|| ApiError::not_found("network not found"))?;
    let member_entry = network_entry
        .members
        .get_mut(&request.device_id.to_hex())
        .ok_or_else(|| ApiError::not_found("member not found"))?;
    member_entry.device = updated;
    network_entry.epoch = network_entry.epoch.saturating_add(1);
    let response_member = member_entry.clone();
    let response_network = network_info(network_entry, &response_member.role);
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    let body = UpdateDeviceResponse {
        network: response_network,
        member: response_member,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_UPDATE_DEVICE,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

fn normalize_share_code(code: &str) -> Result<String, ApiError> {
    let normalized: String = code
        .chars()
        .filter(|character| !character.is_whitespace() && *character != '-')
        .flat_map(char::to_uppercase)
        .collect();
    if normalized.len() < 8
        || normalized.len() > 32
        || !normalized
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::PairingInviteInvalid,
            "share code must be 8..=32 letters or digits",
        )));
    }
    Ok(normalized)
}

fn share_code_hash(code: &str) -> String {
    hex::encode(Sha256::digest(code.as_bytes()))
}

fn share_code_key(device_id: &DeviceId, purpose: SharePurpose) -> String {
    let purpose = match purpose {
        SharePurpose::Shared => "shared",
        SharePurpose::Personal => "personal",
    };
    format!("{}:{purpose}", device_id.to_hex())
}

fn share_status_response(
    state: &PersistedState,
    request: &StoredShareRequest,
) -> ShareStatusResponse {
    let (network, owner) = request
        .network_id
        .and_then(|network_id| state.networks.get(&network_id.to_hex()))
        .and_then(|network| {
            network
                .members
                .get(&request.owner.device_id.to_hex())
                .map(|owner| (Some(network_info(network, "member")), Some(owner.clone())))
        })
        .unwrap_or((None, None));
    ShareStatusResponse {
        request_id: request.id.clone(),
        status: request.status.clone(),
        purpose: request.purpose,
        owner_device_id: request.owner.device_id,
        owner_name: request.owner.display_name.clone(),
        requester_device_id: request.requester.device_id,
        requested_at_ms: request.requested_at_ms,
        decided_at_ms: request.decided_at_ms,
        network,
        owner,
        services: request.services.clone(),
        reason: request.reason.clone(),
    }
}

async fn set_share_code(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<SetShareCodeRequest>>,
) -> Result<Json<SignedByController<SetShareCodeResponse>>, ApiError> {
    let device = request.body.device.clone();
    verified_creator(&controller, &request, &device)?;
    let mut device = device;
    device.display_name = valid_device_name(&device.display_name)?;
    if request.body.code_hash.len() != 64
        || hex::decode(&request.body.code_hash)
            .map(|bytes| bytes.len() != 32)
            .unwrap_or(true)
    {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "share code hash must be 32-byte hex",
        )));
    }
    let purpose = request.body.purpose;
    let personal_network = if purpose == SharePurpose::Personal {
        let network_id = request.body.network_id.ok_or_else(|| {
            ApiError::from_mesh(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "personal pairing requires the owner's personal network",
            ))
        })?;
        let state = controller
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let network = state
            .networks
            .get(&network_id.to_hex())
            .ok_or_else(|| ApiError::not_found("personal network not found"))?;
        let member = network
            .members
            .get(&device.device_id.to_hex())
            .ok_or_else(|| {
                ApiError::from_mesh(MeshError::with_context(
                    ErrorCode::NetworkUnauthorized,
                    "only a personal-network member can create a pairing code",
                ))
            })?;
        if member.role != "admin" {
            return Err(ApiError::from_mesh(MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "only the personal-network admin can create a pairing code",
            )));
        }
        Some(network_id)
    } else {
        None
    };
    let key = share_code_key(&device.device_id, purpose);
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.share_codes.len() >= 4096 && !state.share_codes.contains_key(&key) {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::LifecycleBusy,
            "share-code registry is full",
        )));
    }
    let now = now_ms();
    state.share_codes.insert(
        key,
        StoredShareCode {
            owner: device.clone(),
            code_hash: request.body.code_hash.clone(),
            purpose,
            network_id: personal_network,
            updated_at_ms: now,
        },
    );
    controller.save(&state).map_err(ApiError::from_mesh)?;
    let body = SetShareCodeResponse {
        owner_device_id: device.device_id,
        purpose,
        configured: true,
        updated_at_ms: now,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_SHARE_CODE_SET,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn clear_share_code(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<ClearShareCodeRequest>>,
) -> Result<Json<SignedByController<ClearShareCodeResponse>>, ApiError> {
    let device = request.body.device.clone();
    verified_creator(&controller, &request, &device)?;
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let prefix = match request.body.purpose {
        Some(purpose) => share_code_key(&device.device_id, purpose),
        None => format!("{}:", device.device_id.to_hex()),
    };
    let keys: Vec<String> = state
        .share_codes
        .keys()
        .filter(|key| key.starts_with(&prefix))
        .cloned()
        .collect();
    for key in keys {
        state.share_codes.remove(&key);
    }
    controller.save(&state).map_err(ApiError::from_mesh)?;
    let body = ClearShareCodeResponse {
        owner_device_id: device.device_id,
        configured: false,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_SHARE_CODE_CLEAR,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn share_request(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<ShareRequestBody>>,
) -> Result<Json<SignedByController<ShareRequestResponse>>, ApiError> {
    let device = request.body.device.clone();
    verified_creator(&controller, &request, &device)?;
    let mut device = device;
    device.display_name = valid_device_name(&device.display_name)?;
    let display_name = valid_device_name(&request.body.display_name)?;
    let code = normalize_share_code(&request.body.code)?;
    let hash = share_code_hash(&code);
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let stored_code = state
        .share_codes
        .values()
        .find(|stored| stored.code_hash == hash)
        .cloned()
        .ok_or_else(|| {
            ApiError::from_mesh(MeshError::with_context(
                ErrorCode::PairingInviteInvalid,
                "share code was not found or was reset",
            ))
        })?;
    let owner = stored_code.owner.clone();
    let purpose = stored_code.purpose;
    if owner.device_id == device.device_id {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::PairingInviteInvalid,
            "a device cannot connect to itself",
        )));
    }
    if purpose == SharePurpose::Personal {
        let network_id = stored_code.network_id.ok_or_else(|| {
            ApiError::from_mesh(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "personal pairing code has no network",
            ))
        })?;
        let network = state
            .networks
            .get(&network_id.to_hex())
            .ok_or_else(|| ApiError::not_found("personal network not found"))?;
        if !network.members.contains_key(&owner.device_id.to_hex()) {
            return Err(ApiError::from_mesh(MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "the personal-network owner is no longer a member",
            )));
        }
    }
    let existing = state
        .share_requests
        .values()
        .filter(|stored| {
            stored.owner.device_id == owner.device_id
                && stored.requester.device_id == device.device_id
                && stored.purpose == purpose
                && stored.status == "pending"
        })
        .max_by_key(|stored| stored.requested_at_ms)
        .cloned();
    let stored = if let Some(existing) = existing {
        existing
    } else {
        let pending_for_owner = state
            .share_requests
            .values()
            .filter(|stored| {
                stored.owner.device_id == owner.device_id && stored.status == "pending"
            })
            .count();
        if pending_for_owner >= 64 {
            return Err(ApiError::from_mesh(MeshError::with_context(
                ErrorCode::LifecycleBusy,
                "too many pending share requests for this device",
            )));
        }
        let id = random_id();
        let stored = StoredShareRequest {
            id: id.clone(),
            owner: owner.clone(),
            requester: device.clone(),
            display_name,
            purpose,
            status: "pending".to_owned(),
            requested_at_ms: now_ms(),
            decided_at_ms: None,
            network_id: stored_code.network_id,
            services: Vec::new(),
            reason: None,
        };
        state.share_requests.insert(id, stored.clone());
        controller.save(&state).map_err(ApiError::from_mesh)?;
        stored
    };
    let body = ShareRequestResponse {
        request_id: stored.id.clone(),
        owner_device_id: stored.owner.device_id,
        owner_name: stored.owner.display_name.clone(),
        requester_device_id: stored.requester.device_id,
        purpose: stored.purpose,
        status: stored.status.clone(),
        requested_at_ms: stored.requested_at_ms,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_SHARE_REQUEST,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn share_status(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<ShareStatusRequest>>,
) -> Result<Json<SignedByController<ShareStatusResponse>>, ApiError> {
    let state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let stored = state
        .share_requests
        .get(&request.body.request_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("share request not found"))?;
    if stored.requester.device_id != request.body.device.device_id {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::UntrustedDevice,
            "share request belongs to another device",
        )));
    }
    request
        .verify_with(&request.body.device)
        .map_err(ApiError::from_mesh)?;
    controller
        .check_replay_rate(&request.device_id, &request.nonce)
        .map_err(ApiError::from_mesh)?;
    let body = share_status_response(&state, &stored);
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_SHARE_STATUS,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn pending_share_requests(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<PendingShareRequestsRequest>>,
) -> Result<Json<SignedByController<PendingShareRequestsResponse>>, ApiError> {
    request
        .verify_with(&request.body.device)
        .map_err(ApiError::from_mesh)?;
    controller
        .check_replay_rate(&request.device_id, &request.nonce)
        .map_err(ApiError::from_mesh)?;
    let state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let requests = state
        .share_requests
        .values()
        .filter(|stored| {
            stored.owner.device_id == request.body.device.device_id && stored.status == "pending"
        })
        .map(|stored| PendingShareRequestInfo {
            request_id: stored.id.clone(),
            requester_device_id: stored.requester.device_id,
            display_name: stored.display_name.clone(),
            purpose: stored.purpose,
            requested_at_ms: stored.requested_at_ms,
        })
        .collect();
    let body = PendingShareRequestsResponse { requests };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_SHARE_PENDING,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn approve_share(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<ApproveShareRequest>>,
) -> Result<Json<SignedByController<ApproveShareResponse>>, ApiError> {
    request
        .verify_with(&request.body.device)
        .map_err(ApiError::from_mesh)?;
    controller
        .check_replay_rate(&request.device_id, &request.nonce)
        .map_err(ApiError::from_mesh)?;
    let services = {
        let mut services = request.body.services.clone();
        services.sort();
        services.dedup();
        if services.is_empty() {
            return Err(ApiError::from_mesh(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "at least one service must be granted",
            )));
        }
        services
    };
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let stored = state
        .share_requests
        .get(&request.body.request_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("share request not found"))?;
    if stored.owner.device_id != request.body.device.device_id {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::NetworkUnauthorized,
            "only the owner can approve this share request",
        )));
    }
    if stored.status != "pending" {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidStateTransition,
            "share request is no longer pending",
        )));
    }
    let now = now_ms();
    let (network, owner, requester, response_role) = if stored.purpose == SharePurpose::Personal {
        let network_id = stored.network_id.ok_or_else(|| {
            ApiError::from_mesh(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "personal share request has no network",
            ))
        })?;
        let network = state
            .networks
            .get_mut(&network_id.to_hex())
            .ok_or_else(|| ApiError::not_found("personal network not found"))?;
        let owner = network
            .members
            .get(&stored.owner.device_id.to_hex())
            .cloned()
            .ok_or_else(|| {
                ApiError::from_mesh(MeshError::with_context(
                    ErrorCode::NetworkUnauthorized,
                    "the personal-network owner is no longer a member",
                ))
            })?;
        if owner.role != "admin" {
            return Err(ApiError::from_mesh(MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "only the personal-network admin can approve this request",
            )));
        }
        let requester = MemberInfo {
            device: stored.requester.clone(),
            role: "member".to_owned(),
            joined_at_ms: now,
        };
        network
            .members
            .insert(requester.device.device_id.to_hex(), requester.clone());
        network.epoch = network.epoch.saturating_add(1);
        (network.clone(), owner, requester, "member")
    } else {
        let network_id = NetworkId::from_bytes({
            let mut bytes = [0u8; 16];
            getrandom::fill(&mut bytes).expect("OS randomness");
            bytes
        });
        let mut members = BTreeMap::new();
        let owner = MemberInfo {
            device: stored.owner.clone(),
            role: "admin".to_owned(),
            joined_at_ms: now,
        };
        let requester = MemberInfo {
            device: stored.requester.clone(),
            role: "member".to_owned(),
            joined_at_ms: now,
        };
        members.insert(owner.device.device_id.to_hex(), owner.clone());
        members.insert(requester.device.device_id.to_hex(), requester.clone());
        let network = StoredNetwork {
            network_id,
            name: format!("Shared {}", &random_id()[..8]),
            epoch: 1,
            created_at_ms: now,
            members,
            revoked: BTreeSet::new(),
        };
        state.networks.insert(network_id.to_hex(), network.clone());
        (network, owner, requester, "admin")
    };
    let network_id = network.network_id;
    if let Some(stored) = state.share_requests.get_mut(&request.body.request_id) {
        stored.status = "approved".to_owned();
        stored.decided_at_ms = Some(now);
        stored.network_id = Some(network_id);
        stored.services = services.clone();
    }
    prune_share_state(&mut state);
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    let stored = state
        .share_requests
        .get(&request.body.request_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("share request disappeared"))?;
    let body = ApproveShareResponse {
        request: share_status_response(&state, &stored),
        network: network_info(&network, response_role),
        owner,
        requester,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_SHARE_APPROVE,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn reject_share(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<RejectShareRequest>>,
) -> Result<Json<SignedByController<RejectShareResponse>>, ApiError> {
    request
        .verify_with(&request.body.device)
        .map_err(ApiError::from_mesh)?;
    controller
        .check_replay_rate(&request.device_id, &request.nonce)
        .map_err(ApiError::from_mesh)?;
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let stored = state
        .share_requests
        .get_mut(&request.body.request_id)
        .ok_or_else(|| ApiError::not_found("share request not found"))?;
    if stored.owner.device_id != request.body.device.device_id {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::NetworkUnauthorized,
            "only the owner can reject this share request",
        )));
    }
    if stored.status != "pending" {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidStateTransition,
            "share request is no longer pending",
        )));
    }
    stored.status = "rejected".to_owned();
    stored.decided_at_ms = Some(now_ms());
    stored.reason = request
        .body
        .reason
        .clone()
        .filter(|reason| !reason.trim().is_empty())
        .map(|reason| reason.chars().take(256).collect());
    let status = stored.status.clone();
    controller.save(&state).map_err(ApiError::from_mesh)?;
    let body = RejectShareResponse {
        request_id: request.body.request_id,
        status,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_SHARE_REJECT,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn revoke_device(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<RevokeRequest>>,
) -> Result<Json<SignedByController<RevokeResponse>>, ApiError> {
    if request.body.device_id == request.device_id {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "an admin cannot revoke its own device through this endpoint",
        )));
    }
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = verified_member(&controller, &state, &request, request.body.network_id, true)?;
    let network = state
        .networks
        .get_mut(&request.body.network_id.to_hex())
        .ok_or_else(|| ApiError::not_found("network not found"))?;
    network.revoked.insert(request.body.device_id.to_hex());
    network.members.remove(&request.body.device_id.to_hex());
    network.epoch = network.epoch.saturating_add(1);
    let epoch = network.epoch;
    // A revoked device must not be able to renew a relay grant, and its peer
    // must not keep a grant alive that authorizes the revoked device's slot.
    // Remove both durable and in-memory authorization state before persisting.
    let revoked_device = request.body.device_id;
    state
        .offers
        .retain(|_, offer| offer.initiator != revoked_device && offer.responder != revoked_device);
    state
        .grants
        .retain(|_, grant| grant.initiator != revoked_device && grant.responder != revoked_device);
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    controller.notify_relay_revocation(request.body.network_id, request.body.device_id, epoch);
    controller
        .candidates
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|key, _| !key.ends_with(&format!(":{}", revoked_device.to_hex())));
    let body = RevokeResponse {
        network_id: request.body.network_id,
        revoked: request.body.device_id,
        epoch,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_REVOKE,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn publish_candidates(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<PublishCandidatesRequest>>,
) -> Result<Json<SignedByController<AckResponse>>, ApiError> {
    validate_client_candidates(&request.body.candidates).map_err(ApiError::from_mesh)?;
    let state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = verified_member(
        &controller,
        &state,
        &request,
        request.body.network_id,
        false,
    )?;
    let expiry = request
        .body
        .candidates
        .iter()
        .map(|candidate| candidate.expires_at_ms)
        .max()
        .unwrap_or(0);
    controller
        .candidates
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(
            format!(
                "{}:{}",
                request.body.network_id.to_hex(),
                request.device_id.to_hex()
            ),
            (request.body.candidates.clone(), expiry),
        );
    let body = AckResponse {
        network_id: request.body.network_id,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_PUBLISH_CANDIDATES,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn get_candidates(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<CandidateQueryRequest>>,
) -> Result<Json<SignedByController<CandidateQueryResponse>>, ApiError> {
    let state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = verified_member(
        &controller,
        &state,
        &request,
        request.body.network_id,
        false,
    )?;
    let network = state
        .networks
        .get(&request.body.network_id.to_hex())
        .ok_or_else(|| ApiError::not_found("network not found"))?;
    if !network.members.contains_key(&request.body.peer_id.to_hex())
        || network.revoked.contains(&request.body.peer_id.to_hex())
    {
        return Err(ApiError::not_found("peer is not an active member"));
    }
    let now = now_ms();
    let candidates = controller
        .candidates
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&format!(
            "{}:{}",
            request.body.network_id.to_hex(),
            request.body.peer_id.to_hex()
        ))
        .filter(|(_, expiry)| *expiry > now)
        .map(|(candidates, _)| {
            candidates
                .iter()
                .filter(|candidate| candidate.is_usable())
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let body = CandidateQueryResponse {
        network_id: request.body.network_id,
        requester: request.device_id,
        peer_id: request.body.peer_id,
        candidates,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_CANDIDATES,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn create_offer(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<ConnectOfferRequest>>,
) -> Result<Json<SignedByController<ConnectOfferResponse>>, ApiError> {
    validate_client_candidates(&request.body.candidates).map_err(ApiError::from_mesh)?;
    if request.body.peer_id == request.device_id {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "cannot connect to self",
        )));
    }
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (network, member) = verified_member(
        &controller,
        &state,
        &request,
        request.body.network_id,
        false,
    )?;
    if !network.members.contains_key(&request.body.peer_id.to_hex()) {
        return Err(ApiError::not_found("peer is not an active member"));
    }
    let initiator_name = member.device.display_name.clone();
    let session_id = meshvia_connect::wire::SessionId::random();
    let token = random_token_hex();
    let expires_at_ms = now_ms() + controller.offer_ttl_ms();
    let offer = OfferRecord {
        network_id: request.body.network_id,
        session_id,
        initiator: request.device_id,
        responder: request.body.peer_id,
        initiator_name,
        token: token.clone(),
        initiator_candidates: request.body.candidates.clone(),
        responder_candidates: Vec::new(),
        accepted: false,
        expires_at_ms,
    };
    prune_offers(&mut state.offers);
    state.offers.insert(session_id.to_hex(), offer);
    controller.save(&state).map_err(ApiError::from_mesh)?;
    let body = ConnectOfferResponse {
        network_id: request.body.network_id,
        peer_id: request.body.peer_id,
        session_id,
        token,
        expires_at_ms,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_OFFER,
        meshvia_connect::control::OFFER_TTL_MS,
        body,
    )?))
}

async fn pending_offers(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<PendingOffersRequest>>,
) -> Result<Json<SignedByController<PendingOffersResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = verified_member(
        &controller,
        &state,
        &request,
        request.body.network_id,
        false,
    )?;
    prune_offers(&mut state.offers);
    let pending = state
        .offers
        .values()
        .filter(|offer| {
            offer.network_id == request.body.network_id
                && offer.responder == request.device_id
                && !offer.accepted
        })
        .map(|offer| PendingOffer {
            session_id: offer.session_id,
            token: offer.token.clone(),
            initiator: offer.initiator,
            initiator_name: offer.initiator_name.clone(),
            candidates: offer.initiator_candidates.clone(),
            expires_at_ms: offer.expires_at_ms,
        })
        .collect();
    let body = PendingOffersResponse {
        network_id: request.body.network_id,
        offers: pending,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_PENDING_OFFERS,
        meshvia_connect::control::OFFER_TTL_MS,
        body,
    )?))
}

async fn accept_offer(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<AcceptOfferRequest>>,
) -> Result<Json<SignedByController<AcceptOfferResponse>>, ApiError> {
    validate_client_candidates(&request.body.candidates).map_err(ApiError::from_mesh)?;
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = verified_member(
        &controller,
        &state,
        &request,
        request.body.network_id,
        false,
    )?;
    prune_offers(&mut state.offers);
    let offer = state
        .offers
        .get_mut(&request.body.session_id.to_hex())
        .ok_or_else(|| ApiError::not_found("connection offer not found or expired"))?;
    if offer.network_id != request.body.network_id || offer.responder != request.device_id {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "connection offer does not belong to this device",
            ),
        ));
    }
    offer.responder_candidates = request.body.candidates.clone();
    offer.accepted = true;
    controller.save(&state).map_err(ApiError::from_mesh)?;
    let body = AcceptOfferResponse {
        network_id: request.body.network_id,
        session_id: request.body.session_id,
        accepted: true,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_ACCEPT_OFFER,
        meshvia_connect::control::OFFER_TTL_MS,
        body,
    )?))
}

async fn offer_status(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<OfferStatusRequest>>,
) -> Result<Json<SignedByController<OfferStatusResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = verified_member(
        &controller,
        &state,
        &request,
        request.body.network_id,
        false,
    )?;
    prune_offers(&mut state.offers);
    let offer = state
        .offers
        .get(&request.body.session_id.to_hex())
        .ok_or_else(|| ApiError::not_found("connection offer not found or expired"))?;
    if offer.network_id != request.body.network_id || offer.initiator != request.device_id {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "connection offer does not belong to this device",
            ),
        ));
    }
    let body = OfferStatusResponse {
        network_id: request.body.network_id,
        session_id: request.body.session_id,
        accepted: offer.accepted,
        peer_candidates: offer.responder_candidates.clone(),
        expires_at_ms: offer.expires_at_ms,
    };
    Ok(Json(controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_OFFER_STATUS,
        meshvia_connect::control::OFFER_TTL_MS,
        body,
    )?))
}

async fn relay_ticket(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<RelayTicketRequest>>,
) -> Result<Json<RelayTicketResponse>, ApiError> {
    let wss_url = controller
        .relay_wss_url
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if controller.relay_endpoint.is_empty() && wss_url.is_none() {
        return Err(ApiError::from_mesh(MeshError::new(
            ErrorCode::RelayUnavailable,
        )));
    }
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (_network, member) = verified_member(
        &controller,
        &state,
        &request,
        request.body.network_id,
        false,
    )?;
    prune_offers(&mut state.offers);
    let offer = state.offers.get(&request.body.session_id.to_hex()).cloned();
    let session_hex = request.body.session_id.to_hex();
    let now = now_ms();
    let ticket_ttl_ms = controller.relay_ticket_ttl_ms();
    prune_grants(&mut state.grants);

    // An accepted offer is the authorization to create the grant. Once the
    // offer expires (60 s), the grant remains the durable session authority
    // for both participants; this is what makes a two-minute ticket renewable
    // without keeping a second, long-lived offer record. Both records survive
    // a controller restart.
    let (network_id, initiator, responder) = match (&offer, state.grants.get(&session_hex)) {
        (Some(offer), _) => (offer.network_id, offer.initiator, offer.responder),
        (None, Some(grant)) => (grant.network_id, grant.initiator, grant.responder),
        (None, None) => {
            return Err(ApiError::not_found(
                "connection offer or relay grant not found or expired",
            ))
        }
    };
    if network_id != request.body.network_id
        || (initiator != request.device_id && responder != request.device_id)
    {
        return Err(ApiError::from_mesh(MeshError::new(
            ErrorCode::NetworkUnauthorized,
        )));
    }
    let lower = initiator.min(responder);
    let slot = if request.device_id == lower { 0 } else { 1 };
    let (grant_network, grant_session, grant_token, grant_generation, grant_expires) =
        match state.grants.get_mut(&session_hex) {
            Some(existing) => {
                if existing.expires_at_ms <= now
                    || existing.expires_at_ms.saturating_sub(now) <= ticket_ttl_ms / 2
                {
                    existing.expires_at_ms = now.saturating_add(ticket_ttl_ms);
                    existing.generation = existing.generation.saturating_add(1);
                }
                (
                    existing.network_id,
                    existing.session_id,
                    existing.token.clone(),
                    existing.generation,
                    existing.expires_at_ms,
                )
            }
            None => {
                let grant = RelayGrant {
                    network_id,
                    session_id: request.body.session_id,
                    token: random_token_hex(),
                    generation: 1,
                    expires_at_ms: now.saturating_add(ticket_ttl_ms),
                    initiator,
                    responder,
                };
                let summary = (
                    grant.network_id,
                    grant.session_id,
                    grant.token.clone(),
                    grant.generation,
                    grant.expires_at_ms,
                );
                state.grants.insert(session_hex, grant);
                summary
            }
        };
    controller.save(&state).map_err(ApiError::from_mesh)?;
    let body = RelayTicketBody {
        version: meshvia_connect::wire::P1_WIRE_VERSION,
        network_id: grant_network,
        session_id: grant_session,
        relay_token: grant_token,
        relay_endpoint: controller.relay_endpoint.clone(),
        relay_wss_url: wss_url,
        device_id: request.device_id,
        device_public: member.device.identity_public.clone(),
        slot,
        expires_at_ms: grant_expires,
        ticket_generation: grant_generation,
    };
    let ticket = controller.signed(
        meshvia_connect::wire::CONTROLLER_KIND_RELAY_TICKET,
        ticket_ttl_ms,
        body,
    )?;
    Ok(Json(RelayTicketResponse { ticket }))
}

// ---------------------------------------------------------------------------
// Exit-node control plane
// ---------------------------------------------------------------------------

fn exit_api_error(error: exit_contract::ExitNodeError) -> ApiError {
    match error {
        exit_contract::ExitNodeError::Signature
        | exit_contract::ExitNodeError::GrantSignature
        | exit_contract::ExitNodeError::RevocationSignature => ApiError::from_mesh(
            MeshError::with_context(ErrorCode::InvalidSignature, error.to_string()),
        ),
        exit_contract::ExitNodeError::Revoked => ApiError::from_mesh(MeshError::with_context(
            ErrorCode::DeviceRevoked,
            error.to_string(),
        )),
        other => ApiError::from_mesh(other.to_mesh_error()),
    }
}

fn exit_reason(reason: &str) -> Result<String, ApiError> {
    let reason = reason.trim();
    if reason.is_empty() || reason.chars().count() > 256 || reason.chars().any(char::is_control) {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "exit-node reason must be 1..=256 characters",
        )));
    }
    Ok(reason.to_owned())
}

fn exit_audit(
    state: &mut PersistedState,
    actor: DeviceId,
    network: NetworkId,
    action: &str,
    egress: Option<String>,
    consumer: Option<DeviceId>,
    result: &str,
) {
    state.exit_audit.push(exit::ExitNodeAuditRecord {
        at_ms: now_ms(),
        network_id: network,
        actor_device_id: actor,
        action: action.to_owned(),
        egress_id: egress,
        consumer_device_id: consumer,
        result: result.to_owned(),
    });
    if state.exit_audit.len() > exit::MAX_EXIT_AUDIT_RECORDS {
        let excess = state.exit_audit.len() - exit::MAX_EXIT_AUDIT_RECORDS;
        state.exit_audit.drain(0..excess);
    }
}

fn exit_grant_status(
    grant: &StoredExitGrant,
    node: Option<&StoredExitNode>,
    now: u64,
) -> exit::ExitGrantStatus {
    match grant.status {
        exit::ExitGrantStatus::Revoked | exit::ExitGrantStatus::Withdrawn => return grant.status,
        exit::ExitGrantStatus::Expired => return exit::ExitGrantStatus::Expired,
        exit::ExitGrantStatus::Active => {}
    }
    if node.is_some_and(|node| node.withdrawn) {
        return exit::ExitGrantStatus::Withdrawn;
    }
    if now > grant.expires_at_ms {
        return exit::ExitGrantStatus::Expired;
    }
    if node.is_some_and(|node| grant.generation < node.advertisement.body.generation) {
        return exit::ExitGrantStatus::Expired;
    }
    exit::ExitGrantStatus::Active
}

fn exit_application_status(
    application: &StoredExitApplication,
    node: Option<&StoredExitNode>,
    grant: Option<&StoredExitGrant>,
    now: u64,
) -> exit::ExitApplicationStatus {
    match application.status {
        exit::ExitApplicationStatus::Denied
        | exit::ExitApplicationStatus::Revoked
        | exit::ExitApplicationStatus::Withdrawn => return application.status,
        exit::ExitApplicationStatus::Pending => {
            if node.is_some_and(|node| node.withdrawn) {
                return exit::ExitApplicationStatus::Withdrawn;
            }
            if node.is_some_and(|node| now > node.advertisement.body.expires_at_ms)
                || node
                    .is_some_and(|node| application.generation < node.advertisement.body.generation)
            {
                return exit::ExitApplicationStatus::Expired;
            }
            return exit::ExitApplicationStatus::Pending;
        }
        exit::ExitApplicationStatus::Approved => {}
        exit::ExitApplicationStatus::Expired => return exit::ExitApplicationStatus::Expired,
    }
    match grant.map(|grant| exit_grant_status(grant, node, now)) {
        Some(exit::ExitGrantStatus::Active) => exit::ExitApplicationStatus::Approved,
        Some(exit::ExitGrantStatus::Revoked) => exit::ExitApplicationStatus::Revoked,
        Some(exit::ExitGrantStatus::Withdrawn) => exit::ExitApplicationStatus::Withdrawn,
        Some(exit::ExitGrantStatus::Expired) => exit::ExitApplicationStatus::Expired,
        None => exit::ExitApplicationStatus::Expired,
    }
}

fn exit_application_view(
    state: &PersistedState,
    application: &StoredExitApplication,
    now: u64,
) -> exit::ExitNodeApplicationView {
    let node = state.exit_nodes.get(&application.egress_id);
    let grant = application
        .grant_id
        .as_ref()
        .and_then(|id| state.exit_grants.get(id));
    exit::ExitNodeApplicationView {
        application_id: application.application_id.clone(),
        network_id: application.network_id,
        egress_id: application.egress_id.clone(),
        provider_device_id: application.provider_device_id,
        consumer_device_id: application.consumer_device_id,
        status: exit_application_status(application, node, grant, now),
        requested_at_ms: application.requested_at_ms,
        decided_at_ms: application.decided_at_ms,
        generation: application.generation,
        grant_id: application.grant_id.clone(),
        consumer_ipv4: application.consumer_ipv4,
        consumer_ipv6: application.consumer_ipv6,
        reason: application.reason.clone(),
    }
}

fn exit_grant_view(
    state: &PersistedState,
    grant: &StoredExitGrant,
    now: u64,
) -> exit::ExitNodeGrantView {
    let node = state.exit_nodes.get(&grant.egress_id);
    exit::ExitNodeGrantView {
        grant_id: grant.grant_id.clone(),
        application_id: grant.application_id.clone(),
        network_id: grant.network_id,
        egress_id: grant.egress_id.clone(),
        provider_device_id: grant.provider_device_id,
        consumer_device_id: grant.consumer_device_id,
        generation: grant.generation,
        grant_generation: grant.grant_generation,
        issued_at_ms: grant.issued_at_ms,
        expires_at_ms: grant.expires_at_ms,
        status: exit_grant_status(grant, node, now),
        revoked_at_ms: grant.revoked_at_ms,
        reason: grant.reason.clone(),
        grant: grant.grant.clone(),
        revocation: grant.revocation.clone(),
    }
}

fn exit_node_view(
    _state: &PersistedState,
    node: &StoredExitNode,
    now: u64,
) -> exit::ExitNodeAdvertisementView {
    let capabilities = &node.advertisement.body.capabilities;
    exit::ExitNodeAdvertisementView {
        egress_id: node.egress_id.clone(),
        network_id: node.network_id,
        provider_device_id: node.provider_device_id,
        advertisement: node.advertisement.clone(),
        remote_type: exit::RemoteExitType::from_egress(&capabilities.egress),
        availability: exit::ExitNodeAvailability::from_advertisement(
            capabilities,
            node.withdrawn,
            node.advertisement.body.expires_at_ms,
            now,
        ),
        received_at_ms: node.received_at_ms,
        withdrawn: node.withdrawn,
        revocation: node.revocation.clone(),
    }
}

fn ensure_exit_capacity(state: &PersistedState, network: NetworkId) -> Result<(), ApiError> {
    if state
        .exit_nodes
        .values()
        .filter(|node| node.network_id == network)
        .count()
        >= exit::MAX_EXIT_NODES_PER_NETWORK
    {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::BufferPoolExhausted,
            "exit-node advertisement limit reached for this network",
        )));
    }
    if state
        .exit_applications
        .values()
        .filter(|application| application.network_id == network)
        .count()
        >= exit::MAX_EXIT_APPLICATIONS_PER_NETWORK
    {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::BufferPoolExhausted,
            "exit-node application limit reached for this network",
        )));
    }
    Ok(())
}

fn find_egress<'a>(
    state: &'a PersistedState,
    network: NetworkId,
    egress_id: &str,
) -> Result<&'a StoredExitNode, ApiError> {
    state
        .exit_nodes
        .get(egress_id)
        .filter(|node| node.network_id == network)
        .ok_or_else(|| ApiError::not_found("exit node not found"))
}

/// Same-offer comparison for a same-generation advertisement refresh. The
/// validity window and signature are allowed to change; every field that
/// defines what the provider offers is not.
fn same_advertisement_offer(
    left: &exit_contract::ExitNodeAdvertisementBody,
    right: &exit_contract::ExitNodeAdvertisementBody,
) -> bool {
    left.version == right.version
        && left.network_id == right.network_id
        && left.device_id == right.device_id
        && left.generation == right.generation
        && left.display_name == right.display_name
        && left.capabilities == right.capabilities
        && left.route_scope == right.route_scope
        && left.dns_servers == right.dns_servers
        && left.mtu == right.mtu
}

async fn exit_publish(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<exit::PublishExitNodeRequest>>,
) -> Result<Json<SignedByController<exit::ExitNodePublishResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let network_id = request.body.network_id;
    verified_member(&controller, &state, &request, network_id, false)?;
    prune_exit_state(&mut state);
    let now = now_ms();
    let advertisement = request.body.advertisement.clone();
    advertisement.verify(now).map_err(exit_api_error)?;
    if advertisement.body.network_id != network_id
        || advertisement.body.device_id != request.device_id
    {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidSignature,
            "advertisement does not belong to the requesting device and network",
        )));
    }
    let egress_id = exit::egress_id(network_id, request.device_id);
    let body = if let Some(existing) = state.exit_nodes.get(&egress_id) {
        if advertisement.body.generation < existing.advertisement.body.generation {
            return Err(ApiError::from_mesh(MeshError::with_context(
                ErrorCode::StaleGeneration,
                "exit-node advertisement generation is stale",
            )));
        }
        if advertisement.body.generation == existing.advertisement.body.generation {
            if advertisement == existing.advertisement {
                exit::ExitNodePublishResponse {
                    network_id,
                    egress_id: egress_id.clone(),
                    advertisement: existing.advertisement.clone(),
                    availability: exit::ExitNodeAvailability::from_advertisement(
                        &existing.advertisement.body.capabilities,
                        existing.withdrawn,
                        existing.advertisement.body.expires_at_ms,
                        now,
                    ),
                    received_at_ms: existing.received_at_ms,
                }
            } else if same_advertisement_offer(&advertisement.body, &existing.advertisement.body)
                && advertisement.body.expires_at_ms >= existing.advertisement.body.expires_at_ms
            {
                // A provider may extend the validity window of the same offer
                // without changing its generation. This must not supersede
                // grants: the scope, capabilities, egress and display name are
                // unchanged, so existing consumers keep their authorization.
                let received_at_ms = now;
                let availability = exit::ExitNodeAvailability::from_advertisement(
                    &advertisement.body.capabilities,
                    false,
                    advertisement.body.expires_at_ms,
                    now,
                );
                state.exit_nodes.insert(
                    egress_id.clone(),
                    StoredExitNode {
                        network_id,
                        provider_device_id: request.device_id,
                        egress_id: egress_id.clone(),
                        advertisement: advertisement.clone(),
                        received_at_ms,
                        withdrawn: false,
                        revocation: None,
                    },
                );
                exit_audit(
                    &mut state,
                    request.device_id,
                    network_id,
                    "publish",
                    Some(egress_id.clone()),
                    None,
                    "accepted",
                );
                exit::ExitNodePublishResponse {
                    network_id,
                    egress_id: egress_id.clone(),
                    advertisement,
                    availability,
                    received_at_ms,
                }
            } else {
                return Err(ApiError::from_mesh(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "the same advertisement generation was published with different content",
                )));
            }
        } else {
            ensure_exit_capacity(&state, network_id)?;
            // A new generation supersedes every grant tied to the old one.
            for grant in state.exit_grants.values_mut().filter(|grant| {
                grant.egress_id == egress_id && grant.status == exit::ExitGrantStatus::Active
            }) {
                grant.status = exit::ExitGrantStatus::Revoked;
                grant.revoked_at_ms = Some(now);
                grant.reason = Some("advertisement generation changed".to_owned());
                grant.revocation = Some(controller.signed(
                    exit_contract::EXIT_NODE_GRANT_REVOCATION_KIND,
                    meshvia_connect::control::RESPONSE_TTL_MS,
                    exit_contract::ExitNodeGrantRevocationBody {
                        network_id,
                        exit_node_device_id: grant.provider_device_id,
                        grantee_device_id: grant.consumer_device_id,
                        grant_id: grant.grant_id.clone(),
                        reason: "advertisement generation changed".to_owned(),
                    },
                )?);
            }
            state.exit_nodes.insert(
                egress_id.clone(),
                StoredExitNode {
                    network_id,
                    provider_device_id: request.device_id,
                    egress_id: egress_id.clone(),
                    advertisement: advertisement.clone(),
                    received_at_ms: now,
                    withdrawn: false,
                    revocation: None,
                },
            );
            exit_audit(
                &mut state,
                request.device_id,
                network_id,
                "publish",
                Some(egress_id.clone()),
                None,
                "accepted",
            );
            exit::ExitNodePublishResponse {
                network_id,
                egress_id: egress_id.clone(),
                availability: exit::ExitNodeAvailability::from_advertisement(
                    &advertisement.body.capabilities,
                    false,
                    advertisement.body.expires_at_ms,
                    now,
                ),
                advertisement,
                received_at_ms: now,
            }
        }
    } else {
        ensure_exit_capacity(&state, network_id)?;
        state.exit_nodes.insert(
            egress_id.clone(),
            StoredExitNode {
                network_id,
                provider_device_id: request.device_id,
                egress_id: egress_id.clone(),
                advertisement: advertisement.clone(),
                received_at_ms: now,
                withdrawn: false,
                revocation: None,
            },
        );
        exit_audit(
            &mut state,
            request.device_id,
            network_id,
            "publish",
            Some(egress_id.clone()),
            None,
            "accepted",
        );
        exit::ExitNodePublishResponse {
            network_id,
            egress_id: egress_id.clone(),
            availability: exit::ExitNodeAvailability::from_advertisement(
                &advertisement.body.capabilities,
                false,
                advertisement.body.expires_at_ms,
                now,
            ),
            advertisement,
            received_at_ms: now,
        }
    };
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    Ok(Json(controller.signed(
        exit::EXIT_NODE_KIND_PUBLISH,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn exit_withdraw(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<exit::WithdrawExitNodeRequest>>,
) -> Result<Json<SignedByController<exit::ExitNodeWithdrawResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let network_id = request.body.network_id;
    verified_member(&controller, &state, &request, network_id, false)?;
    let reason = exit_reason(&request.body.reason)?;
    let node = find_egress(&state, network_id, &request.body.egress_id)?;
    if node.provider_device_id != request.device_id {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "only the exit provider can withdraw this advertisement",
            ),
        ));
    }
    let node = node.clone();
    let revocation = if node.withdrawn {
        node.revocation.clone().ok_or_else(|| {
            ApiError::from_mesh(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "withdrawn exit node has no revocation",
            ))
        })?
    } else {
        controller.signed(
            exit_contract::EXIT_NODE_REVOCATION_KIND,
            meshvia_connect::control::RESPONSE_TTL_MS,
            exit_contract::ExitNodeRevocationBody {
                network_id,
                exit_node_device_id: node.provider_device_id,
                revokes_through_generation: node.advertisement.body.generation,
                reason: reason.clone(),
            },
        )?
    };
    {
        let stored = state
            .exit_nodes
            .get_mut(&request.body.egress_id)
            .expect("exit node was checked above");
        stored.withdrawn = true;
        stored.revocation = Some(revocation.clone());
    }
    for grant in state
        .exit_grants
        .values_mut()
        .filter(|grant| grant.egress_id == request.body.egress_id)
    {
        if grant.status == exit::ExitGrantStatus::Active {
            grant.status = exit::ExitGrantStatus::Withdrawn;
            grant.revoked_at_ms = Some(now_ms());
            grant.reason = Some(reason.clone());
        }
    }
    exit_audit(
        &mut state,
        request.device_id,
        network_id,
        "withdraw",
        Some(request.body.egress_id.clone()),
        None,
        "accepted",
    );
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    Ok(Json(controller.signed(
        exit::EXIT_NODE_KIND_WITHDRAW,
        meshvia_connect::control::RESPONSE_TTL_MS,
        exit::ExitNodeWithdrawResponse {
            network_id,
            egress_id: request.body.egress_id.clone(),
            revocation,
        },
    )?))
}

async fn exit_list(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<exit::ListExitNodesRequest>>,
) -> Result<Json<SignedByController<exit::ExitNodeListResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let network_id = request.body.network_id;
    verified_member(&controller, &state, &request, network_id, false)?;
    prune_exit_state(&mut state);
    let now = now_ms();
    let mut nodes: Vec<_> = state
        .exit_nodes
        .values()
        .filter(|node| node.network_id == network_id)
        .map(|node| exit_node_view(&state, node, now))
        .collect();
    nodes.sort_by(|left, right| left.egress_id.cmp(&right.egress_id));
    let mut my_applications: Vec<_> = state
        .exit_applications
        .values()
        .filter(|application| {
            application.network_id == network_id
                && application.consumer_device_id == request.device_id
        })
        .map(|application| exit_application_view(&state, application, now))
        .collect();
    my_applications.sort_by_key(|left| std::cmp::Reverse(left.requested_at_ms));
    let mut my_grants: Vec<_> = state
        .exit_grants
        .values()
        .filter(|grant| {
            grant.network_id == network_id && grant.consumer_device_id == request.device_id
        })
        .map(|grant| exit_grant_view(&state, grant, now))
        .collect();
    my_grants.sort_by_key(|left| std::cmp::Reverse(left.issued_at_ms));
    Ok(Json(controller.signed(
        exit::EXIT_NODE_KIND_LIST,
        meshvia_connect::control::RESPONSE_TTL_MS,
        exit::ExitNodeListResponse {
            network_id,
            nodes,
            my_applications,
            my_grants,
            server_time_ms: now,
        },
    )?))
}

async fn exit_get(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<exit::GetExitNodeRequest>>,
) -> Result<Json<SignedByController<exit::ExitNodeGetResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let network_id = request.body.network_id;
    verified_member(&controller, &state, &request, network_id, false)?;
    prune_exit_state(&mut state);
    let now = now_ms();
    let node = find_egress(&state, network_id, &request.body.egress_id)?;
    let my_application = state
        .exit_applications
        .values()
        .filter(|application| {
            application.network_id == network_id
                && application.egress_id == request.body.egress_id
                && application.consumer_device_id == request.device_id
        })
        .max_by_key(|application| application.requested_at_ms)
        .map(|application| exit_application_view(&state, application, now));
    let my_grant = state
        .exit_grants
        .values()
        .filter(|grant| {
            grant.network_id == network_id
                && grant.egress_id == request.body.egress_id
                && grant.consumer_device_id == request.device_id
        })
        .max_by_key(|grant| grant.issued_at_ms)
        .map(|grant| exit_grant_view(&state, grant, now));
    Ok(Json(controller.signed(
        exit::EXIT_NODE_KIND_GET,
        meshvia_connect::control::RESPONSE_TTL_MS,
        exit::ExitNodeGetResponse {
            network_id,
            node: exit_node_view(&state, node, now),
            my_application,
            my_grant,
            server_time_ms: now,
        },
    )?))
}

async fn exit_request(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<exit::RequestExitNodeRequest>>,
) -> Result<Json<SignedByController<exit::ExitNodeApplicationResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let network_id = request.body.network_id;
    verified_member(&controller, &state, &request, network_id, false)?;
    prune_exit_state(&mut state);
    let now = now_ms();
    let node = find_egress(&state, network_id, &request.body.egress_id)?.clone();
    if node.provider_device_id == request.device_id {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "the provider cannot consume its own exit node",
        )));
    }
    if node.withdrawn || now > node.advertisement.body.expires_at_ms {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "exit-node advertisement is withdrawn or expired",
        )));
    }
    exit::valid_consumer_addresses(request.body.consumer_ipv4, request.body.consumer_ipv6)
        .map_err(ApiError::from_mesh)?;
    let capabilities = &node.advertisement.body.capabilities;
    if request.body.consumer_ipv4.is_some() && !capabilities.ipv4 {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "exit node does not advertise IPv4",
        )));
    }
    if request.body.consumer_ipv6.is_some() && !capabilities.ipv6 {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "exit node does not advertise IPv6",
        )));
    }
    let existing_pending = state.exit_applications.values().find(|application| {
        application.network_id == network_id
            && application.egress_id == request.body.egress_id
            && application.consumer_device_id == request.device_id
            && application.status == exit::ExitApplicationStatus::Pending
    });
    let existing_active_grant = state.exit_grants.values().find(|grant| {
        grant.network_id == network_id
            && grant.egress_id == request.body.egress_id
            && grant.consumer_device_id == request.device_id
            && exit_grant_status(grant, Some(&node), now) == exit::ExitGrantStatus::Active
    });
    let body = if let Some(application) = existing_pending {
        exit::ExitNodeApplicationResponse {
            network_id,
            application: exit_application_view(&state, application, now),
            server_time_ms: now,
        }
    } else if let Some(grant) = existing_active_grant {
        let application = state
            .exit_applications
            .get(&grant.application_id)
            .ok_or_else(|| {
                ApiError::from_mesh(MeshError::with_context(
                    ErrorCode::InternalError,
                    "active exit grant has no application",
                ))
            })?;
        exit::ExitNodeApplicationResponse {
            network_id,
            application: exit_application_view(&state, application, now),
            server_time_ms: now,
        }
    } else {
        ensure_exit_capacity(&state, network_id)?;
        let application_id = random_id();
        let application = StoredExitApplication {
            application_id: application_id.clone(),
            network_id,
            egress_id: request.body.egress_id.clone(),
            provider_device_id: node.provider_device_id,
            consumer_device_id: request.device_id,
            status: exit::ExitApplicationStatus::Pending,
            requested_at_ms: now,
            decided_at_ms: None,
            generation: node.advertisement.body.generation,
            grant_id: None,
            consumer_ipv4: request.body.consumer_ipv4,
            consumer_ipv6: request.body.consumer_ipv6,
            reason: None,
        };
        exit_audit(
            &mut state,
            request.device_id,
            network_id,
            "request",
            Some(request.body.egress_id.clone()),
            Some(request.device_id),
            "pending",
        );
        state
            .exit_applications
            .insert(application_id.clone(), application.clone());
        exit::ExitNodeApplicationResponse {
            network_id,
            application: exit_application_view(&state, &application, now),
            server_time_ms: now,
        }
    };
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    Ok(Json(controller.signed(
        exit::EXIT_NODE_KIND_REQUEST,
        meshvia_connect::control::RESPONSE_TTL_MS,
        body,
    )?))
}

async fn exit_approve(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<exit::ApproveExitNodeRequest>>,
) -> Result<Json<SignedByController<exit::ExitNodeApprovalResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let network_id = request.body.network_id;
    verified_member(&controller, &state, &request, network_id, true)?;
    prune_exit_state(&mut state);
    let now = now_ms();
    let application = state
        .exit_applications
        .get(&request.body.application_id)
        .filter(|application| application.network_id == network_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("exit-node application not found"))?;
    if application.status == exit::ExitApplicationStatus::Denied
        || application.status == exit::ExitApplicationStatus::Revoked
        || application.status == exit::ExitApplicationStatus::Withdrawn
    {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidStateTransition,
            "exit-node application is not pending",
        )));
    }
    let node = find_egress(&state, network_id, &application.egress_id)?.clone();
    if node.withdrawn || now > node.advertisement.body.expires_at_ms {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "exit-node advertisement is withdrawn or expired",
        )));
    }
    if application.generation != node.advertisement.body.generation {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::StaleGeneration,
            "exit-node application targets an older advertisement generation",
        )));
    }
    if application.status == exit::ExitApplicationStatus::Approved {
        if let Some(grant) = application
            .grant_id
            .as_ref()
            .and_then(|id| state.exit_grants.get(id))
            .filter(|grant| {
                exit_grant_status(grant, Some(&node), now) == exit::ExitGrantStatus::Active
            })
        {
            let body = exit::ExitNodeApprovalResponse {
                network_id,
                application: exit_application_view(&state, &application, now),
                grant: grant.grant.clone(),
                server_time_ms: now,
            };
            return Ok(Json(controller.signed(
                exit::EXIT_NODE_KIND_APPROVE,
                meshvia_connect::control::RESPONSE_TTL_MS,
                body,
            )?));
        }
    }
    // Revoke any other active grant for this consumer/egress before issuing a
    // new one. An old grant must not be replayed after re-approval.
    for grant in state.exit_grants.values_mut().filter(|grant| {
        grant.network_id == network_id
            && grant.egress_id == application.egress_id
            && grant.consumer_device_id == application.consumer_device_id
            && grant.status == exit::ExitGrantStatus::Active
    }) {
        grant.status = exit::ExitGrantStatus::Revoked;
        grant.revoked_at_ms = Some(now);
        grant.reason = Some("replaced by a new approval".to_owned());
        grant.revocation = Some(controller.signed(
            exit_contract::EXIT_NODE_GRANT_REVOCATION_KIND,
            meshvia_connect::control::RESPONSE_TTL_MS,
            exit_contract::ExitNodeGrantRevocationBody {
                network_id,
                exit_node_device_id: grant.provider_device_id,
                grantee_device_id: grant.consumer_device_id,
                grant_id: grant.grant_id.clone(),
                reason: "replaced by a new approval".to_owned(),
            },
        )?);
    }
    let ttl_ms = request
        .body
        .ttl_ms
        .unwrap_or_else(|| controller.exit_grant_ttl_ms())
        .clamp(1_000, exit::MAX_EXIT_GRANT_TTL_MS);
    let grant_id = random_id();
    let body = exit_contract::ExitNodeGrantBody {
        network_id,
        exit_node_device_id: node.provider_device_id,
        grantee_device_id: application.consumer_device_id,
        grant_id: grant_id.clone(),
        application_id: application.application_id.clone(),
        generation: application.generation,
        grant_generation: 1,
        route_scope: node.advertisement.body.route_scope.clone(),
        egress: node.advertisement.body.capabilities.egress.clone(),
        dns_servers: node.advertisement.body.dns_servers.clone(),
        consumer_ipv4: application.consumer_ipv4,
        consumer_ipv6: application.consumer_ipv6,
        allow_tcp: node.advertisement.body.capabilities.tcp,
        allow_udp: node.advertisement.body.capabilities.udp,
        allow_icmp: node.advertisement.body.capabilities.icmp,
    };
    let grant = controller.signed(exit_contract::EXIT_NODE_GRANT_KIND, ttl_ms, body)?;
    let stored = StoredExitGrant {
        grant_id: grant_id.clone(),
        application_id: application.application_id.clone(),
        network_id,
        egress_id: application.egress_id.clone(),
        provider_device_id: node.provider_device_id,
        consumer_device_id: application.consumer_device_id,
        generation: application.generation,
        grant_generation: 1,
        ttl_ms,
        issued_at_ms: grant.issued_at_ms,
        expires_at_ms: grant.expires_at_ms,
        status: exit::ExitGrantStatus::Active,
        revoked_at_ms: None,
        reason: None,
        grant: grant.clone(),
        revocation: None,
    };
    state.exit_grants.insert(grant_id.clone(), stored);
    if let Some(application) = state
        .exit_applications
        .get_mut(&request.body.application_id)
    {
        application.status = exit::ExitApplicationStatus::Approved;
        application.decided_at_ms = Some(now);
        application.grant_id = Some(grant_id.clone());
        application.reason = None;
    }
    exit_audit(
        &mut state,
        request.device_id,
        network_id,
        "approve",
        Some(application.egress_id.clone()),
        Some(application.consumer_device_id),
        "approved",
    );
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    let application = state
        .exit_applications
        .get(&request.body.application_id)
        .expect("application exists");
    Ok(Json(controller.signed(
        exit::EXIT_NODE_KIND_APPROVE,
        meshvia_connect::control::RESPONSE_TTL_MS,
        exit::ExitNodeApprovalResponse {
            network_id,
            application: exit_application_view(&state, application, now),
            grant,
            server_time_ms: now,
        },
    )?))
}

async fn exit_deny(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<exit::DenyExitNodeRequest>>,
) -> Result<Json<SignedByController<exit::ExitNodeAck>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let network_id = request.body.network_id;
    verified_member(&controller, &state, &request, network_id, true)?;
    let reason = exit_reason(&request.body.reason)?;
    let (egress_id, consumer_device_id) = {
        let application = state
            .exit_applications
            .get_mut(&request.body.application_id)
            .filter(|application| application.network_id == network_id)
            .ok_or_else(|| ApiError::not_found("exit-node application not found"))?;
        if application.status == exit::ExitApplicationStatus::Approved
            || application.status == exit::ExitApplicationStatus::Revoked
            || application.status == exit::ExitApplicationStatus::Withdrawn
        {
            return Err(ApiError::from_mesh(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "only a pending application can be denied",
            )));
        }
        application.status = exit::ExitApplicationStatus::Denied;
        application.decided_at_ms = Some(now_ms());
        application.reason = Some(reason);
        (
            application.egress_id.clone(),
            application.consumer_device_id,
        )
    };
    exit_audit(
        &mut state,
        request.device_id,
        network_id,
        "deny",
        Some(egress_id),
        Some(consumer_device_id),
        "denied",
    );
    controller.save(&state).map_err(ApiError::from_mesh)?;
    controller.notify_change();
    Ok(Json(controller.signed(
        exit::EXIT_NODE_KIND_DENY,
        meshvia_connect::control::RESPONSE_TTL_MS,
        exit::ExitNodeAck {
            network_id,
            application_id: Some(request.body.application_id),
            grant_id: None,
            status: "denied".to_owned(),
            server_time_ms: now_ms(),
        },
    )?))
}

async fn exit_revoke(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<exit::RevokeExitNodeRequest>>,
) -> Result<Json<SignedByController<exit::ExitNodeAck>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let network_id = request.body.network_id;
    let (_network, member) = verified_member(&controller, &state, &request, network_id, false)?;
    let reason = exit_reason(&request.body.reason)?;
    let grant = state
        .exit_grants
        .get(&request.body.grant_id)
        .filter(|grant| grant.network_id == network_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("exit-node grant not found"))?;
    let allowed = member.role == "admin"
        || request.device_id == grant.provider_device_id
        || request.device_id == grant.consumer_device_id;
    if !allowed {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "only an administrator, the provider or the grantee can revoke this grant",
            ),
        ));
    }
    if grant.status != exit::ExitGrantStatus::Revoked {
        let revocation = controller.signed(
            exit_contract::EXIT_NODE_GRANT_REVOCATION_KIND,
            meshvia_connect::control::RESPONSE_TTL_MS,
            exit_contract::ExitNodeGrantRevocationBody {
                network_id,
                exit_node_device_id: grant.provider_device_id,
                grantee_device_id: grant.consumer_device_id,
                grant_id: grant.grant_id.clone(),
                reason: reason.clone(),
            },
        )?;
        if let Some(stored) = state.exit_grants.get_mut(&request.body.grant_id) {
            stored.status = exit::ExitGrantStatus::Revoked;
            stored.revoked_at_ms = Some(now_ms());
            stored.reason = Some(reason.clone());
            stored.revocation = Some(revocation);
        }
        if let Some(application) = state.exit_applications.get_mut(&grant.application_id) {
            application.status = exit::ExitApplicationStatus::Revoked;
            application.reason = Some(reason);
        }
        exit_audit(
            &mut state,
            request.device_id,
            network_id,
            "revoke",
            Some(grant.egress_id.clone()),
            Some(grant.consumer_device_id),
            "revoked",
        );
        controller.save(&state).map_err(ApiError::from_mesh)?;
        controller.notify_change();
    }
    Ok(Json(controller.signed(
        exit::EXIT_NODE_KIND_REVOKE,
        meshvia_connect::control::RESPONSE_TTL_MS,
        exit::ExitNodeAck {
            network_id,
            application_id: Some(grant.application_id),
            grant_id: Some(grant.grant_id),
            status: "revoked".to_owned(),
            server_time_ms: now_ms(),
        },
    )?))
}

/// Extend an active grant. This endpoint never revives a revoked, withdrawn
/// or expired grant: it either mints a strictly newer issuance of the same
/// grant id or returns the current grant when the caller is one generation
/// behind (its earlier renewal response was lost, or it is the other side of
/// the same grant). The helper still requires a strictly newer generation, so
/// a late older response cannot replace newer state.
async fn exit_renew(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<exit::RenewExitNodeRequest>>,
) -> Result<Json<SignedByController<exit::ExitNodeRenewalResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let network_id = request.body.network_id;
    let (_network, member) = verified_member(&controller, &state, &request, network_id, false)?;
    prune_exit_state(&mut state);
    let now = now_ms();
    let stored = state
        .exit_grants
        .get(&request.body.grant_id)
        .filter(|grant| grant.network_id == network_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("exit-node grant not found"))?;
    let allowed = member.role == "admin"
        || request.device_id == stored.provider_device_id
        || request.device_id == stored.consumer_device_id;
    if !allowed {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "only an administrator, the provider or the grantee can renew this grant",
            ),
        ));
    }
    let node = state
        .exit_nodes
        .get(&stored.egress_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("exit-node advertisement not found"))?;
    let status = exit_grant_status(&stored, Some(&node), now);
    if status != exit::ExitGrantStatus::Active {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidStateTransition,
            format!("exit-node grant is {status:?} and cannot be renewed"),
        )));
    }
    if now > node.advertisement.body.expires_at_ms {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "exit-node advertisement expired; republish before renewing",
        )));
    }
    if node.advertisement.body.generation != stored.generation {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::StaleGeneration,
            "exit-node grant targets an older advertisement generation",
        )));
    }
    if request.body.grant_generation > stored.grant_generation {
        return Err(ApiError::from_mesh(MeshError::with_context(
            ErrorCode::StaleGeneration,
            "renewal claims a newer grant generation than the controller holds",
        )));
    }
    let grant = if request.body.grant_generation < stored.grant_generation {
        // Catch-up only: no time extension and no state change.
        stored.grant.clone()
    } else {
        let next_generation = stored.grant_generation.saturating_add(1);
        let ttl_ms = if stored.ttl_ms > 0 {
            stored.ttl_ms
        } else {
            stored.expires_at_ms.saturating_sub(stored.issued_at_ms)
        }
        .clamp(1_000, exit::MAX_EXIT_GRANT_TTL_MS);
        let mut body = stored.grant.body.clone();
        body.grant_generation = next_generation;
        let grant = controller.signed(exit_contract::EXIT_NODE_GRANT_KIND, ttl_ms, body)?;
        if let Some(current) = state.exit_grants.get_mut(&request.body.grant_id) {
            current.grant_generation = next_generation;
            current.issued_at_ms = grant.issued_at_ms;
            current.expires_at_ms = grant.expires_at_ms;
            current.ttl_ms = ttl_ms;
            current.grant = grant.clone();
        }
        exit_audit(
            &mut state,
            request.device_id,
            network_id,
            "renew",
            Some(stored.egress_id.clone()),
            Some(stored.consumer_device_id),
            "renewed",
        );
        controller.save(&state).map_err(ApiError::from_mesh)?;
        controller.notify_change();
        grant
    };
    Ok(Json(controller.signed(
        exit::EXIT_NODE_KIND_RENEW,
        meshvia_connect::control::RESPONSE_TTL_MS,
        exit::ExitNodeRenewalResponse {
            network_id,
            grant,
            server_time_ms: now,
        },
    )?))
}

async fn exit_status(
    State(controller): State<Arc<Controller>>,
    Json(request): Json<SignedRequest<exit::ExitNodeStatusRequest>>,
) -> Result<Json<SignedByController<exit::ExitNodeStatusResponse>>, ApiError> {
    let mut state = controller
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let network_id = request.body.network_id;
    let (_network, member) = verified_member(&controller, &state, &request, network_id, false)?;
    prune_exit_state(&mut state);
    let now = now_ms();
    let is_admin = member.role == "admin";
    let mut nodes: Vec<_> = state
        .exit_nodes
        .values()
        .filter(|node| node.network_id == network_id)
        .map(|node| exit_node_view(&state, node, now))
        .collect();
    nodes.sort_by(|left, right| left.egress_id.cmp(&right.egress_id));
    let mut applications: Vec<_> = state
        .exit_applications
        .values()
        .filter(|application| application.network_id == network_id)
        .filter(|application| {
            is_admin
                || application.consumer_device_id == request.device_id
                || application.provider_device_id == request.device_id
        })
        .map(|application| exit_application_view(&state, application, now))
        .collect();
    applications.sort_by_key(|left| std::cmp::Reverse(left.requested_at_ms));
    let mut grants: Vec<_> = state
        .exit_grants
        .values()
        .filter(|grant| grant.network_id == network_id)
        .filter(|grant| {
            is_admin
                || grant.consumer_device_id == request.device_id
                || grant.provider_device_id == request.device_id
        })
        .map(|grant| exit_grant_view(&state, grant, now))
        .collect();
    grants.sort_by_key(|left| std::cmp::Reverse(left.issued_at_ms));
    Ok(Json(controller.signed(
        exit::EXIT_NODE_KIND_STATUS,
        meshvia_connect::control::RESPONSE_TTL_MS,
        exit::ExitNodeStatusResponse {
            network_id,
            nodes,
            applications,
            grants,
            server_time_ms: now,
        },
    )?))
}

fn load_or_create_controller_key(path: &Path) -> Result<SigningKey, MeshError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("creating {} failed: {error}", parent.display()),
            )
        })?;
    }
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let bytes = hex::decode(text.trim()).map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "controller key file is not valid hex",
                )
            })?;
            let bytes: [u8; 32] = bytes.try_into().map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "controller key must be 32 bytes",
                )
            })?;
            Ok(SigningKey::from_bytes(&bytes))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let key = SigningKey::generate(&mut meshvia_connect::os_rng());
            let encoded = hex::encode(key.to_bytes());
            std::fs::write(path, encoded).map_err(|error| {
                MeshError::with_context(
                    ErrorCode::IdentityStoreFailed,
                    format!("writing {} failed: {error}", path.display()),
                )
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
            Ok(key)
        }
        Err(error) => Err(MeshError::with_context(
            ErrorCode::IdentityStoreFailed,
            format!("reading {} failed: {error}", path.display()),
        )),
    }
}

pub fn print_controller_public(controller: &Controller) {
    println!(
        "controller_public={}",
        hex::encode(controller.controller_public)
    );
}
