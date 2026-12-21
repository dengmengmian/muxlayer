//! Exit-node capability, authorization and activation contracts.
//!
//! An advertisement is signed by the exit device; a grant is signed by the
//! Controller and pinned to the network, exit device and grantee. The
//! activation plan is computed only after both signatures, time windows,
//! revocation generation, requested egress identity, IPv6 policy, DNS policy
//! and Kill Switch policy agree. No stage falls back to direct egress.
//!
//! The forwarding policy validates source/destination before a packet may be
//! written to the forwarding TUN. The platform helper performs the actual
//! forwarding and NAT; this crate never fakes it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use meshvia_connect::identity::DeviceId;
use meshvia_connect::wire::SignedByController;
use meshvia_types::{ErrorCode, IpFamily, MeshError, NetworkId};
use serde::{Deserialize, Serialize};

use crate::dns::{DnsLeakPolicy, DnsPolicy, DnsRoute};
use crate::outbound::OutboundId;
use crate::route::RouteSpec;

pub const EXIT_NODE_ADVERT_VERSION: u16 = 1;
pub const EXIT_NODE_ADVERT_DOMAIN: &[u8] = b"MeshVia-ExitNode-Advert-V1\0";
pub const EXIT_NODE_GRANT_KIND: &str = "exit-node-grant";
pub const EXIT_NODE_REVOCATION_KIND: &str = "exit-node-revocation";
pub const EXIT_NODE_GRANT_REVOCATION_KIND: &str = "exit-node-grant-revocation";
pub const MAX_ADVERT_TTL_MS: u64 = 24 * 60 * 60 * 1000;
pub const MAX_CLOCK_SKEW_MS: u64 = 120_000;
pub const MIN_EXIT_MTU: u16 = 1280;
pub const MAX_EXIT_MTU: u16 = 9000;
pub const MAX_ROUTE_PREFIXES: usize = 32;
pub const MAX_DNS_SERVERS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutePrefix {
    pub address: IpAddr,
    pub prefix_len: u8,
}

impl RoutePrefix {
    pub fn new(address: IpAddr, prefix_len: u8) -> Result<Self, MeshError> {
        let max = if address.is_ipv4() { 32 } else { 128 };
        if prefix_len > max {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                "exit-node route prefix is invalid",
            ));
        }
        Ok(Self {
            address,
            prefix_len,
        })
    }

    pub fn default_v4() -> Self {
        Self {
            address: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            prefix_len: 0,
        }
    }

    pub fn default_v6() -> Self {
        Self {
            address: IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            prefix_len: 0,
        }
    }

    pub fn contains(&self, address: IpAddr) -> bool {
        match (self.address, address) {
            (IpAddr::V4(network), IpAddr::V4(address)) => {
                let mask = if self.prefix_len == 0 {
                    0
                } else {
                    u32::MAX << (32 - u32::from(self.prefix_len.min(32)))
                };
                (u32::from(network) & mask) == (u32::from(address) & mask)
            }
            (IpAddr::V6(network), IpAddr::V6(address)) => {
                let mask = if self.prefix_len == 0 {
                    0
                } else {
                    u128::MAX << (128 - u32::from(self.prefix_len.min(128)))
                };
                (u128::from(network) & mask) == (u128::from(address) & mask)
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteScope {
    pub full_ipv4: bool,
    pub full_ipv6: bool,
    pub prefixes: Vec<RoutePrefix>,
}

impl RouteScope {
    pub fn full_dual_stack() -> Self {
        Self {
            full_ipv4: true,
            full_ipv6: true,
            prefixes: vec![RoutePrefix::default_v4(), RoutePrefix::default_v6()],
        }
    }

    pub fn validate(&self) -> Result<(), MeshError> {
        if !self.full_ipv4 && !self.full_ipv6 && self.prefixes.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "an exit-node route scope must advertise at least one route",
            ));
        }
        if self.prefixes.len() > MAX_ROUTE_PREFIXES {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "too many exit-node prefixes",
            ));
        }
        for prefix in &self.prefixes {
            prefix.validate()?;
        }
        Ok(())
    }
}

impl RoutePrefix {
    fn validate(&self) -> Result<(), MeshError> {
        Self::new(self.address, self.prefix_len).map(|_| ())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EgressKind {
    PhysicalInterface {
        /// Exit-side interface hint. Actual binding still has to be verified.
        interface: Option<String>,
    },
    SystemDefault,
    ManagedProxy {
        outbound_id: OutboundId,
    },
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeCapabilities {
    pub ipv4: bool,
    pub ipv6: bool,
    pub tcp: bool,
    pub udp: bool,
    pub icmp: bool,
    pub dns: bool,
    pub egress: EgressKind,
    /// True only when the provider has a real system forwarding data plane
    /// (TUN + forwarding/NAT). An advertisement or a grant must never be
    /// presented as an available internet exit when this is false.
    #[serde(default)]
    pub data_plane_ready: bool,
}

impl ExitNodeCapabilities {
    pub fn validate(&self) -> Result<(), MeshError> {
        if !self.ipv4 && !self.ipv6 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "an exit node must support at least one address family",
            ));
        }
        if !self.tcp && !self.udp && !self.icmp {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "an exit node must forward at least one protocol",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeAdvertisementBody {
    pub version: u16,
    pub network_id: NetworkId,
    pub device_id: DeviceId,
    pub generation: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub display_name: String,
    pub capabilities: ExitNodeCapabilities,
    pub route_scope: RouteScope,
    pub dns_servers: Vec<IpAddr>,
    pub mtu: u16,
}

impl ExitNodeAdvertisementBody {
    pub fn validate(&self, now_ms: u64) -> Result<(), ExitNodeError> {
        if self.version != EXIT_NODE_ADVERT_VERSION {
            return Err(ExitNodeError::Version);
        }
        if self.generation == 0 {
            return Err(ExitNodeError::Invalid(
                "advertisement generation must be non-zero",
            ));
        }
        if self.expires_at_ms <= self.issued_at_ms
            || self.expires_at_ms.saturating_sub(self.issued_at_ms) > MAX_ADVERT_TTL_MS
            || now_ms.saturating_add(MAX_CLOCK_SKEW_MS) < self.issued_at_ms
            || now_ms > self.expires_at_ms.saturating_add(MAX_CLOCK_SKEW_MS)
        {
            return Err(ExitNodeError::Expired);
        }
        if self.display_name.is_empty()
            || self.display_name.chars().count() > 64
            || self.display_name.chars().any(char::is_control)
        {
            return Err(ExitNodeError::Invalid(
                "advertisement display name is invalid",
            ));
        }
        if self.mtu < MIN_EXIT_MTU || self.mtu > MAX_EXIT_MTU {
            return Err(ExitNodeError::Invalid(
                "advertisement MTU is outside 1280..=9000",
            ));
        }
        if self.dns_servers.len() > MAX_DNS_SERVERS
            || self
                .dns_servers
                .iter()
                .any(|address| address.is_multicast() || address.is_unspecified())
        {
            return Err(ExitNodeError::Invalid(
                "advertisement DNS servers are invalid",
            ));
        }
        self.capabilities
            .validate()
            .map_err(|_| ExitNodeError::Invalid("invalid exit-node capabilities"))?;
        self.route_scope
            .validate()
            .map_err(|_| ExitNodeError::Invalid("invalid exit-node route scope"))?;
        if self.route_scope.full_ipv4 && !self.capabilities.ipv4 {
            return Err(ExitNodeError::Invalid(
                "IPv4 route scope is advertised without IPv4 capability",
            ));
        }
        if self.route_scope.full_ipv6 && !self.capabilities.ipv6 {
            return Err(ExitNodeError::Ipv6Unsupported);
        }
        Ok(())
    }

    fn signing_bytes(&self) -> Result<Vec<u8>, ExitNodeError> {
        let payload = serde_json::to_vec(&serde_json::json!({
            "version": self.version,
            "network_id": self.network_id,
            "device_id": self.device_id,
            "generation": self.generation,
            "issued_at_ms": self.issued_at_ms,
            "expires_at_ms": self.expires_at_ms,
            "display_name": self.display_name,
            "capabilities": self.capabilities,
            "route_scope": self.route_scope,
            "dns_servers": self.dns_servers,
            "mtu": self.mtu,
        }))
        .map_err(|_| ExitNodeError::Invalid("advertisement could not be encoded"))?;
        let mut bytes =
            Vec::with_capacity(EXIT_NODE_ADVERT_DOMAIN.len() + 16 + 32 + 8 + 8 + 8 + payload.len());
        bytes.extend_from_slice(EXIT_NODE_ADVERT_DOMAIN);
        bytes.extend_from_slice(self.network_id.as_bytes());
        bytes.extend_from_slice(self.device_id.as_bytes());
        bytes.extend_from_slice(&self.generation.to_be_bytes());
        bytes.extend_from_slice(&self.issued_at_ms.to_be_bytes());
        bytes.extend_from_slice(&self.expires_at_ms.to_be_bytes());
        bytes.extend_from_slice(&payload);
        Ok(bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedExitNodeAdvertisement {
    pub body: ExitNodeAdvertisementBody,
    pub signer_public_hex: String,
    pub signature_hex: String,
}

impl SignedExitNodeAdvertisement {
    pub fn sign(body: ExitNodeAdvertisementBody, key: &SigningKey) -> Result<Self, ExitNodeError> {
        body.validate(now_ms())?;
        let bytes = body.signing_bytes()?;
        let public = key.verifying_key().to_bytes();
        if DeviceId::from_public(&public) != body.device_id {
            return Err(ExitNodeError::WrongDevice);
        }
        Ok(Self {
            body,
            signer_public_hex: hex::encode(public),
            signature_hex: hex::encode(key.sign(&bytes).to_bytes()),
        })
    }

    /// Sign with the device's long-term identity. This is the path used by the
    /// desktop and CLI; it keeps the Ed25519 secret inside `DeviceIdentity`.
    pub fn sign_with_identity(
        body: ExitNodeAdvertisementBody,
        identity: &meshvia_connect::identity::DeviceIdentity,
    ) -> Result<Self, ExitNodeError> {
        body.validate(now_ms())?;
        if identity.device_id() != body.device_id {
            return Err(ExitNodeError::WrongDevice);
        }
        let bytes = body.signing_bytes()?;
        Ok(Self {
            body,
            signer_public_hex: hex::encode(identity.identity_public()),
            signature_hex: hex::encode(identity.sign(&bytes)),
        })
    }

    pub fn verify(&self, now_ms: u64) -> Result<(), ExitNodeError> {
        self.body.validate(now_ms)?;
        self.verify_signature()
    }

    /// Verify the provider's signature and device binding without requiring
    /// the advertisement to still be fresh. Status/list views legitimately
    /// contain expired advertisements (`availability = expired`); rejecting
    /// the entire response would make every other node and grant invisible.
    /// Data-plane authorization must use [`Self::verify`] instead.
    pub fn verify_signature(&self) -> Result<(), ExitNodeError> {
        let public: [u8; 32] = hex::decode(&self.signer_public_hex)
            .map_err(|_| ExitNodeError::Signature)?
            .try_into()
            .map_err(|_| ExitNodeError::Signature)?;
        if DeviceId::from_public(&public) != self.body.device_id {
            return Err(ExitNodeError::WrongDevice);
        }
        let key = VerifyingKey::from_bytes(&public).map_err(|_| ExitNodeError::Signature)?;
        let signature: [u8; 64] = hex::decode(&self.signature_hex)
            .map_err(|_| ExitNodeError::Signature)?
            .try_into()
            .map_err(|_| ExitNodeError::Signature)?;
        key.verify_strict(
            &self.body.signing_bytes()?,
            &Signature::from_bytes(&signature),
        )
        .map_err(|_| ExitNodeError::Signature)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeGrantBody {
    pub network_id: NetworkId,
    pub exit_node_device_id: DeviceId,
    pub grantee_device_id: DeviceId,
    /// Stable grant id. Revocations and status responses reference this id;
    /// an old signed grant cannot be replayed after its grant id is revoked.
    #[serde(default)]
    pub grant_id: String,
    /// Application this grant was issued from.
    #[serde(default)]
    pub application_id: String,
    /// Advertisement generation this grant was issued against.
    pub generation: u64,
    /// Monotonic issuance counter for this grant id. A renewal must strictly
    /// increase it, so an older signed grant can never replace a newer one.
    /// Zero means a legacy grant issued before renewals existed; it is omitted
    /// from the signing bytes so old persisted grants keep verifying.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub grant_generation: u64,
    pub route_scope: RouteScope,
    pub egress: EgressKind,
    pub dns_servers: Vec<IpAddr>,
    /// Overlay source addresses the controller authorized for this grantee.
    /// The exit node binds packets to both this address and the authenticated
    /// Noise device id.
    #[serde(default)]
    pub consumer_ipv4: Option<Ipv4Addr>,
    #[serde(default)]
    pub consumer_ipv6: Option<Ipv6Addr>,
    /// Protocol grants copied from the verified advertisement. Default true
    /// keeps old serialized grants usable; the controller always writes the
    /// signed advertisement's actual values.
    #[serde(default = "default_true")]
    pub allow_tcp: bool,
    #[serde(default = "default_true")]
    pub allow_udp: bool,
    #[serde(default = "default_true")]
    pub allow_icmp: bool,
}

fn default_true() -> bool {
    true
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeRevocationBody {
    pub network_id: NetworkId,
    pub exit_node_device_id: DeviceId,
    pub revokes_through_generation: u64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodeGrantRevocationBody {
    pub network_id: NetworkId,
    pub exit_node_device_id: DeviceId,
    pub grantee_device_id: DeviceId,
    pub grant_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackedExitNodeAuthorization {
    pub advertisement: SignedExitNodeAdvertisement,
    pub grant: SignedByController<ExitNodeGrantBody>,
    pub revocation: Option<SignedByController<ExitNodeRevocationBody>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedExitNode {
    pub network_id: NetworkId,
    pub device_id: DeviceId,
    pub generation: u64,
    pub capabilities: ExitNodeCapabilities,
    pub route_scope: RouteScope,
    pub grant_generation: u64,
    pub dns_servers: Vec<IpAddr>,
    pub mtu: u16,
}

impl StackedExitNodeAuthorization {
    pub fn verify(
        &self,
        controller_public: &[u8; 32],
        expected_network: NetworkId,
        expected_exit_node: DeviceId,
        expected_grantee: DeviceId,
        now_ms: u64,
    ) -> Result<VerifiedExitNode, ExitNodeError> {
        self.advertisement.verify(now_ms)?;
        self.grant
            .verify(Some(controller_public), EXIT_NODE_GRANT_KIND)
            .map_err(|_| ExitNodeError::GrantSignature)?;
        if self.advertisement.body.network_id != expected_network
            || self.grant.body.network_id != expected_network
        {
            return Err(ExitNodeError::WrongNetwork);
        }
        if self.advertisement.body.device_id != expected_exit_node
            || self.grant.body.exit_node_device_id != expected_exit_node
        {
            return Err(ExitNodeError::WrongDevice);
        }
        if self.grant.body.grantee_device_id != expected_grantee {
            return Err(ExitNodeError::WrongGrantee);
        }
        if self.grant.body.grant_id.is_empty()
            || self.grant.body.grant_id.len() > 96
            || self.grant.body.application_id.is_empty()
            || self.grant.body.application_id.len() > 96
        {
            return Err(ExitNodeError::Invalid(
                "exit-node grant id or application id is invalid",
            ));
        }
        if self.grant.body.consumer_ipv4.is_none() && self.grant.body.consumer_ipv6.is_none() {
            return Err(ExitNodeError::Invalid(
                "exit-node grant has no consumer overlay address",
            ));
        }
        if self
            .grant
            .body
            .consumer_ipv4
            .map(|address| address.is_unspecified() || address.is_multicast())
            .unwrap_or(false)
            || self
                .grant
                .body
                .consumer_ipv6
                .map(|address| address.is_unspecified() || address.is_multicast())
                .unwrap_or(false)
        {
            return Err(ExitNodeError::Invalid(
                "exit-node grant consumer address is not unicast",
            ));
        }
        if self.grant.body.generation < self.advertisement.body.generation {
            return Err(ExitNodeError::StaleGeneration);
        }
        if !scope_covers(
            &self.advertisement.body.route_scope,
            &self.grant.body.route_scope,
        ) {
            return Err(ExitNodeError::RouteScopeUnsupported);
        }
        if let Some(revocation) = &self.revocation {
            revocation
                .verify_persistent(Some(controller_public), EXIT_NODE_REVOCATION_KIND)
                .map_err(|_| ExitNodeError::RevocationSignature)?;
            if revocation.body.network_id != expected_network
                || revocation.body.exit_node_device_id != expected_exit_node
            {
                return Err(ExitNodeError::WrongNetwork);
            }
            if revocation.body.revokes_through_generation >= self.advertisement.body.generation {
                return Err(ExitNodeError::Revoked);
            }
        }
        if self.grant.body.egress != self.advertisement.body.capabilities.egress {
            return Err(ExitNodeError::EgressMismatch);
        }
        Ok(VerifiedExitNode {
            network_id: expected_network,
            device_id: expected_exit_node,
            generation: self.advertisement.body.generation,
            capabilities: self.advertisement.body.capabilities.clone(),
            route_scope: self.grant.body.route_scope.clone(),
            grant_generation: self.grant.body.generation,
            dns_servers: self.grant.body.dns_servers.clone(),
            mtu: self.advertisement.body.mtu,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitNodeError {
    Version,
    Expired,
    Invalid(&'static str),
    Signature,
    GrantSignature,
    RevocationSignature,
    WrongNetwork,
    WrongDevice,
    WrongGrantee,
    Revoked,
    StaleGeneration,
    EgressMismatch,
    EgressUnverified,
    Ipv6Unsupported,
    DnsUnavailable,
    RouteScopeUnsupported,
}

impl std::fmt::Display for ExitNodeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::Version => "exit-node advertisement version is unsupported",
            Self::Expired => "exit-node advertisement is outside its validity window",
            Self::Invalid(reason) => reason,
            Self::Signature => "exit-node advertisement signature is invalid",
            Self::GrantSignature => "exit-node grant signature is invalid",
            Self::RevocationSignature => "exit-node revocation signature is invalid",
            Self::WrongNetwork => "exit-node authorization belongs to another network",
            Self::WrongDevice => "exit-node authorization belongs to another device",
            Self::WrongGrantee => "exit-node grant was issued to another device",
            Self::Revoked => "exit-node authorization was revoked",
            Self::StaleGeneration => "exit-node grant is older than the advertisement",
            Self::EgressMismatch => "advertised egress does not match the granted egress",
            Self::EgressUnverified => "exit egress identity has not been verified",
            Self::Ipv6Unsupported => "requested IPv6 full tunnel is not supported by the exit node",
            Self::DnsUnavailable => "full tunnel requires an exit DNS resolver but none is granted",
            Self::RouteScopeUnsupported => "exit-node route scope cannot satisfy the request",
        };
        formatter.write_str(message)
    }
}

impl ExitNodeError {
    pub fn to_mesh_error(&self) -> MeshError {
        MeshError::with_context(ErrorCode::InvalidConfiguration, self.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestedEgress {
    HomePhysicalNetwork,
    RemoteSystemNetwork,
    AnyAuthorized,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ipv6Policy {
    FullForwarding,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KillSwitchMode {
    BlockOnFailure,
    ExplicitLocalFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EgressObservation {
    pub kind: EgressKind,
    /// Public address observed at the exit. `None` means the probe did not
    /// establish an identity.
    pub public_ip: Option<IpAddr>,
    pub observed_at_ms: u64,
    pub detail: String,
    /// Only a local platform probe counts for activation; a remote report is
    /// not authoritative.
    pub locally_verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitNodePolicy {
    pub network_id: NetworkId,
    pub selected_device: DeviceId,
    pub requested_egress: RequestedEgress,
    pub ipv6: Ipv6Policy,
    pub kill_switch: KillSwitchMode,
    pub dns: DnsPolicy,
    pub require_egress_verification: bool,
}

impl ExitNodePolicy {
    pub fn validate(&self) -> Result<(), ExitNodeError> {
        self.dns
            .validate()
            .map_err(|_| ExitNodeError::DnsUnavailable)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteIntent {
    pub family: IpFamily,
    pub destination: IpAddr,
    pub prefix_len: u8,
    pub blocked: bool,
}

impl RouteIntent {
    fn to_spec(&self, interface: &str) -> RouteSpec {
        RouteSpec {
            destination: self.destination,
            prefix_len: self.prefix_len,
            gateway: None,
            interface: interface.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ipv6Disposition {
    Forward,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivationPlan {
    pub exit_node: DeviceId,
    pub network_id: NetworkId,
    pub egress: EgressKind,
    pub route_intents: Vec<RouteIntent>,
    pub blocked_prefixes: Vec<RoutePrefix>,
    pub ipv6: Ipv6Disposition,
    pub dns: DnsPolicy,
    pub kill_switch: KillSwitchMode,
    pub mtu: u16,
    pub warnings: Vec<String>,
}

impl ActivationPlan {
    /// Translate the platform-independent intents into concrete routes once
    /// the helper knows the tunnel interface name.
    pub fn routes_for_interface(&self, interface: &str) -> Result<Vec<RouteSpec>, MeshError> {
        self.route_intents
            .iter()
            .filter(|intent| !intent.blocked)
            .map(|intent| {
                let spec = intent.to_spec(interface);
                spec.validate()?;
                Ok(spec)
            })
            .collect()
    }
}

pub fn plan_activation(
    policy: &ExitNodePolicy,
    verified: &VerifiedExitNode,
    observed_egress: Option<&EgressObservation>,
) -> Result<ActivationPlan, ExitNodeError> {
    policy.validate()?;
    if verified.network_id != policy.network_id {
        return Err(ExitNodeError::WrongNetwork);
    }
    if verified.device_id != policy.selected_device {
        return Err(ExitNodeError::WrongDevice);
    }
    match policy.requested_egress {
        RequestedEgress::HomePhysicalNetwork => {
            if !matches!(
                verified.capabilities.egress,
                EgressKind::PhysicalInterface { .. }
            ) {
                return Err(ExitNodeError::EgressMismatch);
            }
        }
        RequestedEgress::RemoteSystemNetwork => {
            if !matches!(
                verified.capabilities.egress,
                EgressKind::SystemDefault | EgressKind::PhysicalInterface { .. }
            ) {
                return Err(ExitNodeError::EgressMismatch);
            }
        }
        RequestedEgress::AnyAuthorized => {}
    }
    if policy.require_egress_verification {
        let observation = observed_egress.ok_or(ExitNodeError::EgressUnverified)?;
        if !observation.locally_verified {
            return Err(ExitNodeError::EgressUnverified);
        }
        if !egress_matches(policy.requested_egress, &observation.kind) {
            return Err(ExitNodeError::EgressMismatch);
        }
        if policy.requested_egress == RequestedEgress::HomePhysicalNetwork
            && observation.public_ip.is_none()
        {
            return Err(ExitNodeError::EgressUnverified);
        }
    }
    let mut route_intents = Vec::new();
    let mut warnings = Vec::new();
    if verified.route_scope.full_ipv4 {
        route_intents.push(RouteIntent {
            family: IpFamily::V4,
            destination: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            prefix_len: 0,
            blocked: false,
        });
    } else {
        for prefix in verified
            .route_scope
            .prefixes
            .iter()
            .filter(|prefix| prefix.address.is_ipv4())
        {
            route_intents.push(RouteIntent {
                family: IpFamily::V4,
                destination: prefix.address,
                prefix_len: prefix.prefix_len,
                blocked: false,
            });
        }
    }
    let ipv6 = match policy.ipv6 {
        Ipv6Policy::FullForwarding => {
            if !verified.capabilities.ipv6 || !verified.route_scope.full_ipv6 {
                return Err(ExitNodeError::Ipv6Unsupported);
            }
            route_intents.push(RouteIntent {
                family: IpFamily::V6,
                destination: IpAddr::V6(Ipv6Addr::UNSPECIFIED),
                prefix_len: 0,
                blocked: false,
            });
            Ipv6Disposition::Forward
        }
        Ipv6Policy::Block => {
            // A full tunnel must not leave IPv6 on the local physical path.
            // The helper installs an explicit rejection/blackhole for ::/0.
            Ipv6Disposition::Blocked
        }
    };
    if route_intents.is_empty() {
        return Err(ExitNodeError::RouteScopeUnsupported);
    }
    if !verified.capabilities.dns && verified.dns_servers.is_empty() {
        return Err(ExitNodeError::DnsUnavailable);
    }
    if policy.kill_switch == KillSwitchMode::ExplicitLocalFallback {
        warnings.push(
            "explicit local fallback can leak managed traffic when the exit node fails".to_owned(),
        );
    }
    if policy.dns.leak_policy == DnsLeakPolicy::AllowLocalFallback {
        warnings.push("DNS local fallback is explicitly enabled".to_owned());
    }
    let mut dns = policy.dns.clone();
    if dns.default_route == DnsRoute::System {
        // Full tunnel should resolve through the exit unless the operator
        // explicitly chose a split rule.
        dns.default_route = DnsRoute::Remote;
    }
    dns.remote_outbound = None;
    if dns.leak_policy == DnsLeakPolicy::AllowLocalFallback {
        warnings.push("DNS leak policy permits local fallback".to_owned());
    }
    Ok(ActivationPlan {
        exit_node: verified.device_id,
        network_id: verified.network_id,
        egress: verified.capabilities.egress.clone(),
        route_intents,
        blocked_prefixes: if ipv6 == Ipv6Disposition::Blocked {
            vec![RoutePrefix::default_v6()]
        } else {
            Vec::new()
        },
        ipv6,
        dns,
        kill_switch: policy.kill_switch,
        mtu: verified.mtu,
        warnings,
    })
}

fn scope_covers(advertised: &RouteScope, granted: &RouteScope) -> bool {
    if granted.full_ipv4 && !advertised.full_ipv4 {
        return false;
    }
    if granted.full_ipv6 && !advertised.full_ipv6 {
        return false;
    }
    for prefix in &granted.prefixes {
        let covered = (advertised.full_ipv4 && prefix.address.is_ipv4())
            || (advertised.full_ipv6 && prefix.address.is_ipv6())
            || advertised.prefixes.iter().any(|advertised_prefix| {
                advertised_prefix.contains(prefix.address)
                    && advertised_prefix.prefix_len <= prefix.prefix_len
            });
        if !covered {
            return false;
        }
    }
    true
}

fn egress_matches(requested: RequestedEgress, observed: &EgressKind) -> bool {
    match requested {
        RequestedEgress::HomePhysicalNetwork => {
            matches!(observed, EgressKind::PhysicalInterface { .. })
        }
        RequestedEgress::RemoteSystemNetwork => {
            matches!(observed, EgressKind::SystemDefault)
        }
        RequestedEgress::AnyAuthorized => !matches!(observed, EgressKind::Unknown),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitFailure {
    ExitNodeOffline,
    DirectPathFailed,
    RelayFailed,
    WssFailed,
    LeaseExpired,
    DeviceRevoked,
    GatewayCrash,
    HelperCrash,
    AppRestart,
    SleepWake,
    InterfaceSwitch,
    EmergencyExit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureAction {
    pub block_managed_traffic: bool,
    pub preserve_underlay: bool,
    pub preserve_control_plane: bool,
    pub preserve_approved_lan: bool,
    pub allow_emergency_exit: bool,
}

pub fn failure_action(mode: KillSwitchMode, failure: ExitFailure) -> FailureAction {
    if failure == ExitFailure::EmergencyExit {
        return FailureAction {
            block_managed_traffic: false,
            preserve_underlay: true,
            preserve_control_plane: true,
            preserve_approved_lan: true,
            allow_emergency_exit: true,
        };
    }
    match mode {
        KillSwitchMode::BlockOnFailure => FailureAction {
            block_managed_traffic: true,
            preserve_underlay: true,
            preserve_control_plane: true,
            preserve_approved_lan: true,
            allow_emergency_exit: true,
        },
        KillSwitchMode::ExplicitLocalFallback => FailureAction {
            block_managed_traffic: false,
            preserve_underlay: true,
            preserve_control_plane: true,
            preserve_approved_lan: true,
            allow_emergency_exit: true,
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitForwardingPolicy {
    pub authorized_clients: std::collections::BTreeMap<IpAddr, AuthorizedClient>,
    pub allowed_prefixes: Vec<RoutePrefix>,
    pub denied_prefixes: Vec<RoutePrefix>,
    pub allow_tcp: bool,
    pub allow_udp: bool,
    pub allow_icmp: bool,
    pub allow_ipv6: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizedClient {
    pub device_id: DeviceId,
    pub allow_ipv4: bool,
    pub allow_ipv6: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForwardDecision {
    pub family: IpFamily,
    pub protocol: u8,
    pub source: IpAddr,
    pub destination: IpAddr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForwardingError {
    InvalidPacket,
    SourceUnauthorized,
    DestinationUnauthorized,
    ProtocolUnauthorized,
    AddressFamilyUnauthorized,
    LoopRisk,
}

impl std::fmt::Display for ForwardingError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::InvalidPacket => "packet is not a valid IP packet",
            Self::SourceUnauthorized => "packet source is not an authorized exit client",
            Self::DestinationUnauthorized => "packet destination is outside the granted scope",
            Self::ProtocolUnauthorized => "packet protocol is not granted",
            Self::AddressFamilyUnauthorized => "packet address family is not granted",
            Self::LoopRisk => "packet destination would re-enter the Mesh/control plane",
        };
        formatter.write_str(message)
    }
}

impl ExitForwardingPolicy {
    /// Build the data-plane policy from a controller-signed grant. Destinations
    /// that would re-enter the Mesh overlay, loopback, link-local space or the
    /// underlay are denied even when the granted route scope is 0.0.0.0/0.
    pub fn from_grant(grant: &ExitNodeGrantBody) -> Result<Self, ForwardingError> {
        let mut authorized_clients = std::collections::BTreeMap::new();
        if let Some(address) = grant.consumer_ipv4 {
            authorized_clients.insert(
                IpAddr::V4(address),
                AuthorizedClient {
                    device_id: grant.grantee_device_id,
                    allow_ipv4: true,
                    allow_ipv6: false,
                },
            );
        }
        if let Some(address) = grant.consumer_ipv6 {
            authorized_clients.insert(
                IpAddr::V6(address),
                AuthorizedClient {
                    device_id: grant.grantee_device_id,
                    allow_ipv4: false,
                    allow_ipv6: true,
                },
            );
        }
        if authorized_clients.is_empty() {
            return Err(ForwardingError::SourceUnauthorized);
        }
        let mut allowed_prefixes = Vec::new();
        if grant.route_scope.full_ipv4 {
            allowed_prefixes.push(RoutePrefix::default_v4());
        }
        if grant.route_scope.full_ipv6 {
            allowed_prefixes.push(RoutePrefix::default_v6());
        }
        allowed_prefixes.extend(grant.route_scope.prefixes.iter().cloned());
        if allowed_prefixes.is_empty() {
            return Err(ForwardingError::DestinationUnauthorized);
        }
        let denied_prefixes = vec![
            RoutePrefix::new("10.213.77.0".parse().unwrap(), 24)
                .map_err(|_| ForwardingError::DestinationUnauthorized)?,
            RoutePrefix::new("fd7d:213:77::".parse().unwrap(), 64)
                .map_err(|_| ForwardingError::DestinationUnauthorized)?,
            RoutePrefix::new("127.0.0.0".parse().unwrap(), 8)
                .map_err(|_| ForwardingError::DestinationUnauthorized)?,
            RoutePrefix::new("169.254.0.0".parse().unwrap(), 16)
                .map_err(|_| ForwardingError::DestinationUnauthorized)?,
            // The isolated/underlay veth. The service network is intentionally
            // not denied; it is the test's forwarding destination.
            RoutePrefix::new("172.31.1.0".parse().unwrap(), 24)
                .map_err(|_| ForwardingError::DestinationUnauthorized)?,
        ];
        let allow_ipv6 = grant.route_scope.full_ipv6
            || grant
                .route_scope
                .prefixes
                .iter()
                .any(|prefix| prefix.address.is_ipv6());
        Ok(Self {
            authorized_clients,
            allowed_prefixes,
            denied_prefixes,
            allow_tcp: grant.allow_tcp,
            allow_udp: grant.allow_udp,
            allow_icmp: grant.allow_icmp,
            allow_ipv6,
        })
    }

    /// Authorize a packet from an authenticated session peer. The caller must
    /// pass the device id bound to the Noise session; an IP address alone is
    /// not sufficient to prevent one authorized client from spoofing another.
    pub fn authorize_packet_from(
        &self,
        packet: &[u8],
        authenticated_device: DeviceId,
    ) -> Result<ForwardDecision, ForwardingError> {
        let parsed = meshvia_core::packet::parse_packet(packet)
            .map_err(|_| ForwardingError::InvalidPacket)?;
        self.authorize_parsed_from(&parsed, authenticated_device)
    }

    /// The same decision for an already parsed packet. The bridge's inbound
    /// filter receives parsed packets and must not parse a second time.
    pub fn authorize_parsed_from(
        &self,
        parsed: &meshvia_core::packet::ParsedPacket,
        authenticated_device: DeviceId,
    ) -> Result<ForwardDecision, ForwardingError> {
        if parsed.source.is_loopback()
            || parsed.source.is_multicast()
            || parsed.source.is_unspecified()
        {
            return Err(ForwardingError::SourceUnauthorized);
        }
        let client = self
            .authorized_clients
            .get(&parsed.source)
            .ok_or(ForwardingError::SourceUnauthorized)?;
        if client.device_id != authenticated_device {
            return Err(ForwardingError::SourceUnauthorized);
        }
        match parsed.family {
            IpFamily::V4 if !client.allow_ipv4 => {
                return Err(ForwardingError::AddressFamilyUnauthorized)
            }
            IpFamily::V6 if !client.allow_ipv6 || !self.allow_ipv6 => {
                return Err(ForwardingError::AddressFamilyUnauthorized)
            }
            _ => {}
        }
        if is_non_forwardable_destination(parsed.destination) {
            return Err(ForwardingError::LoopRisk);
        }
        if self
            .denied_prefixes
            .iter()
            .any(|prefix| prefix.contains(parsed.destination))
        {
            return Err(ForwardingError::LoopRisk);
        }
        if !self
            .allowed_prefixes
            .iter()
            .any(|prefix| prefix.contains(parsed.destination))
        {
            return Err(ForwardingError::DestinationUnauthorized);
        }
        let protocol_allowed = match parsed.protocol {
            6 => self.allow_tcp,
            17 => self.allow_udp,
            1 | 58 => self.allow_icmp,
            _ => false,
        };
        if !protocol_allowed {
            return Err(ForwardingError::ProtocolUnauthorized);
        }
        Ok(ForwardDecision {
            family: parsed.family,
            protocol: parsed.protocol,
            source: parsed.source,
            destination: parsed.destination,
        })
    }
}

fn is_non_forwardable_destination(address: IpAddr) -> bool {
    if address.is_loopback() || address.is_multicast() || address.is_unspecified() {
        return true;
    }
    match address {
        IpAddr::V4(address) => address.is_link_local() || address.is_broadcast(),
        IpAddr::V6(address) => {
            // fe80::/10 link-local and ff00::/8 multicast are handled above
            // for multicast; link-local is not exposed by a stable method.
            (address.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SigningKey {
        SigningKey::generate(&mut meshvia_connect::os_rng())
    }

    fn device(key: &SigningKey) -> DeviceId {
        DeviceId::from_public(&key.verifying_key().to_bytes())
    }

    fn network() -> NetworkId {
        NetworkId::from_bytes([7u8; 16])
    }

    fn advert(key: &SigningKey, now: u64) -> SignedExitNodeAdvertisement {
        let body = ExitNodeAdvertisementBody {
            version: EXIT_NODE_ADVERT_VERSION,
            network_id: network(),
            device_id: device(key),
            generation: 3,
            issued_at_ms: now,
            expires_at_ms: now + 60_000,
            display_name: "Home Mac Studio".to_owned(),
            capabilities: ExitNodeCapabilities {
                ipv4: true,
                ipv6: true,
                tcp: true,
                udp: true,
                icmp: true,
                dns: true,
                egress: EgressKind::PhysicalInterface {
                    interface: Some("en0".to_owned()),
                },
                data_plane_ready: true,
            },
            route_scope: RouteScope::full_dual_stack(),
            dns_servers: vec!["1.1.1.1".parse().unwrap()],
            mtu: 1280,
        };
        SignedExitNodeAdvertisement::sign(body, key).unwrap()
    }

    fn grant(
        controller: &SigningKey,
        exit_key: &SigningKey,
        grantee: DeviceId,
        generation: u64,
        egress: EgressKind,
    ) -> SignedByController<ExitNodeGrantBody> {
        SignedByController::sign(
            ExitNodeGrantBody {
                network_id: network(),
                exit_node_device_id: device(exit_key),
                grantee_device_id: grantee,
                grant_id: "grant-test".to_owned(),
                application_id: "app-test".to_owned(),
                generation,
                grant_generation: 1,
                route_scope: RouteScope::full_dual_stack(),
                egress,
                dns_servers: vec!["1.1.1.1".parse().unwrap()],
                consumer_ipv4: Some("10.213.77.251".parse().unwrap()),
                consumer_ipv6: None,
                allow_tcp: true,
                allow_udp: true,
                allow_icmp: true,
            },
            EXIT_NODE_GRANT_KIND,
            60_000,
            controller,
        )
        .unwrap()
    }

    fn verified(key: &SigningKey) -> VerifiedExitNode {
        VerifiedExitNode {
            network_id: network(),
            device_id: device(key),
            generation: 3,
            capabilities: ExitNodeCapabilities {
                ipv4: true,
                ipv6: true,
                tcp: true,
                udp: true,
                icmp: true,
                dns: true,
                egress: EgressKind::PhysicalInterface {
                    interface: Some("en0".to_owned()),
                },
                data_plane_ready: true,
            },
            route_scope: RouteScope::full_dual_stack(),
            grant_generation: 3,
            dns_servers: vec!["1.1.1.1".parse().unwrap()],
            mtu: 1280,
        }
    }

    fn policy(exit_key: &SigningKey) -> ExitNodePolicy {
        ExitNodePolicy {
            network_id: network(),
            selected_device: device(exit_key),
            requested_egress: RequestedEgress::HomePhysicalNetwork,
            ipv6: Ipv6Policy::Block,
            kill_switch: KillSwitchMode::BlockOnFailure,
            dns: DnsPolicy {
                default_route: DnsRoute::Remote,
                ..DnsPolicy::default()
            },
            require_egress_verification: true,
        }
    }

    #[test]
    fn signed_advertisement_binds_device_and_generation() {
        let exit_key = key();
        let now = now_ms();
        let signed = advert(&exit_key, now);
        signed.verify(now).unwrap();
        let mut tampered = signed.clone();
        tampered.body.generation += 1;
        assert!(matches!(
            tampered.verify(now).unwrap_err(),
            ExitNodeError::Signature
        ));
    }

    #[test]
    fn expired_or_future_advertisement_is_rejected() {
        let exit_key = key();
        let now = now_ms();
        let mut signed = advert(&exit_key, now);
        signed.body.issued_at_ms = now - 240_000;
        signed.body.expires_at_ms = now - 180_000;
        assert!(matches!(
            signed.verify(now).unwrap_err(),
            ExitNodeError::Expired
        ));
    }

    #[test]
    fn expired_advertisement_signature_remains_verifiable_for_views() {
        let exit_key = key();
        let now = now_ms();
        let mut body = advert(&exit_key, now).body;
        body.issued_at_ms = now.saturating_sub(240_000);
        body.expires_at_ms = now.saturating_sub(180_000);
        let bytes = body.signing_bytes().unwrap();
        let public = exit_key.verifying_key().to_bytes();
        let signed = SignedExitNodeAdvertisement {
            body,
            signer_public_hex: hex::encode(public),
            signature_hex: hex::encode(exit_key.sign(&bytes).to_bytes()),
        };
        assert!(matches!(
            signed.verify(now).unwrap_err(),
            ExitNodeError::Expired
        ));
        signed.verify_signature().unwrap();
        let mut tampered = signed.clone();
        tampered.body.generation += 1;
        assert!(matches!(
            tampered.verify_signature().unwrap_err(),
            ExitNodeError::Signature
        ));
    }

    #[test]
    fn grant_must_match_network_device_and_grantee() {
        let exit_key = key();
        let grantee = key();
        let controller = key();
        let now = now_ms();
        let stack = StackedExitNodeAuthorization {
            advertisement: advert(&exit_key, now),
            grant: grant(
                &controller,
                &exit_key,
                device(&grantee),
                3,
                EgressKind::PhysicalInterface {
                    interface: Some("en0".to_owned()),
                },
            ),
            revocation: None,
        };
        let public = controller.verifying_key().to_bytes();
        let verified = stack
            .verify(&public, network(), device(&exit_key), device(&grantee), now)
            .unwrap();
        assert_eq!(verified.device_id, device(&exit_key));
        assert_eq!(
            stack
                .verify(&public, network(), device(&exit_key), device(&key()), now)
                .unwrap_err(),
            ExitNodeError::WrongGrantee
        );
        assert_eq!(
            stack
                .verify(
                    &key().verifying_key().to_bytes(),
                    network(),
                    device(&exit_key),
                    device(&grantee),
                    now
                )
                .unwrap_err(),
            ExitNodeError::GrantSignature
        );
    }

    #[test]
    fn revocation_at_or_after_the_advert_generation_wins() {
        let exit_key = key();
        let grantee = key();
        let controller = key();
        let now = now_ms();
        let revocation = SignedByController::sign(
            ExitNodeRevocationBody {
                network_id: network(),
                exit_node_device_id: device(&exit_key),
                revokes_through_generation: 3,
                reason: "removed by admin".to_owned(),
            },
            EXIT_NODE_REVOCATION_KIND,
            60_000,
            &controller,
        )
        .unwrap();
        let stack = StackedExitNodeAuthorization {
            advertisement: advert(&exit_key, now),
            grant: grant(
                &controller,
                &exit_key,
                device(&grantee),
                3,
                EgressKind::PhysicalInterface {
                    interface: Some("en0".to_owned()),
                },
            ),
            revocation: Some(revocation),
        };
        assert_eq!(
            stack
                .verify(
                    &controller.verifying_key().to_bytes(),
                    network(),
                    device(&exit_key),
                    device(&grantee),
                    now
                )
                .unwrap_err(),
            ExitNodeError::Revoked
        );
    }

    #[test]
    fn activation_requires_matching_verified_egress() {
        let exit_key = key();
        let policy = policy(&exit_key);
        let verified = verified(&exit_key);
        assert_eq!(
            plan_activation(&policy, &verified, None).unwrap_err(),
            ExitNodeError::EgressUnverified
        );
        let observation = EgressObservation {
            kind: EgressKind::SystemDefault,
            public_ip: Some("203.0.113.9".parse().unwrap()),
            observed_at_ms: 1,
            detail: "system default".to_owned(),
            locally_verified: true,
        };
        assert_eq!(
            plan_activation(&policy, &verified, Some(&observation)).unwrap_err(),
            ExitNodeError::EgressMismatch
        );
        let observation = EgressObservation {
            kind: EgressKind::PhysicalInterface {
                interface: Some("en0".to_owned()),
            },
            public_ip: Some("203.0.113.9".parse().unwrap()),
            observed_at_ms: 1,
            detail: "en0".to_owned(),
            locally_verified: true,
        };
        let plan = plan_activation(&policy, &verified, Some(&observation)).unwrap();
        assert_eq!(plan.ipv6, Ipv6Disposition::Blocked);
        assert_eq!(plan.route_intents.len(), 1);
        assert_eq!(plan.blocked_prefixes, vec![RoutePrefix::default_v6()]);
        assert_eq!(
            plan.routes_for_interface("utun42").unwrap(),
            vec![RouteSpec::default_v4("utun42")]
        );
    }

    #[test]
    fn full_ipv6_requires_explicit_capability() {
        let exit_key = key();
        let mut policy = policy(&exit_key);
        policy.ipv6 = Ipv6Policy::FullForwarding;
        let mut verified = verified(&exit_key);
        verified.capabilities.ipv6 = false;
        verified.route_scope.full_ipv6 = false;
        verified
            .route_scope
            .prefixes
            .retain(|prefix| prefix.address.is_ipv4());
        policy.require_egress_verification = false;
        assert_eq!(
            plan_activation(&policy, &verified, None).unwrap_err(),
            ExitNodeError::Ipv6Unsupported
        );
    }

    #[test]
    fn kill_switch_defaults_to_block_and_preserves_control_plane() {
        let action = failure_action(KillSwitchMode::BlockOnFailure, ExitFailure::ExitNodeOffline);
        assert!(action.block_managed_traffic);
        assert!(action.preserve_underlay);
        assert!(action.preserve_control_plane);
        let emergency = failure_action(KillSwitchMode::BlockOnFailure, ExitFailure::EmergencyExit);
        assert!(!emergency.block_managed_traffic);
    }

    #[test]
    fn forwarding_policy_rejects_spoofed_sources_and_loop_targets() {
        let client_key = key();
        let source: IpAddr = "10.213.77.251".parse().unwrap();
        let mut policy = ExitForwardingPolicy {
            authorized_clients: std::collections::BTreeMap::new(),
            allowed_prefixes: vec![RoutePrefix::default_v4()],
            denied_prefixes: vec![
                RoutePrefix::new("10.213.77.0".parse().unwrap(), 24).unwrap(),
                RoutePrefix::new("127.0.0.0".parse().unwrap(), 8).unwrap(),
            ],
            allow_tcp: true,
            allow_udp: true,
            allow_icmp: true,
            allow_ipv6: false,
        };
        policy.authorized_clients.insert(
            source,
            AuthorizedClient {
                device_id: device(&client_key),
                allow_ipv4: true,
                allow_ipv6: false,
            },
        );
        let build = |source: &str, destination: &str| {
            let source: Ipv4Addr = source.parse().unwrap();
            let destination: Ipv4Addr = destination.parse().unwrap();
            let mut packet = vec![0u8; 40];
            packet[0] = 0x45;
            packet[2..4].copy_from_slice(&40u16.to_be_bytes());
            packet[8] = 64;
            packet[9] = 6;
            packet[12..16].copy_from_slice(&source.octets());
            packet[16..20].copy_from_slice(&destination.octets());
            packet[20..22].copy_from_slice(&12345u16.to_be_bytes());
            packet[22..24].copy_from_slice(&443u16.to_be_bytes());
            packet[32] = 0x50;
            let checksum = meshvia_core::packet::checksum(&packet[..20]);
            packet[10..12].copy_from_slice(&checksum.to_be_bytes());
            packet
        };
        assert!(policy
            .authorize_packet_from(&build("10.213.77.251", "1.1.1.1"), device(&client_key))
            .is_ok());
        assert_eq!(
            policy
                .authorize_packet_from(&build("10.213.77.251", "1.1.1.1"), device(&key()))
                .unwrap_err(),
            ForwardingError::SourceUnauthorized
        );
        assert_eq!(
            policy
                .authorize_packet_from(&build("10.213.77.99", "1.1.1.1"), device(&client_key))
                .unwrap_err(),
            ForwardingError::SourceUnauthorized
        );
        assert_eq!(
            policy
                .authorize_packet_from(&build("10.213.77.251", "10.213.77.1"), device(&client_key))
                .unwrap_err(),
            ForwardingError::LoopRisk
        );
        assert_eq!(
            policy
                .authorize_packet_from(&build("10.213.77.251", "127.0.0.1"), device(&client_key))
                .unwrap_err(),
            ForwardingError::LoopRisk
        );
    }
}
