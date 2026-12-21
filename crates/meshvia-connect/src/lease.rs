//! Bounded membership-authorization lease.
//!
//! The controller signs a membership snapshot with a lease TTL. The device
//! renews it through the signed event long-poll. If the controller cannot be
//! reached, the last grant expires after the TTL and the session fails closed;
//! a brief network wobble inside the TTL does not revoke anything. Absolute
//! expiry is clamped by the local receipt time, so a server clock that jumps
//! forward cannot shorten the lease and a backward jump cannot extend it.

use std::time::Duration;

use tokio::time::Instant;

use meshvia_types::{ErrorCode, MeshError};

use crate::control::{
    MembersResponse, AUTHORIZATION_LEASE_MS, MAX_AUTHORIZATION_LEASE_MS, MIN_AUTHORIZATION_LEASE_MS,
};
use crate::wire::MAX_CONTROL_CLOCK_SKEW_MS;

/// Safety margin subtracted from the advertised TTL so normal event-loop and
/// network scheduling cannot send a request just as the server-side lease ends.
const LEASE_SAFETY_MS: u64 = 1_000;

#[derive(Debug, Clone)]
pub struct AuthorizationLease {
    expires_at: Instant,
    ttl: Duration,
    epoch: u64,
    last_renewed: Instant,
    server_offset_ms: i64,
    clock_skew_suspected: bool,
}

impl AuthorizationLease {
    pub fn from_snapshot(
        now: Instant,
        local_now_ms: u64,
        snapshot: &MembersResponse,
    ) -> Result<Self, MeshError> {
        let ttl_ms = snapshot
            .lease_ttl_ms
            .clamp(MIN_AUTHORIZATION_LEASE_MS, MAX_AUTHORIZATION_LEASE_MS);
        if ttl_ms <= LEASE_SAFETY_MS {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "controller advertised an authorization lease that is too short",
            ));
        }
        let offset = snapshot.server_time_ms as i64 - local_now_ms as i64;
        let skew_suspected = offset.unsigned_abs() > MAX_CONTROL_CLOCK_SKEW_MS;
        let mut effective_ms = ttl_ms - LEASE_SAFETY_MS;
        if !skew_suspected {
            // When the clocks agree within the allowed window, also respect
            // the absolute server-side expiry translated into local time.
            let absolute_remaining =
                snapshot.server_time_ms as i64 + ttl_ms as i64 - local_now_ms as i64;
            if absolute_remaining <= 0 {
                return Err(MeshError::with_context(
                    ErrorCode::SessionExpired,
                    "controller membership lease is already expired",
                ));
            }
            effective_ms = effective_ms.min(absolute_remaining as u64);
        }
        if effective_ms < LEASE_SAFETY_MS {
            return Err(MeshError::with_context(
                ErrorCode::SessionExpired,
                "controller membership lease expires too soon to be usable",
            ));
        }
        Ok(Self {
            expires_at: now + Duration::from_millis(effective_ms),
            ttl: Duration::from_millis(ttl_ms),
            epoch: snapshot.network.epoch,
            last_renewed: now,
            server_offset_ms: offset,
            clock_skew_suspected: skew_suspected,
        })
    }

    /// Renews from a signed, verified snapshot. A lower epoch than the current
    /// one is a replay/rollback and is rejected.
    pub fn renew(
        &mut self,
        now: Instant,
        local_now_ms: u64,
        snapshot: &MembersResponse,
    ) -> Result<(), MeshError> {
        if snapshot.network.epoch < self.epoch {
            return Err(MeshError::with_context(
                ErrorCode::ReplayDetected,
                "controller membership epoch went backwards",
            ));
        }
        let renewed = Self::from_snapshot(now, local_now_ms, snapshot)?;
        *self = renewed;
        Ok(())
    }

    pub fn is_expired_at(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub fn is_expired(&self) -> bool {
        self.is_expired_at(Instant::now())
    }

    pub fn remaining_ms_at(&self, now: Instant) -> u64 {
        self.expires_at.saturating_duration_since(now).as_millis() as u64
    }

    pub fn remaining_ms(&self) -> u64 {
        self.remaining_ms_at(Instant::now())
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn ttl_ms(&self) -> u64 {
        self.ttl.as_millis() as u64
    }

    pub fn last_renewed(&self) -> Instant {
        self.last_renewed
    }

    pub fn server_offset_ms(&self) -> i64 {
        self.server_offset_ms
    }

    pub fn clock_skew_suspected(&self) -> bool {
        self.clock_skew_suspected
    }
}

impl Default for AuthorizationLease {
    fn default() -> Self {
        Self {
            expires_at: Instant::now(),
            ttl: Duration::from_millis(AUTHORIZATION_LEASE_MS),
            epoch: 0,
            last_renewed: Instant::now(),
            server_offset_ms: 0,
            clock_skew_suspected: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{MemberInfo, NetworkInfo};
    use crate::wire::now_ms;
    use meshvia_types::NetworkId;

    fn snapshot(lease_ttl_ms: u64, epoch: u64, server_time_ms: u64) -> MembersResponse {
        MembersResponse {
            network: NetworkInfo {
                network_id: NetworkId::from_bytes([4; 16]),
                name: "test".to_owned(),
                role: "member".to_owned(),
                epoch,
                created_at_ms: 1,
            },
            members: Vec::<MemberInfo>::new(),
            revoked: Vec::new(),
            server_time_ms,
            lease_ttl_ms,
        }
    }

    #[test]
    fn lease_renews_and_expires_on_a_controllable_clock() {
        let base = Instant::now();
        let local = now_ms();
        let mut lease =
            AuthorizationLease::from_snapshot(base, local, &snapshot(10_000, 3, local)).unwrap();
        assert_eq!(lease.epoch(), 3);
        assert!(!lease.is_expired_at(base + Duration::from_secs(8)));
        assert!(lease.is_expired_at(base + Duration::from_secs(9)));

        lease
            .renew(
                base + Duration::from_secs(5),
                local + 5_000,
                &snapshot(10_000, 4, local + 5_000),
            )
            .unwrap();
        assert_eq!(lease.epoch(), 4);
        assert!(!lease.is_expired_at(base + Duration::from_secs(13)));
        assert!(lease.is_expired_at(base + Duration::from_secs(14)));
    }

    #[test]
    fn stale_epoch_cannot_roll_back_a_lease() {
        let base = Instant::now();
        let local = now_ms();
        let mut lease =
            AuthorizationLease::from_snapshot(base, local, &snapshot(10_000, 5, local)).unwrap();
        assert_eq!(
            lease
                .renew(
                    base + Duration::from_secs(1),
                    local + 1_000,
                    &snapshot(10_000, 4, local + 1_000)
                )
                .unwrap_err()
                .code,
            ErrorCode::ReplayDetected
        );
    }

    #[test]
    fn server_clock_skew_is_bounded_not_trusted_blindly() {
        let base = Instant::now();
        let local = now_ms();
        // Server claims to be an hour behind; the local receipt TTL is still
        // used and the skew is recorded for diagnostics.
        let lease =
            AuthorizationLease::from_snapshot(base, local, &snapshot(10_000, 1, local - 3_600_000))
                .unwrap();
        assert!(lease.clock_skew_suspected());
        assert!(lease.server_offset_ms() < 0);
        assert!(!lease.is_expired_at(base + Duration::from_secs(8)));
        assert!(lease.is_expired_at(base + Duration::from_secs(9)));

        // An already-expired absolute lease is rejected when clocks agree.
        let error =
            AuthorizationLease::from_snapshot(base, local, &snapshot(10_000, 1, local - 9_500))
                .unwrap_err();
        assert_eq!(error.code, ErrorCode::SessionExpired);
    }
}
