//! Relay ticket renewal lifecycle.
//!
//! A relay ticket is a short controller-signed authorization (production TTL
//! is two minutes). The relay token is the stable routing secret for one P1
//! session; the ticket generation and expiry are the renewable authorization.
//! This module owns the scheduling and state transitions only: the connection
//! session performs the controller fetch and relay registration I/O, and feeds
//! their results back here. All time inputs are explicit so the lifecycle is
//! testable with a controlled clock.
//!
//! Invariants:
//! - A ticket never extends a session beyond the expiry the controller signed.
//! - A response that does not advance the expiry is not treated as a renewal;
//!   the caller retries rather than reporting a false success.
//! - A stale generation cannot roll the authorization back.
//! - Retries are bounded per attempt, use exponential backoff with jitter, and
//!   stop when the ticket expires. There is no "renew forever with an expired
//!   ticket" path.

use serde::Serialize;

use meshvia_types::{ErrorCode, MeshError, NetworkId};

use crate::control::RelayTicketBody;
use crate::identity::DeviceId;
use crate::wire::{SessionId, SignedByController, CONTROLLER_KIND_RELAY_TICKET};

/// Renew early enough to survive several failed controller round-trips, but
/// never so early that the controller has not entered its renewal window.
pub const RENEW_LEAD_MAX_MS: u64 = 45_000;
pub const RENEW_LEAD_MIN_MS: u64 = 5_000;
const RETRY_MIN_MS: u64 = 2_000;
const RETRY_MAX_MS: u64 = 30_000;
/// A controller ticket response that does not extend the current expiry is
/// retried at this cadence until the controller starts a new window.
const NON_ADVANCING_RETRY_MS: u64 = 10_000;
const FETCH_DEADLINE_MS: u64 = 15_000;
pub const REGISTRATION_RETRY_MS: u64 = 3_000;
const REGISTRATION_RETRY_MAX_MS: u64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayTicketState {
    Valid,
    RenewalDue,
    Renewing,
    NewTicketAccepted,
    RelayRegistrationUpdated,
    Expired,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayRegistrationState {
    NotAttempted,
    Pending,
    Confirmed,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayTicketExpectation {
    pub network_id: NetworkId,
    pub session_id: SessionId,
    pub device_id: DeviceId,
    pub slot: u8,
    pub relay_token: [u8; 32],
}

impl RelayTicketExpectation {
    pub fn from_ticket(ticket: &SignedByController<RelayTicketBody>) -> Result<Self, MeshError> {
        let relay_token: [u8; 32] = hex::decode(&ticket.body.relay_token)
            .map_err(|_| MeshError::new(ErrorCode::RelayRejected))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::RelayRejected))?;
        Ok(Self {
            network_id: ticket.body.network_id,
            session_id: ticket.body.session_id,
            device_id: ticket.body.device_id,
            slot: ticket.body.slot,
            relay_token,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RelayTicketStatus {
    /// Transport endpoints pinned at session creation. Token renewal does not
    /// migrate the existing UDP/WSS transports to another server.
    pub relay_endpoint: String,
    pub relay_wss_endpoint: Option<String>,
    pub state: RelayTicketState,
    pub generation: u64,
    pub expires_at_ms: u64,
    pub remaining_ms: u64,
    pub renew_at_ms: u64,
    pub renewals: u64,
    pub renewal_failures: u64,
    pub last_renewal_at_ms: Option<u64>,
    pub registration: RelayRegistrationState,
    pub last_registration_at_ms: Option<u64>,
    pub last_error: Option<MeshError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketAction {
    None,
    StartFetch,
    ResendRegistration,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketAcceptance {
    Accepted,
    NotAdvanced,
}

#[derive(Debug, Clone)]
pub struct RelayTicketLifecycle {
    expectation: RelayTicketExpectation,
    relay_endpoint: String,
    relay_wss_endpoint: Option<String>,
    expires_at_ms: u64,
    issued_at_ms: u64,
    generation: u64,
    renew_at_ms: u64,
    /// Stable per-device/per-session jitter seed. Generation is deliberately
    /// not the seed: both peers of one session share a generation, and many
    /// devices starting together would otherwise renew in lockstep.
    jitter_seed: u64,
    state: RelayTicketState,
    renewals: u64,
    renewal_failures: u64,
    last_renewal_at_ms: Option<u64>,
    registration: RelayRegistrationState,
    last_registration_at_ms: Option<u64>,
    last_error: Option<MeshError>,
    attempt: u32,
    next_attempt_ms: u64,
    fetch_started_ms: Option<u64>,
    next_registration_ms: u64,
    registration_attempts: u32,
}

impl RelayTicketLifecycle {
    pub fn new(
        ticket: &SignedByController<RelayTicketBody>,
        now_ms: u64,
    ) -> Result<Self, MeshError> {
        let expectation = RelayTicketExpectation::from_ticket(ticket)?;
        let relay_wss_endpoint = ticket
            .body
            .relay_wss_url
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map(|value| {
                let invalid = || {
                    MeshError::with_context(ErrorCode::RelayRejected, "invalid relay WSS endpoint")
                };
                let url = url::Url::parse(value).map_err(|_| invalid())?;
                // Status only needs the network authority. Never publish URL
                // paths, query parameters or credentials as route metadata.
                Ok(format!(
                    "{}:{}",
                    url.host().ok_or_else(invalid)?,
                    url.port_or_known_default().ok_or_else(invalid)?
                ))
            })
            .transpose()?;
        let expires_at_ms = ticket.body.expires_at_ms;
        let issued_at_ms = ticket.issued_at_ms;
        let generation = ticket.body.ticket_generation;
        let jitter_seed = ticket_jitter_seed(ticket);
        let renew_at_ms = renew_at(expires_at_ms, issued_at_ms, jitter_seed);
        let state = if now_ms >= expires_at_ms {
            RelayTicketState::Expired
        } else if now_ms >= renew_at_ms {
            RelayTicketState::RenewalDue
        } else {
            RelayTicketState::Valid
        };
        Ok(Self {
            expectation,
            relay_endpoint: ticket.body.relay_endpoint.clone(),
            relay_wss_endpoint,
            expires_at_ms,
            issued_at_ms,
            generation,
            renew_at_ms,
            jitter_seed,
            state,
            renewals: 0,
            renewal_failures: 0,
            last_renewal_at_ms: None,
            registration: RelayRegistrationState::NotAttempted,
            last_registration_at_ms: None,
            last_error: None,
            attempt: 0,
            next_attempt_ms: now_ms,
            fetch_started_ms: None,
            next_registration_ms: now_ms,
            registration_attempts: 0,
        })
    }

    pub fn expectation(&self) -> RelayTicketExpectation {
        self.expectation
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    pub fn is_usable(&self, now_ms: u64) -> bool {
        !matches!(
            self.state,
            RelayTicketState::Expired | RelayTicketState::Failed
        ) && now_ms < self.expires_at_ms
    }

    pub fn status(&self, now_ms: u64) -> RelayTicketStatus {
        RelayTicketStatus {
            relay_endpoint: self.relay_endpoint.clone(),
            relay_wss_endpoint: self.relay_wss_endpoint.clone(),
            state: self.state,
            generation: self.generation,
            expires_at_ms: self.expires_at_ms,
            remaining_ms: self.expires_at_ms.saturating_sub(now_ms),
            renew_at_ms: self.renew_at_ms,
            renewals: self.renewals,
            renewal_failures: self.renewal_failures,
            last_renewal_at_ms: self.last_renewal_at_ms,
            registration: self.registration,
            last_registration_at_ms: self.last_registration_at_ms,
            last_error: self.last_error.clone(),
        }
    }

    /// Advances timers. The caller must feed the returned action to the
    /// transport layer: fetch from the controller or send relay registrations.
    pub fn on_tick(&mut self, now_ms: u64) -> TicketAction {
        if matches!(
            self.state,
            RelayTicketState::Expired | RelayTicketState::Failed
        ) {
            return TicketAction::Expired;
        }
        if now_ms >= self.expires_at_ms {
            self.expire(now_ms, "relay ticket expired before renewal completed");
            return TicketAction::Expired;
        }
        if self.state == RelayTicketState::RelayRegistrationUpdated {
            // The acknowledgement has been observed. Settle back to the normal
            // state so the status reflects a completed update, not a perpetual
            // transitional label.
            self.state = RelayTicketState::Valid;
        }
        if self.state == RelayTicketState::Renewing {
            let timed_out = self
                .fetch_started_ms
                .map(|started| now_ms.saturating_sub(started) >= FETCH_DEADLINE_MS)
                .unwrap_or(true);
            if !timed_out {
                return TicketAction::None;
            }
            self.fetch_started_ms = None;
            self.record_failure(
                now_ms,
                MeshError::with_context(
                    ErrorCode::ControllerUnavailable,
                    "relay ticket renewal exceeded its deadline",
                ),
            );
        }
        if self.state == RelayTicketState::NewTicketAccepted
            && self.registration != RelayRegistrationState::Confirmed
            && now_ms >= self.next_registration_ms
        {
            return TicketAction::ResendRegistration;
        }
        if matches!(
            self.state,
            RelayTicketState::Valid | RelayTicketState::RenewalDue
        ) && now_ms >= self.renew_at_ms
            && now_ms >= self.next_attempt_ms
        {
            self.state = RelayTicketState::Renewing;
            self.fetch_started_ms = Some(now_ms);
            self.attempt = self.attempt.saturating_add(1);
            return TicketAction::StartFetch;
        }
        TicketAction::None
    }

    /// Records a controller response. The caller must have verified the
    /// controller signature against its pinned key before calling this; the
    /// ticket's own controller window is verified here as a second check.
    pub fn on_fetch_result(
        &mut self,
        now_ms: u64,
        result: Result<SignedByController<RelayTicketBody>, MeshError>,
    ) -> Result<TicketAcceptance, MeshError> {
        self.fetch_started_ms = None;
        let ticket = match result {
            Ok(ticket) => ticket,
            Err(error) => {
                if is_terminal_auth_error(&error) {
                    self.state = RelayTicketState::Failed;
                    self.last_error = Some(error.clone());
                    return Err(error);
                }
                self.record_failure(now_ms, error);
                return Ok(TicketAcceptance::NotAdvanced);
            }
        };
        if let Err(error) = self.validate_ticket(&ticket, now_ms) {
            if is_terminal_auth_error(&error) {
                self.state = RelayTicketState::Failed;
                self.last_error = Some(error.clone());
                return Err(error);
            }
            self.record_failure(now_ms, error);
            return Ok(TicketAcceptance::NotAdvanced);
        }
        let body = &ticket.body;
        if body.ticket_generation == self.generation && body.expires_at_ms <= self.expires_at_ms {
            // The controller has not entered its next window yet. This is not
            // success: keep the current ticket and try again shortly.
            self.state = RelayTicketState::RenewalDue;
            self.next_attempt_ms = now_ms.saturating_add(NON_ADVANCING_RETRY_MS);
            self.last_error = None;
            return Ok(TicketAcceptance::NotAdvanced);
        }
        if body.ticket_generation < self.generation || body.expires_at_ms <= self.expires_at_ms {
            self.record_failure(
                now_ms,
                MeshError::with_context(
                    ErrorCode::RelayRejected,
                    "controller returned an older relay ticket",
                ),
            );
            return Ok(TicketAcceptance::NotAdvanced);
        }
        self.generation = body.ticket_generation;
        self.expires_at_ms = body.expires_at_ms;
        self.issued_at_ms = ticket.issued_at_ms;
        self.renew_at_ms = renew_at(self.expires_at_ms, self.issued_at_ms, self.jitter_seed);
        self.state = RelayTicketState::NewTicketAccepted;
        self.renewals = self.renewals.saturating_add(1);
        self.last_renewal_at_ms = Some(now_ms);
        self.last_error = None;
        self.attempt = 0;
        self.next_attempt_ms = now_ms;
        self.registration = RelayRegistrationState::Pending;
        self.registration_attempts = 0;
        self.next_registration_ms = now_ms;
        Ok(TicketAcceptance::Accepted)
    }

    fn validate_ticket(
        &self,
        ticket: &SignedByController<RelayTicketBody>,
        now_ms: u64,
    ) -> Result<(), MeshError> {
        ticket.verify(None, CONTROLLER_KIND_RELAY_TICKET)?;
        let body = &ticket.body;
        if body.network_id != self.expectation.network_id
            || body.session_id != self.expectation.session_id
            || body.device_id != self.expectation.device_id
            || body.slot != self.expectation.slot
        {
            return Err(MeshError::with_context(
                ErrorCode::RelayRejected,
                "renewed relay ticket is bound to another network, device or session",
            ));
        }
        let token: [u8; 32] = hex::decode(&body.relay_token)
            .map_err(|_| MeshError::new(ErrorCode::RelayRejected))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::RelayRejected))?;
        if token != self.expectation.relay_token {
            return Err(MeshError::with_context(
                ErrorCode::RelayRejected,
                "renewed relay ticket changed the session relay token",
            ));
        }
        if body.expires_at_ms <= now_ms {
            return Err(MeshError::with_context(
                ErrorCode::RelayRejected,
                "renewed relay ticket is already expired",
            ));
        }
        Ok(())
    }

    fn record_failure(&mut self, now_ms: u64, error: MeshError) {
        self.renewal_failures = self.renewal_failures.saturating_add(1);
        self.last_error = Some(error);
        self.state = RelayTicketState::RenewalDue;
        self.next_attempt_ms = now_ms.saturating_add(retry_delay_ms(self.attempt, now_ms));
    }

    fn expire(&mut self, now_ms: u64, context: &str) {
        self.state = RelayTicketState::Expired;
        self.last_error = Some(MeshError::with_context(
            ErrorCode::RelayUnavailable,
            format!("{context} at {now_ms}"),
        ));
        self.registration = RelayRegistrationState::Rejected;
    }

    pub fn on_registration_sent(&mut self, now_ms: u64) {
        self.registration = RelayRegistrationState::Pending;
        self.registration_attempts = self.registration_attempts.saturating_add(1);
        let shift = self.registration_attempts.saturating_sub(1).min(3);
        let delay = REGISTRATION_RETRY_MS
            .saturating_mul(1u64 << shift)
            .min(REGISTRATION_RETRY_MAX_MS);
        self.next_registration_ms = now_ms.saturating_add(delay);
    }

    /// No relay transport is connected right now, so there is nothing to update
    /// at the relay. The new ticket is still stored for the next registration
    /// attempt, and the renewal cycle settles instead of waiting forever for an
    /// acknowledgement that cannot arrive.
    pub fn on_registration_not_connected(&mut self) {
        self.registration = RelayRegistrationState::NotAttempted;
        if self.state == RelayTicketState::NewTicketAccepted {
            self.state = RelayTicketState::Valid;
        }
    }

    pub fn on_ack(&mut self, now_ms: u64, generation: u64, expires_at_ms: u64) -> bool {
        if generation < self.generation || expires_at_ms < self.expires_at_ms {
            return false;
        }
        self.registration = RelayRegistrationState::Confirmed;
        self.last_registration_at_ms = Some(now_ms);
        if self.state == RelayTicketState::NewTicketAccepted {
            self.state = RelayTicketState::RelayRegistrationUpdated;
        }
        true
    }

    /// When the relay rejects a registration the authorization may still be
    /// valid on another transport; expose the rejection without pretending the
    /// update succeeded.
    pub fn on_registration_rejected(&mut self, now_ms: u64, error: MeshError) {
        self.registration = RelayRegistrationState::Rejected;
        self.last_error = Some(error);
        self.next_registration_ms = now_ms.saturating_add(REGISTRATION_RETRY_MAX_MS);
    }

    /// Next time the session loop must run the renewal timers, even without
    /// application traffic. Bounded to one second so normal keepalive cadence is
    /// unchanged.
    pub fn next_deadline_ms(&self, now_ms: u64) -> u64 {
        let mut next = now_ms.saturating_add(1_000).min(self.expires_at_ms);
        if self.state == RelayTicketState::Renewing {
            if let Some(started) = self.fetch_started_ms {
                next = next.min(started.saturating_add(FETCH_DEADLINE_MS));
            }
        } else {
            next = next.min(self.renew_at_ms);
            next = next.min(self.next_attempt_ms.max(now_ms));
        }
        if self.state == RelayTicketState::NewTicketAccepted
            && self.registration != RelayRegistrationState::Confirmed
        {
            next = next.min(self.next_registration_ms);
        }
        next
    }
}

fn ticket_jitter_seed(ticket: &SignedByController<RelayTicketBody>) -> u64 {
    // FNV-1a over device and session identity. This is scheduling jitter only;
    // it is not an authorization or cryptographic value.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in ticket
        .body
        .device_id
        .as_bytes()
        .iter()
        .chain(ticket.body.session_id.as_bytes().iter())
    {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

fn renew_at(expires_at_ms: u64, issued_at_ms: u64, seed: u64) -> u64 {
    let ttl = expires_at_ms.saturating_sub(issued_at_ms);
    expires_at_ms.saturating_sub(renewal_lead_ms(ttl, seed))
}

/// Renewal lead in milliseconds for a ticket with `ttl_ms` signed lifetime.
///
/// The lead must always be strictly inside the second half of the lifetime:
/// the controller only starts a new grant window once the remaining validity is
/// at most half the TTL. It is capped at 45 seconds for normal two-minute
/// tickets and shrinks naturally for short test/soak tickets.
pub fn renewal_lead_ms(ttl_ms: u64, seed: u64) -> u64 {
    let desired = (ttl_ms.saturating_mul(2) / 5).clamp(RENEW_LEAD_MIN_MS, RENEW_LEAD_MAX_MS);
    let base = desired.min((ttl_ms / 2).saturating_sub(1).max(1));
    let jitter_span = (base / 4).max(1);
    base.saturating_sub(seed % jitter_span)
}

fn retry_delay_ms(attempt: u32, now_ms: u64) -> u64 {
    let shift = attempt.saturating_sub(1).min(4);
    let base = RETRY_MIN_MS.saturating_mul(1u64 << shift).min(RETRY_MAX_MS);
    // Per-device jitter avoids a synchronized retry storm after a controller
    // outage. It only shortens the delay.
    let jitter_span = (base / 4).max(1);
    base.saturating_sub(now_ms.rotate_left(17) % jitter_span)
}

fn is_terminal_auth_error(error: &MeshError) -> bool {
    matches!(
        error.code,
        ErrorCode::DeviceRevoked | ErrorCode::NetworkUnauthorized | ErrorCode::UntrustedDevice
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use meshvia_types::NetworkId;

    use crate::identity::DeviceIdentity;
    use crate::wire::now_ms;

    fn ticket(
        key: &SigningKey,
        identity: &DeviceIdentity,
        generation: u64,
        expires_at_ms: u64,
        token: &str,
    ) -> SignedByController<RelayTicketBody> {
        SignedByController::sign(
            RelayTicketBody {
                version: crate::wire::P1_WIRE_VERSION,
                network_id: NetworkId::from_bytes([9; 16]),
                session_id: SessionId::from_bytes([7; 16]),
                relay_token: token.to_owned(),
                relay_endpoint: "127.0.0.1:9500".to_owned(),
                relay_wss_url: None,
                device_id: identity.device_id(),
                device_public: hex::encode(identity.identity_public()),
                slot: 0,
                expires_at_ms,
                ticket_generation: generation,
            },
            CONTROLLER_KIND_RELAY_TICKET,
            600_000,
            key,
        )
        .unwrap()
    }

    fn expect(identity: &DeviceIdentity, token: &str) -> RelayTicketExpectation {
        RelayTicketExpectation {
            network_id: NetworkId::from_bytes([9; 16]),
            session_id: SessionId::from_bytes([7; 16]),
            device_id: identity.device_id(),
            slot: 0,
            relay_token: hex::decode(token).unwrap().try_into().unwrap(),
        }
    }

    #[test]
    fn status_preserves_fallback_endpoints_without_exposing_the_relay_token() {
        let key = SigningKey::generate(&mut crate::os_rng());
        let identity = DeviceIdentity::generate();
        let now = now_ms();
        let mut first = ticket(&key, &identity, 1, now + 120_000, &"11".repeat(32));
        first.body.relay_wss_url =
            Some("wss://relay.example.com/meshvia/relay?private=test-only".to_owned());
        let first =
            SignedByController::sign(first.body, CONTROLLER_KIND_RELAY_TICKET, 600_000, &key)
                .unwrap();
        let lifecycle = RelayTicketLifecycle::new(&first, now).unwrap();
        let status = serde_json::to_value(lifecycle.status(now)).unwrap();
        assert_eq!(status["relay_endpoint"], "127.0.0.1:9500");
        assert_eq!(status["relay_wss_endpoint"], "relay.example.com:443");
        assert!(status.get("relay_wss_url").is_none());
        assert!(status.get("relay_token").is_none());
    }

    #[test]
    fn renews_before_expiry_and_advances_generation() {
        let key = SigningKey::generate(&mut crate::os_rng());
        let identity = DeviceIdentity::generate();
        let token = "11".repeat(32);
        let now = now_ms();
        let first = ticket(&key, &identity, 1, now + 120_000, &token);
        let mut lifecycle = RelayTicketLifecycle::new(&first, now).unwrap();
        assert_eq!(lifecycle.status(now).state, RelayTicketState::Valid);
        assert!(lifecycle.status(now).renew_at_ms < now + 120_000);
        let renew_at = lifecycle.status(now).renew_at_ms;
        assert_eq!(lifecycle.on_tick(renew_at - 1), TicketAction::None);
        assert_eq!(lifecycle.on_tick(renew_at), TicketAction::StartFetch);
        assert_eq!(lifecycle.status(renew_at).state, RelayTicketState::Renewing);

        let renewed = ticket(&key, &identity, 2, renew_at + 120_000, &token);
        assert_eq!(
            lifecycle
                .on_fetch_result(renew_at + 100, Ok(renewed))
                .unwrap(),
            TicketAcceptance::Accepted
        );
        let status = lifecycle.status(renew_at + 100);
        assert_eq!(status.generation, 2);
        assert_eq!(status.renewals, 1);
        assert_eq!(status.state, RelayTicketState::NewTicketAccepted);
        assert_eq!(
            lifecycle.on_tick(renew_at + 100),
            TicketAction::ResendRegistration
        );
        lifecycle.on_registration_sent(renew_at + 100);
        assert!(lifecycle.on_ack(renew_at + 200, 2, renew_at + 120_000));
        assert_eq!(
            lifecycle.status(renew_at + 200).registration,
            RelayRegistrationState::Confirmed
        );
        assert_eq!(lifecycle.on_tick(renew_at + 200), TicketAction::None);
        assert_eq!(
            lifecycle.status(renew_at + 300).state,
            RelayTicketState::Valid
        );
    }

    #[test]
    fn repeated_renewals_keep_advancing() {
        let key = SigningKey::generate(&mut crate::os_rng());
        let identity = DeviceIdentity::generate();
        let token = "22".repeat(32);
        let mut now = 2_000_000;
        let mut current = ticket(&key, &identity, 1, now + 120_000, &token);
        let mut lifecycle = RelayTicketLifecycle::new(&current, now).unwrap();
        for generation in 2..=6 {
            let renew_at = lifecycle.status(now).renew_at_ms;
            assert_eq!(lifecycle.on_tick(renew_at), TicketAction::StartFetch);
            current = ticket(&key, &identity, generation, renew_at + 120_000, &token);
            assert_eq!(
                lifecycle
                    .on_fetch_result(renew_at + 50, Ok(current.clone()))
                    .unwrap(),
                TicketAcceptance::Accepted
            );
            assert!(lifecycle.on_ack(renew_at + 60, generation, current.body.expires_at_ms));
            now = renew_at + 60;
        }
        assert_eq!(lifecycle.status(now).renewals, 5);
        assert_eq!(lifecycle.status(now).generation, 6);
        assert_eq!(lifecycle.status(now).renewal_failures, 0);
    }

    #[test]
    fn stale_ticket_and_stale_generation_are_rejected() {
        let key = SigningKey::generate(&mut crate::os_rng());
        let identity = DeviceIdentity::generate();
        let token = "33".repeat(32);
        let now = now_ms();
        let first = ticket(&key, &identity, 2, now + 120_000, &token);
        let mut lifecycle = RelayTicketLifecycle::new(&first, now).unwrap();
        let renew_at = lifecycle.status(now).renew_at_ms;
        lifecycle.on_tick(renew_at);

        let older = ticket(&key, &identity, 1, renew_at + 240_000, &token);
        assert_eq!(
            lifecycle.on_fetch_result(renew_at + 1, Ok(older)).unwrap(),
            TicketAcceptance::NotAdvanced
        );
        assert_eq!(lifecycle.status(renew_at + 1).generation, 2);

        let non_advancing = ticket(&key, &identity, 2, now + 120_000, &token);
        assert_eq!(
            lifecycle
                .on_fetch_result(renew_at + 2, Ok(non_advancing))
                .unwrap(),
            TicketAcceptance::NotAdvanced
        );

        let wrong_token = ticket(&key, &identity, 3, renew_at + 240_000, &"44".repeat(32));
        assert_eq!(
            lifecycle
                .on_fetch_result(renew_at + 3, Ok(wrong_token))
                .unwrap(),
            TicketAcceptance::NotAdvanced
        );
        assert_eq!(lifecycle.status(renew_at + 3).generation, 2);
    }

    #[test]
    fn controller_outage_retries_then_expires_fail_closed() {
        let key = SigningKey::generate(&mut crate::os_rng());
        let identity = DeviceIdentity::generate();
        let token = "55".repeat(32);
        let now = now_ms();
        let first = ticket(&key, &identity, 1, now + 120_000, &token);
        let mut lifecycle = RelayTicketLifecycle::new(&first, now).unwrap();
        let renew_at = lifecycle.status(now).renew_at_ms;
        assert_eq!(lifecycle.on_tick(renew_at), TicketAction::StartFetch);
        assert_eq!(
            lifecycle
                .on_fetch_result(
                    renew_at + 10,
                    Err(MeshError::with_context(
                        ErrorCode::ControllerUnavailable,
                        "test outage",
                    ))
                )
                .unwrap(),
            TicketAcceptance::NotAdvanced
        );
        let status = lifecycle.status(renew_at + 10);
        assert_eq!(status.state, RelayTicketState::RenewalDue);
        assert_eq!(status.renewal_failures, 1);
        assert!(status.last_error.is_some());
        assert!(lifecycle.is_usable(renew_at + 10));

        // No retry is allowed before the backoff deadline.
        assert_eq!(lifecycle.on_tick(renew_at + 11), TicketAction::None);
        // At the signed expiry, the authorization is gone.
        assert_eq!(lifecycle.on_tick(now + 120_000), TicketAction::Expired);
        assert!(!lifecycle.is_usable(now + 120_000));
        assert_eq!(
            lifecycle.status(now + 120_000).state,
            RelayTicketState::Expired
        );
    }

    #[test]
    fn revocation_is_terminal_and_never_renewed() {
        let key = SigningKey::generate(&mut crate::os_rng());
        let identity = DeviceIdentity::generate();
        let token = "66".repeat(32);
        let now = now_ms();
        let first = ticket(&key, &identity, 1, now + 120_000, &token);
        let mut lifecycle = RelayTicketLifecycle::new(&first, now).unwrap();
        let renew_at = lifecycle.status(now).renew_at_ms;
        lifecycle.on_tick(renew_at);
        let error = lifecycle
            .on_fetch_result(
                renew_at + 10,
                Err(MeshError::with_context(
                    ErrorCode::DeviceRevoked,
                    "device revoked",
                )),
            )
            .expect_err("revocation must terminate the renewal loop");
        assert_eq!(error.code, ErrorCode::DeviceRevoked);
        assert_eq!(
            lifecycle.status(renew_at + 10).state,
            RelayTicketState::Failed
        );
        assert!(!lifecycle.is_usable(renew_at + 10));
    }

    #[test]
    fn renewal_lead_never_enters_the_controllers_old_window() {
        for ttl in [1_000u64, 6_000, 60_000, 120_000, 4_200_000] {
            for seed in [0u64, 1, 7, 99, 12345] {
                let lead = renewal_lead_ms(ttl, seed);
                assert!(lead > 0, "ttl={ttl} seed={seed}");
                assert!(
                    lead <= ttl / 2,
                    "ttl={ttl} seed={seed} lead={lead} enters the old window"
                );
                let expires = 10_000_000 + ttl;
                let remaining = expires - renew_at(expires, 10_000_000, seed);
                assert_eq!(remaining, lead);
            }
        }
    }

    #[test]
    fn renewal_jitter_is_stable_per_device_and_differs_between_devices() {
        let key = SigningKey::generate(&mut crate::os_rng());
        let identity_a = DeviceIdentity::generate();
        let identity_b = DeviceIdentity::generate();
        let token = "88".repeat(32);
        let now = now_ms();
        let ticket_a = ticket(&key, &identity_a, 1, now + 120_000, &token);
        let ticket_b = ticket(&key, &identity_b, 1, now + 120_000, &token);
        let first = RelayTicketLifecycle::new(&ticket_a, now).unwrap();
        let repeat = RelayTicketLifecycle::new(&ticket_a, now).unwrap();
        let other = RelayTicketLifecycle::new(&ticket_b, now).unwrap();
        assert_eq!(first.jitter_seed, repeat.jitter_seed);
        assert_ne!(first.jitter_seed, other.jitter_seed);
        assert_eq!(
            first.status(now).renew_at_ms,
            repeat.status(now).renew_at_ms
        );
    }

    #[test]
    fn expectation_matches_ticket_identity() {
        let key = SigningKey::generate(&mut crate::os_rng());
        let identity = DeviceIdentity::generate();
        let token = "77".repeat(32);
        let value = ticket(&key, &identity, 1, 6_000_000, &token);
        let expectation = RelayTicketExpectation::from_ticket(&value).unwrap();
        assert_eq!(expectation, expect(&identity, &token));
    }
}
