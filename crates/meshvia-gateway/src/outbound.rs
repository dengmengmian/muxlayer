//! Unified outbound registry.
//!
//! Direct networks, native proxies, discovered third-party proxies and Mesh
//! exit nodes share one model. The registry separates four facts that must
//! never be conflated:
//!
//! - discovered (the provider exists);
//! - verified (a real protocol handshake succeeded);
//! - authorized (the user/controller granted use);
//! - enabled (the user selected it for traffic).
//!
//! Selection never falls back to a different outbound when a capability is
//! missing. It returns a typed reason.

use std::collections::BTreeMap;

use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::snapshot::ProxyEndpoint;

pub const MAX_OUTBOUNDS: usize = 256;
pub const MAX_OUTBOUND_EVENTS: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct OutboundId(String);

impl OutboundId {
    pub fn parse(value: &str) -> Result<Self, MeshError> {
        if value.is_empty()
            || value.len() > 96
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "outbound id must be 1..=96 ascii alphanumeric, '-' or '_'",
            ));
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for OutboundId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl TryFrom<String> for OutboundId {
    type Error = MeshError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<OutboundId> for String {
    fn from(value: OutboundId) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProviderId(String);

impl ProviderId {
    pub fn parse(value: &str) -> Result<Self, MeshError> {
        if value.is_empty()
            || value.len() > 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "provider id must be 1..=64 ascii alphanumeric, '-', '_' or '.'",
            ));
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ProviderId {
    type Error = MeshError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl std::fmt::Display for ProviderId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl From<ProviderId> for String {
    fn from(value: ProviderId) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboundKind {
    Direct,
    SystemNetwork,
    HttpProxy,
    HttpsProxy,
    Socks5Proxy,
    Shadowsocks,
    Trojan,
    AnyTls,
    ThirdPartyProvider,
    MeshExitNode,
    MeshSubnet,
    PolicyGroup,
    Reject,
}

impl OutboundKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::SystemNetwork => "system_network",
            Self::HttpProxy => "http_proxy",
            Self::HttpsProxy => "https_proxy",
            Self::Socks5Proxy => "socks5_proxy",
            Self::Shadowsocks => "shadowsocks",
            Self::Trojan => "trojan",
            Self::AnyTls => "anytls",
            Self::ThirdPartyProvider => "third_party_provider",
            Self::MeshExitNode => "mesh_exit_node",
            Self::MeshSubnet => "mesh_subnet",
            Self::PolicyGroup => "policy_group",
            Self::Reject => "reject",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboundCapabilities {
    pub tcp: bool,
    pub udp: bool,
    pub ipv4: bool,
    pub ipv6: bool,
    pub dns: bool,
    pub full_tunnel: bool,
    pub subnet_forwarding: bool,
    pub remote_sharing: bool,
}

impl OutboundCapabilities {
    pub const DIRECT: Self = Self {
        tcp: true,
        udp: true,
        ipv4: true,
        ipv6: true,
        dns: true,
        full_tunnel: false,
        subnet_forwarding: false,
        remote_sharing: false,
    };

    pub fn supports(self, capability: RequiredCapability) -> bool {
        match capability {
            RequiredCapability::Tcp => self.tcp,
            RequiredCapability::Udp => self.udp,
            RequiredCapability::Ipv4 => self.ipv4,
            RequiredCapability::Ipv6 => self.ipv6,
            RequiredCapability::Dns => self.dns,
            RequiredCapability::FullTunnel => self.full_tunnel,
            RequiredCapability::SubnetForwarding => self.subnet_forwarding,
            RequiredCapability::RemoteSharing => self.remote_sharing,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequiredCapability {
    Tcp,
    Udp,
    Ipv4,
    Ipv6,
    Dns,
    FullTunnel,
    SubnetForwarding,
    RemoteSharing,
}

impl RequiredCapability {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
            Self::Ipv4 => "ipv4",
            Self::Ipv6 => "ipv6",
            Self::Dns => "dns",
            Self::FullTunnel => "full_tunnel",
            Self::SubnetForwarding => "subnet_forwarding",
            Self::RemoteSharing => "remote_sharing",
        }
    }
}

/// Authoritative authorization state. `RequiresGrant` is not a lifecycle
/// failure; it is a policy fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OutboundAuthorization {
    NotRequired,
    Required {
        granted: bool,
        generation: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revoked_at_ms: Option<u64>,
    },
}

impl OutboundAuthorization {
    pub fn requires_grant() -> Self {
        Self::Required {
            granted: false,
            generation: 0,
            expires_at_ms: None,
            revoked_at_ms: None,
        }
    }

    pub fn authorized_at(&self, now_ms: u64) -> bool {
        match self {
            Self::NotRequired => true,
            Self::Required {
                granted,
                expires_at_ms,
                revoked_at_ms,
                ..
            } => {
                *granted
                    && revoked_at_ms.is_none()
                    && expires_at_ms
                        .map(|expires| now_ms < expires)
                        .unwrap_or(true)
            }
        }
    }

    pub fn grant(&mut self, generation: u64, expires_at_ms: Option<u64>) -> Result<(), MeshError> {
        match self {
            Self::NotRequired => Ok(()),
            Self::Required {
                granted,
                generation: current_generation,
                expires_at_ms: current_expiry,
                revoked_at_ms,
            } => {
                if generation < *current_generation {
                    return Err(MeshError::with_context(
                        ErrorCode::StaleGeneration,
                        "outbound authorization grant is older than the current generation",
                    ));
                }
                *granted = true;
                *current_generation = generation;
                *current_expiry = expires_at_ms;
                *revoked_at_ms = None;
                Ok(())
            }
        }
    }

    pub fn revoke(&mut self, now_ms: u64) -> Result<(), MeshError> {
        match self {
            Self::NotRequired => Err(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "this outbound does not use an authorization grant",
            )),
            Self::Required {
                granted,
                revoked_at_ms,
                ..
            } => {
                *granted = false;
                *revoked_at_ms = Some(now_ms);
                Ok(())
            }
        }
    }

    pub fn is_revoked(&self) -> bool {
        matches!(
            self,
            Self::Required {
                revoked_at_ms: Some(_),
                ..
            }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboundLifecycle {
    Discovered,
    Verifying,
    Available,
    Degraded,
    Unavailable,
    Unsupported,
}

/// Effective state shown to the UI. It is derived from lifecycle, enabled and
/// authorization, so there is one authoritative state rather than three
/// copies that can drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboundState {
    Discovered,
    Verifying,
    Available,
    Degraded,
    Unavailable,
    NeedsAuthorization,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboundHealth {
    pub latency_ms: Option<u64>,
    pub checked_at_ms: u64,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outbound {
    pub id: OutboundId,
    pub provider_id: ProviderId,
    pub device_id: Option<String>,
    pub kind: OutboundKind,
    pub endpoint: Option<ProxyEndpoint>,
    pub capabilities: OutboundCapabilities,
    pub lifecycle: OutboundLifecycle,
    pub authorization: OutboundAuthorization,
    /// User enablement. Discovery/verification never enables an outbound.
    pub enabled: bool,
    pub generation: u64,
    pub configuration_reference: Option<String>,
    pub secret_reference: Option<String>,
    pub health: Option<OutboundHealth>,
    pub last_error: Option<String>,
    pub updated_at_ms: u64,
}

impl Outbound {
    pub fn state(&self, now_ms: u64) -> OutboundState {
        if self.lifecycle == OutboundLifecycle::Unsupported {
            return OutboundState::Unsupported;
        }
        if !self.authorization.authorized_at(now_ms) {
            return OutboundState::NeedsAuthorization;
        }
        match self.lifecycle {
            OutboundLifecycle::Discovered => OutboundState::Discovered,
            OutboundLifecycle::Verifying => OutboundState::Verifying,
            OutboundLifecycle::Available => OutboundState::Available,
            OutboundLifecycle::Degraded => OutboundState::Degraded,
            OutboundLifecycle::Unavailable => OutboundState::Unavailable,
            OutboundLifecycle::Unsupported => OutboundState::Unsupported,
        }
    }

    pub fn begin_verification(&mut self, now_ms: u64) -> Result<(), MeshError> {
        match self.lifecycle {
            OutboundLifecycle::Discovered
            | OutboundLifecycle::Degraded
            | OutboundLifecycle::Unavailable
            | OutboundLifecycle::Unsupported => {
                self.lifecycle = OutboundLifecycle::Verifying;
                self.last_error = None;
                self.updated_at_ms = now_ms;
                Ok(())
            }
            other => Err(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                format!("cannot verify an outbound in state {other:?}"),
            )),
        }
    }

    pub fn mark_available(&mut self, health: OutboundHealth) -> Result<(), MeshError> {
        if !matches!(
            self.lifecycle,
            OutboundLifecycle::Verifying | OutboundLifecycle::Degraded
        ) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "only a verifying or degraded outbound can become available",
            ));
        }
        self.lifecycle = OutboundLifecycle::Available;
        self.last_error = None;
        self.updated_at_ms = health.checked_at_ms;
        self.health = Some(health);
        Ok(())
    }

    pub fn mark_degraded(
        &mut self,
        detail: impl Into<String>,
        now_ms: u64,
    ) -> Result<(), MeshError> {
        if !matches!(
            self.lifecycle,
            OutboundLifecycle::Available | OutboundLifecycle::Verifying
        ) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "only a verifying or available outbound can become degraded",
            ));
        }
        self.lifecycle = OutboundLifecycle::Degraded;
        self.last_error = Some(detail.into());
        self.updated_at_ms = now_ms;
        Ok(())
    }

    pub fn mark_unavailable(&mut self, detail: impl Into<String>, now_ms: u64) {
        self.lifecycle = OutboundLifecycle::Unavailable;
        self.last_error = Some(detail.into());
        self.updated_at_ms = now_ms;
    }

    pub fn mark_unsupported(&mut self, detail: impl Into<String>, now_ms: u64) {
        self.lifecycle = OutboundLifecycle::Unsupported;
        self.last_error = Some(detail.into());
        self.updated_at_ms = now_ms;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundRegistration {
    pub provider_id: ProviderId,
    pub device_id: Option<String>,
    pub kind: OutboundKind,
    pub endpoint: Option<ProxyEndpoint>,
    pub capabilities: OutboundCapabilities,
    pub authorization: OutboundAuthorization,
    pub configuration_reference: Option<String>,
    pub secret_reference: Option<String>,
}

impl OutboundRegistration {
    fn identity_key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.kind.as_str(),
            self.provider_id.as_str(),
            self.device_id.as_deref().unwrap_or(""),
            self.endpoint
                .as_ref()
                .map(ProxyEndpoint::label)
                .unwrap_or_default()
        )
    }

    pub fn id(&self) -> Result<OutboundId, MeshError> {
        let digest = Sha256::digest(self.identity_key().as_bytes());
        OutboundId::parse(&format!("ob_{}", hex::encode(&digest[..8])))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutboundEventKind {
    Discovered,
    ConfigurationChanged,
    StateChanged,
    AuthorizationChanged,
    EnabledChanged,
    HealthChanged,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboundEvent {
    pub sequence: u64,
    pub at_ms: u64,
    pub outbound: OutboundId,
    pub kind: OutboundEventKind,
    pub state: Option<OutboundState>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionError {
    NotRegistered,
    Disabled,
    AuthorizationRequired,
    AuthorizationRevoked,
    Unavailable,
    MissingCapability(RequiredCapability),
    RejectPolicy,
}

impl std::fmt::Display for SelectionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRegistered => formatter.write_str("outbound is not registered"),
            Self::Disabled => formatter.write_str("outbound is disabled by the user"),
            Self::AuthorizationRequired => formatter.write_str("outbound needs authorization"),
            Self::AuthorizationRevoked => formatter.write_str("outbound authorization was revoked"),
            Self::Unavailable => formatter.write_str("outbound is not available"),
            Self::MissingCapability(capability) => {
                write!(
                    formatter,
                    "outbound lacks {} capability",
                    capability.as_str()
                )
            }
            Self::RejectPolicy => formatter.write_str("outbound is a reject policy"),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct OutboundRegistry {
    outbounds: BTreeMap<OutboundId, Outbound>,
    events: Vec<OutboundEvent>,
    next_event: u64,
}

impl OutboundRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.outbounds.len()
    }

    pub fn is_empty(&self) -> bool {
        self.outbounds.is_empty()
    }

    pub fn get(&self, id: &OutboundId) -> Option<&Outbound> {
        self.outbounds.get(id)
    }

    /// Mutable access for the runtime that preserves health across an apply.
    /// Configuration changes still go through `register`, which resets state.
    pub fn get_mut(&mut self, id: &OutboundId) -> Option<&mut Outbound> {
        self.outbounds.get_mut(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Outbound> {
        self.outbounds.values()
    }

    pub fn events(&self) -> &[OutboundEvent] {
        &self.events
    }

    pub fn drain_events(&mut self) -> Vec<OutboundEvent> {
        std::mem::take(&mut self.events)
    }

    /// Register or update an outbound. Identity is kind + provider + device +
    /// endpoint, so the same discovery source maps to the same stable id.
    pub fn register(
        &mut self,
        registration: OutboundRegistration,
        now_ms: u64,
    ) -> Result<OutboundId, MeshError> {
        let id = registration.id()?;
        if let Some(existing) = self.outbounds.get_mut(&id) {
            let configuration_changed = existing.configuration_reference
                != registration.configuration_reference
                || existing.secret_reference != registration.secret_reference
                || existing.capabilities != registration.capabilities;
            if configuration_changed {
                existing.generation = existing.generation.saturating_add(1);
                existing.lifecycle = OutboundLifecycle::Discovered;
                // A configuration change must not silently keep traffic on a
                // changed proxy. The user re-enables after re-verification.
                existing.enabled = false;
                existing.health = None;
                existing.last_error = None;
                existing.updated_at_ms = now_ms;
                let state = existing.state(now_ms);
                self.emit(
                    id.clone(),
                    OutboundEventKind::ConfigurationChanged,
                    state,
                    "configuration changed; outbound disabled until re-verified",
                    now_ms,
                );
            }
            return Ok(id);
        }
        if self.outbounds.len() >= MAX_OUTBOUNDS {
            return Err(MeshError::with_context(
                ErrorCode::BufferPoolExhausted,
                "outbound registry is full",
            ));
        }
        let outbound = Outbound {
            id: id.clone(),
            provider_id: registration.provider_id,
            device_id: registration.device_id,
            kind: registration.kind,
            endpoint: registration.endpoint,
            capabilities: registration.capabilities,
            lifecycle: OutboundLifecycle::Discovered,
            authorization: registration.authorization,
            enabled: false,
            generation: 0,
            configuration_reference: registration.configuration_reference,
            secret_reference: registration.secret_reference,
            health: None,
            last_error: None,
            updated_at_ms: now_ms,
        };
        let state = outbound.state(now_ms);
        self.outbounds.insert(id.clone(), outbound);
        self.emit(
            id.clone(),
            OutboundEventKind::Discovered,
            state,
            "outbound discovered; not authorized or enabled automatically",
            now_ms,
        );
        Ok(id)
    }

    pub fn remove(&mut self, id: &OutboundId, now_ms: u64) -> bool {
        let removed = self.outbounds.remove(id).is_some();
        if removed {
            self.emit_removed(id.clone(), "outbound removed", now_ms);
        }
        removed
    }

    pub fn set_enabled(
        &mut self,
        id: &OutboundId,
        enabled: bool,
        now_ms: u64,
    ) -> Result<(), MeshError> {
        let outbound = self.outbounds.get_mut(id).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "outbound is not registered",
            )
        })?;
        outbound.enabled = enabled;
        outbound.updated_at_ms = now_ms;
        let state = outbound.state(now_ms);
        self.emit(
            id.clone(),
            OutboundEventKind::EnabledChanged,
            state,
            if enabled {
                "outbound enabled by user"
            } else {
                "outbound disabled by user"
            },
            now_ms,
        );
        Ok(())
    }

    pub fn begin_verification(&mut self, id: &OutboundId, now_ms: u64) -> Result<(), MeshError> {
        let outbound = self.outbounds.get_mut(id).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "outbound is not registered",
            )
        })?;
        outbound.begin_verification(now_ms)?;
        let state = outbound.state(now_ms);
        self.emit(
            id.clone(),
            OutboundEventKind::StateChanged,
            state,
            "verification started",
            now_ms,
        );
        Ok(())
    }

    pub fn mark_available(
        &mut self,
        id: &OutboundId,
        health: OutboundHealth,
    ) -> Result<(), MeshError> {
        let outbound = self.outbounds.get_mut(id).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "outbound is not registered",
            )
        })?;
        let now_ms = health.checked_at_ms;
        outbound.mark_available(health)?;
        let state = outbound.state(now_ms);
        self.emit(
            id.clone(),
            OutboundEventKind::HealthChanged,
            state,
            "real protocol verification succeeded",
            now_ms,
        );
        Ok(())
    }

    pub fn mark_degraded(
        &mut self,
        id: &OutboundId,
        detail: impl Into<String>,
        now_ms: u64,
    ) -> Result<(), MeshError> {
        let outbound = self.outbounds.get_mut(id).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "outbound is not registered",
            )
        })?;
        outbound.mark_degraded(detail, now_ms)?;
        let state = outbound.state(now_ms);
        self.emit(
            id.clone(),
            OutboundEventKind::HealthChanged,
            state,
            "outbound degraded",
            now_ms,
        );
        Ok(())
    }

    pub fn mark_unavailable(&mut self, id: &OutboundId, detail: impl Into<String>, now_ms: u64) {
        if let Some(outbound) = self.outbounds.get_mut(id) {
            outbound.mark_unavailable(detail, now_ms);
            let state = outbound.state(now_ms);
            self.emit(
                id.clone(),
                OutboundEventKind::HealthChanged,
                state,
                "outbound unavailable",
                now_ms,
            );
        }
    }

    pub fn grant(
        &mut self,
        id: &OutboundId,
        generation: u64,
        expires_at_ms: Option<u64>,
        now_ms: u64,
    ) -> Result<(), MeshError> {
        let outbound = self.outbounds.get_mut(id).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "outbound is not registered",
            )
        })?;
        outbound.authorization.grant(generation, expires_at_ms)?;
        let state = outbound.state(now_ms);
        self.emit(
            id.clone(),
            OutboundEventKind::AuthorizationChanged,
            state,
            "authorization granted",
            now_ms,
        );
        Ok(())
    }

    pub fn revoke_authorization(&mut self, id: &OutboundId, now_ms: u64) -> Result<(), MeshError> {
        let outbound = self.outbounds.get_mut(id).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "outbound is not registered",
            )
        })?;
        outbound.authorization.revoke(now_ms)?;
        let state = outbound.state(now_ms);
        self.emit(
            id.clone(),
            OutboundEventKind::AuthorizationChanged,
            state,
            "authorization revoked",
            now_ms,
        );
        Ok(())
    }

    pub fn select(
        &self,
        id: &OutboundId,
        capability: RequiredCapability,
        now_ms: u64,
        allow_degraded: bool,
    ) -> Result<&Outbound, SelectionError> {
        let outbound = self
            .outbounds
            .get(id)
            .ok_or(SelectionError::NotRegistered)?;
        if outbound.kind == OutboundKind::Reject {
            return Err(SelectionError::RejectPolicy);
        }
        if !outbound.enabled {
            return Err(SelectionError::Disabled);
        }
        if !outbound.authorization.authorized_at(now_ms) {
            return Err(match &outbound.authorization {
                OutboundAuthorization::Required {
                    revoked_at_ms: Some(_),
                    ..
                } => SelectionError::AuthorizationRevoked,
                _ => SelectionError::AuthorizationRequired,
            });
        }
        if !outbound.capabilities.supports(capability) {
            return Err(SelectionError::MissingCapability(capability));
        }
        match outbound.lifecycle {
            OutboundLifecycle::Available => Ok(outbound),
            OutboundLifecycle::Degraded if allow_degraded => Ok(outbound),
            _ => Err(SelectionError::Unavailable),
        }
    }

    fn emit(
        &mut self,
        outbound: OutboundId,
        kind: OutboundEventKind,
        state: OutboundState,
        detail: impl Into<String>,
        now_ms: u64,
    ) {
        self.next_event = self.next_event.saturating_add(1);
        let event = OutboundEvent {
            sequence: self.next_event,
            at_ms: now_ms,
            outbound,
            kind,
            state: Some(state),
            detail: detail.into(),
        };
        if self.events.len() >= MAX_OUTBOUND_EVENTS {
            self.events.remove(0);
        }
        self.events.push(event);
    }

    fn emit_removed(&mut self, outbound: OutboundId, detail: impl Into<String>, now_ms: u64) {
        self.next_event = self.next_event.saturating_add(1);
        let event = OutboundEvent {
            sequence: self.next_event,
            at_ms: now_ms,
            outbound,
            kind: OutboundEventKind::Removed,
            state: None,
            detail: detail.into(),
        };
        if self.events.len() >= MAX_OUTBOUND_EVENTS {
            self.events.remove(0);
        }
        self.events.push(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint() -> ProxyEndpoint {
        ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 7898,
        }
    }

    fn registration() -> OutboundRegistration {
        OutboundRegistration {
            provider_id: ProviderId::parse("efanapp").unwrap(),
            device_id: None,
            kind: OutboundKind::ThirdPartyProvider,
            endpoint: Some(endpoint()),
            capabilities: OutboundCapabilities {
                tcp: true,
                udp: false,
                ipv4: true,
                ipv6: false,
                dns: true,
                ..OutboundCapabilities::default()
            },
            authorization: OutboundAuthorization::requires_grant(),
            configuration_reference: Some("efanapp:auto".to_owned()),
            secret_reference: None,
        }
    }

    #[test]
    fn discovery_does_not_imply_authorization_or_enablement() {
        let mut registry = OutboundRegistry::new();
        let id = registry.register(registration(), 1).unwrap();
        let outbound = registry.get(&id).unwrap();
        assert_eq!(outbound.lifecycle, OutboundLifecycle::Discovered);
        assert!(!outbound.enabled);
        assert_eq!(outbound.state(1), OutboundState::NeedsAuthorization);
        assert_eq!(
            registry
                .select(&id, RequiredCapability::Tcp, 1, false)
                .unwrap_err(),
            SelectionError::Disabled
        );
        assert_eq!(registry.events()[0].kind, OutboundEventKind::Discovered);
    }

    #[test]
    fn verification_alone_does_not_enable_or_authorize() {
        let mut registry = OutboundRegistry::new();
        let id = registry.register(registration(), 1).unwrap();
        registry.begin_verification(&id, 2).unwrap();
        registry
            .mark_available(
                &id,
                OutboundHealth {
                    latency_ms: Some(4),
                    checked_at_ms: 3,
                    detail: "HTTP CONNECT accepted".to_owned(),
                },
            )
            .unwrap();
        assert_eq!(
            registry
                .select(&id, RequiredCapability::Tcp, 3, false)
                .unwrap_err(),
            SelectionError::Disabled
        );
        registry.set_enabled(&id, true, 4).unwrap();
        assert_eq!(
            registry
                .select(&id, RequiredCapability::Tcp, 4, false)
                .unwrap_err(),
            SelectionError::AuthorizationRequired
        );
        registry.grant(&id, 1, None, 5).unwrap();
        assert!(registry
            .select(&id, RequiredCapability::Tcp, 5, false)
            .is_ok());
    }

    #[test]
    fn missing_capability_is_not_a_direct_fallback() {
        let mut registry = OutboundRegistry::new();
        let id = registry.register(registration(), 1).unwrap();
        registry.begin_verification(&id, 2).unwrap();
        registry
            .mark_available(
                &id,
                OutboundHealth {
                    latency_ms: Some(4),
                    checked_at_ms: 3,
                    detail: "ok".to_owned(),
                },
            )
            .unwrap();
        registry.set_enabled(&id, true, 3).unwrap();
        registry.grant(&id, 1, None, 3).unwrap();
        assert_eq!(
            registry
                .select(&id, RequiredCapability::Udp, 3, false)
                .unwrap_err(),
            SelectionError::MissingCapability(RequiredCapability::Udp)
        );
        assert!(registry.get(&id).unwrap().enabled);
    }

    #[test]
    fn authorization_expiry_and_revocation_are_distinct() {
        let mut registry = OutboundRegistry::new();
        let id = registry.register(registration(), 1).unwrap();
        registry.grant(&id, 1, Some(10), 2).unwrap();
        registry.set_enabled(&id, true, 2).unwrap();
        registry.begin_verification(&id, 2).unwrap();
        registry
            .mark_available(
                &id,
                OutboundHealth {
                    latency_ms: None,
                    checked_at_ms: 2,
                    detail: "ok".to_owned(),
                },
            )
            .unwrap();
        assert!(registry
            .select(&id, RequiredCapability::Tcp, 9, false)
            .is_ok());
        assert_eq!(
            registry
                .select(&id, RequiredCapability::Tcp, 10, false)
                .unwrap_err(),
            SelectionError::AuthorizationRequired
        );
        let mut outbound = registry.get(&id).unwrap().clone();
        outbound.authorization.revoke(10).unwrap();
        assert!(outbound.authorization.is_revoked());
    }

    #[test]
    fn re_registration_is_deduplicated_and_config_change_resets_state() {
        let mut registry = OutboundRegistry::new();
        let id = registry.register(registration(), 1).unwrap();
        registry.register(registration(), 2).unwrap();
        assert_eq!(registry.len(), 1);
        registry.set_enabled(&id, true, 3).unwrap();
        registry.begin_verification(&id, 3).unwrap();
        registry
            .mark_available(
                &id,
                OutboundHealth {
                    latency_ms: None,
                    checked_at_ms: 3,
                    detail: "ok".to_owned(),
                },
            )
            .unwrap();
        let mut changed = registration();
        changed.configuration_reference = Some("efanapp:v2".to_owned());
        registry.register(changed, 4).unwrap();
        let outbound = registry.get(&id).unwrap();
        assert_eq!(outbound.generation, 1);
        assert_eq!(outbound.lifecycle, OutboundLifecycle::Discovered);
        assert!(!outbound.enabled);
        assert!(registry
            .events()
            .iter()
            .any(|event| event.kind == OutboundEventKind::ConfigurationChanged));
    }

    #[test]
    fn endpoint_change_is_a_new_identity() {
        let mut registry = OutboundRegistry::new();
        let first = registry.register(registration(), 1).unwrap();
        let mut changed = registration();
        changed.endpoint = Some(ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 7899,
        });
        let second = registry.register(changed, 2).unwrap();
        assert_ne!(first, second);
        assert_eq!(registry.len(), 2);
    }

    #[test]
    fn registration_is_bounded() {
        let mut registry = OutboundRegistry::new();
        for port in 1..=(MAX_OUTBOUNDS as u16) {
            let mut item = registration();
            item.endpoint = Some(ProxyEndpoint {
                host: "127.0.0.1".to_owned(),
                port,
            });
            registry.register(item, 1).unwrap();
        }
        let mut overflow = registration();
        overflow.endpoint = Some(ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 9999,
        });
        assert!(registry.register(overflow, 1).is_err());
    }
}
