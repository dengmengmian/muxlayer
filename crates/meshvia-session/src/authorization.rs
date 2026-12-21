//! Membership authorization monitor for a live P1 session.
//!
//! The monitor keeps a signed controller membership snapshot fresh. Every
//! accepted snapshot renews a bounded lease. A revocation push closes the
//! session immediately; if the controller becomes unreachable, the last valid
//! lease expires and the session fails closed. Membership state never becomes a
//! second, long-lived truth source: the controller-signed snapshot remains the
//! authority and this module only enforces its bounded validity.
//!
//! Renewal is bounded by the lease, not the other way around. The long-poll is
//! only a transport for a fresh snapshot: it is never started unless the whole
//! controller wait plus the network grace fits in the remaining renewal budget,
//! and a short `members` request is used for the final renewal window. A long
//! poll that the client would cut before the controller can answer is not a
//! renewal attempt: it spends the budget that the short refresh needs. The
//! final fraction of a still-valid lease is never abandoned just because a
//! retry would be tight: the lease itself (not the monitor) owns the safety
//! margin, and a snapshot that arrives before it expires is a real renewal.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use meshvia_connect::control::{ControllerClient, MembersResponse, EVENT_LONG_POLL_MS};
use meshvia_connect::identity::DeviceId;
use meshvia_connect::lease::AuthorizationLease;
use meshvia_connect::wire::now_ms;
use meshvia_types::{ErrorCode, MeshError, NetworkId};
use serde::Serialize;
use tokio::time::Instant;

pub const MAX_RETRY: Duration = Duration::from_secs(10);

/// Start a renewal at least this early so one bounded long-poll plus one short
/// membership refresh can still finish before the lease ends. Half the TTL is
/// the ceiling for controllers that advertise a lease shorter than 20s.
const RENEW_LEAD_MS: u64 = 10_000;
/// The controller's long-poll handler returns at `EVENT_LONG_POLL_MS`; this is
/// the small network margin allowed on top before the client stops waiting.
const POLL_GRACE_MS: u64 = 2_000;
/// A long-poll is only started when its client-side wait covers the whole
/// controller wait plus the network grace. A shorter wait is cut locally
/// before the controller can answer, so the request cannot renew anything and
/// the budget it consumed is no longer available to the short refresh.
const LONG_POLL_REQUIRED_MS: u64 = EVENT_LONG_POLL_MS + POLL_GRACE_MS;
/// Upper bound for the short membership refresh. The actual bound is also
/// capped by the remaining lease.
const REFRESH_TIMEOUT_MS: u64 = 5_000;
const RETRY_MIN_MS: u64 = 250;
const RETRY_MAX_MS: u64 = 2_000;
/// A renewal attempt leaves this much of the lease unspent so that one final
/// attempt can still start if the previous one fails fast. The lease itself
/// already reserves its own one-second safety margin (`AuthorizationLease`);
/// this window only covers request scheduling and must not become a second,
/// larger margin that abandons the last second of a valid lease.
const MIN_RENEWAL_WINDOW_MS: u64 = 250;
/// Inside the last seconds of a lease, retry the short refresh at this cadence
/// so a network path that recovers just before the deadline is not missed. A
/// full two-second backoff can otherwise throw away the only remaining
/// renewal opportunity.
const FINAL_WINDOW_MS: u64 = 7_000;
const FINAL_RETRY_MS: u64 = 250;
/// A refresh that starts in the final window must not hang for the full
/// five-second budget: a dropped path makes every request wait out its whole
/// timeout, so one long attempt can consume the entire last window and leave
/// no fresh connection attempt after the path recovers. Short probes keep the
/// last seconds usable; each still gets one TCP retransmission window.
const FINAL_PROBE_TIMEOUT_MS: u64 = 1_500;

#[derive(Debug, Clone, Serialize)]
pub struct AuthorizationStatus {
    pub epoch: u64,
    pub lease_remaining_ms: u64,
    pub lease_ttl_ms: u64,
    /// Budget a long-poll would have after reserving the renewal lead. The
    /// poll is only started when this covers `EVENT_LONG_POLL_MS` plus grace.
    pub long_poll_budget_ms: u64,
    /// Successful snapshot renewals applied since the session started.
    pub updates: u64,
    /// Renewal attempts that did not yield a usable snapshot. Cumulative.
    pub renewal_failures: u64,
    /// Last renewal attempt (successful or not), for the dual-end timeline.
    pub last_attempt_ms: u64,
    /// `events` (long-poll) or `members` (short refresh).
    pub last_attempt_kind: Option<String>,
    /// Local wall-clock time at which the next renewal is due.
    pub next_renew_at_ms: u64,
    pub clock_skew_ms: i64,
    pub last_update_ms: u64,
    pub last_error: Option<MeshError>,
}

struct MonitorState {
    lease: AuthorizationLease,
    snapshot: MembersResponse,
    updates: u64,
    renewal_failures: u64,
    last_update_ms: u64,
    last_attempt_ms: u64,
    last_attempt_kind: Option<&'static str>,
    last_error: Option<MeshError>,
    terminal: Option<MeshError>,
}

/// The two controller requests that can refresh a membership snapshot. Split
/// behind a trait so renewal timing and failure handling are driven
/// deterministically in tests instead of through a real HTTP client.
#[async_trait]
trait MembershipSource: Send + Sync {
    async fn events(
        &self,
        network_id: NetworkId,
        after_epoch: u64,
    ) -> Result<MembersResponse, MeshError>;
    async fn members(&self, network_id: NetworkId) -> Result<MembersResponse, MeshError>;
}

#[async_trait]
impl MembershipSource for ControllerClient {
    async fn events(
        &self,
        network_id: NetworkId,
        after_epoch: u64,
    ) -> Result<MembersResponse, MeshError> {
        ControllerClient::events(self, network_id, after_epoch).await
    }

    async fn members(&self, network_id: NetworkId) -> Result<MembersResponse, MeshError> {
        ControllerClient::members(self, network_id).await
    }
}

pub struct AuthorizationMonitor {
    state: Arc<Mutex<MonitorState>>,
    task: tokio::task::JoinHandle<()>,
}

impl AuthorizationMonitor {
    pub fn start(
        client: Arc<ControllerClient>,
        network_id: NetworkId,
        local_device: DeviceId,
        initial: MembersResponse,
        retry: Duration,
    ) -> Result<Self, MeshError> {
        let source: Arc<dyn MembershipSource> = client;
        Self::start_with_source(source, network_id, local_device, initial, retry)
    }

    fn start_with_source(
        source: Arc<dyn MembershipSource>,
        network_id: NetworkId,
        local_device: DeviceId,
        initial: MembersResponse,
        retry: Duration,
    ) -> Result<Self, MeshError> {
        let lease = AuthorizationLease::from_snapshot(Instant::now(), now_ms(), &initial)?;
        if !local_is_active(&initial, local_device) {
            return Err(MeshError::with_context(
                ErrorCode::DeviceRevoked,
                "local device is not an active member of this network",
            ));
        }
        let state = Arc::new(Mutex::new(MonitorState {
            lease,
            snapshot: initial.clone(),
            updates: 0,
            renewal_failures: 0,
            last_update_ms: now_ms(),
            last_attempt_ms: now_ms(),
            last_attempt_kind: None,
            last_error: None,
            terminal: None,
        }));
        let task_state = state.clone();
        let retry = retry.clamp(Duration::from_millis(200), MAX_RETRY);
        let task = tokio::spawn(async move {
            renewal_loop(source, network_id, local_device, task_state, retry).await;
        });
        Ok(Self { state, task })
    }

    /// Enforces the controller's authorization for the current session.
    pub fn check(&self, peer: Option<DeviceId>) -> Result<AuthorizationStatus, MeshError> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(terminal) = &state.terminal {
            return Err(terminal.clone());
        }
        if state.lease.is_expired() {
            let context = state
                .last_error
                .as_ref()
                .map(|error| format!("controller unreachable: {}", error.code.name()))
                .unwrap_or_else(|| "controller membership lease expired".to_owned());
            return Err(MeshError::with_context(
                ErrorCode::SessionExpired,
                format!("authorization lease expired; {context}"),
            ));
        }
        if let Some(peer) = peer {
            if state.snapshot.revoked.contains(&peer)
                || !state
                    .snapshot
                    .members
                    .iter()
                    .any(|member| member.device.device_id == peer)
            {
                return Err(MeshError::with_context(
                    ErrorCode::DeviceRevoked,
                    "peer is no longer an active member of this network",
                ));
            }
        }
        let remaining_ms = state.lease.remaining_ms();
        let lead_ms = renewal_lead_ms(state.lease.ttl_ms(), remaining_ms);
        Ok(AuthorizationStatus {
            epoch: state.lease.epoch(),
            lease_remaining_ms: remaining_ms,
            lease_ttl_ms: state.lease.ttl_ms(),
            long_poll_budget_ms: remaining_ms.saturating_sub(lead_ms),
            updates: state.updates,
            renewal_failures: state.renewal_failures,
            last_attempt_ms: state.last_attempt_ms,
            last_attempt_kind: state.last_attempt_kind.map(str::to_owned),
            next_renew_at_ms: now_ms().saturating_add(remaining_ms.saturating_sub(lead_ms)),
            clock_skew_ms: state.lease.server_offset_ms(),
            last_update_ms: state.last_update_ms,
            last_error: state.last_error.clone(),
        })
    }

    pub fn stop(&self) {
        self.task.abort();
    }
}

impl Drop for AuthorizationMonitor {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// How early the next renewal must start: half the advertised TTL, capped at
/// ten seconds. A shorter controller lease therefore still leaves half its
/// lifetime for one bounded refresh.
fn renewal_lead_ms(ttl_ms: u64, remaining_ms: u64) -> u64 {
    (ttl_ms / 2).min(RENEW_LEAD_MS).min(remaining_ms)
}

/// Bounded wait for one short membership refresh. The remaining lease always
/// caps it; inside the final window the probe timeout is shorter still so a
/// dropped path cannot turn one request into the whole remaining budget.
fn refresh_wait_ms(remaining_ms: u64) -> u64 {
    let budget = remaining_ms.saturating_sub(MIN_RENEWAL_WINDOW_MS).max(1);
    let cap = if remaining_ms <= FINAL_WINDOW_MS {
        FINAL_PROBE_TIMEOUT_MS
    } else {
        REFRESH_TIMEOUT_MS
    };
    budget.min(cap)
}

fn record_attempt(state: &mut MonitorState, kind: &'static str) {
    state.last_attempt_ms = now_ms();
    state.last_attempt_kind = Some(kind);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ApplyOutcome {
    /// A fresh snapshot renewed the lease.
    Applied,
    /// No usable snapshot; the current lease is still valid.
    Transient,
    /// Authorization is terminally invalid for this session.
    Terminal,
}

/// Applies one controller result. Both the long-poll and the short refresh go
/// through this single path so a snapshot cannot be treated differently
/// depending on which endpoint delivered it.
fn apply_renewal_result(
    state: &Arc<Mutex<MonitorState>>,
    result: Result<MembersResponse, MeshError>,
    local_device: DeviceId,
    epoch: &mut u64,
) -> ApplyOutcome {
    match result {
        Ok(snapshot) => {
            *epoch = snapshot.network.epoch;
            let mut current = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match apply_snapshot(&mut current, snapshot, local_device) {
                Ok(()) => ApplyOutcome::Applied,
                Err(error) if error.code == ErrorCode::SessionExpired => {
                    // The snapshot itself is unusable (a stale absolute
                    // expiry or a clock step). It must not renew anything,
                    // but it must not terminate a session whose current
                    // lease is still valid either: retry until that lease
                    // really expires.
                    current.renewal_failures = current.renewal_failures.saturating_add(1);
                    current.last_error = Some(error);
                    ApplyOutcome::Transient
                }
                Err(error) => {
                    current.terminal = Some(error);
                    ApplyOutcome::Terminal
                }
            }
        }
        Err(error) => {
            let mut current = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if is_terminal_auth_error(error.code) {
                current.terminal = Some(error);
                return ApplyOutcome::Terminal;
            }
            current.renewal_failures = current.renewal_failures.saturating_add(1);
            current.last_error = Some(error);
            ApplyOutcome::Transient
        }
    }
}

async fn renewal_loop(
    source: Arc<dyn MembershipSource>,
    network_id: NetworkId,
    local_device: DeviceId,
    state: Arc<Mutex<MonitorState>>,
    retry: Duration,
) {
    let mut epoch = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .snapshot
        .network
        .epoch;
    // Set after a failed attempt so the next iteration retries the short
    // refresh immediately instead of waiting for the renewal lead. This is
    // what makes a fast-failing long-poll fall back without spending the
    // remaining budget on more doomed polls.
    let mut recovering = false;
    loop {
        let (remaining_ms, ttl_ms) = {
            let current = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if current.terminal.is_some() || current.lease.is_expired() {
                return;
            }
            (current.lease.remaining_ms(), current.lease.ttl_ms())
        };
        if remaining_ms <= MIN_RENEWAL_WINDOW_MS {
            // The lease's own safety margin decides expiry; do not start a
            // request that cannot finish before the locally enforced end.
            return;
        }
        let lead_ms = renewal_lead_ms(ttl_ms, remaining_ms);
        let long_poll_budget_ms = remaining_ms.saturating_sub(lead_ms);
        let attempt_kind: &'static str;
        let result = if long_poll_budget_ms >= LONG_POLL_REQUIRED_MS {
            attempt_kind = "events";
            // The budget already leaves the whole lead for the short
            // fallback; the poll itself may use the controller's full wait.
            let wait_ms = long_poll_budget_ms
                .min(EVENT_LONG_POLL_MS.saturating_add(POLL_GRACE_MS))
                .max(1);
            {
                let mut current = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                record_attempt(&mut current, "events");
            }
            match tokio::time::timeout(
                Duration::from_millis(wait_ms),
                source.events(network_id, epoch),
            )
            .await
            {
                Ok(result) => result,
                Err(_) => Err(MeshError::with_context(
                    ErrorCode::ControllerUnavailable,
                    format!("controller event long-poll exceeded its {wait_ms}ms renewal budget"),
                )),
            }
        } else if remaining_ms > lead_ms && !recovering {
            // A long-poll cannot fit before the renewal point and nothing has
            // failed yet. Wait for the point instead of spending the budget
            // on a poll whose answer would arrive after the client cut it.
            tokio::time::sleep(Duration::from_millis(remaining_ms - lead_ms)).await;
            continue;
        } else {
            attempt_kind = "members";
            let wait_ms = refresh_wait_ms(remaining_ms);
            {
                let mut current = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                record_attempt(&mut current, "members");
            }
            match tokio::time::timeout(Duration::from_millis(wait_ms), source.members(network_id))
                .await
            {
                Ok(result) => result,
                Err(_) => Err(MeshError::with_context(
                    ErrorCode::ControllerUnavailable,
                    format!("controller membership refresh exceeded its {wait_ms}ms budget"),
                )),
            }
        };
        match apply_renewal_result(&state, result, local_device, &mut epoch) {
            ApplyOutcome::Applied => {
                // Pace only a renewal that recovered from a failure, so a
                // fast-failing events endpoint cannot create a request loop.
                // A normal renewal returns to the long-poll immediately: the
                // poll is the wait.
                if recovering {
                    let pace = retry
                        .min(Duration::from_millis(RETRY_MAX_MS))
                        .max(Duration::from_millis(RETRY_MIN_MS));
                    tokio::time::sleep(pace).await;
                }
                recovering = false;
                continue;
            }
            ApplyOutcome::Terminal => return,
            ApplyOutcome::Transient => recovering = true,
        }
        if attempt_kind == "events" {
            // The long-poll can fail fast (connection reset, HTTP error) while
            // the short members endpoint on the same controller stays healthy.
            // Retrying only the long-poll then starves the lease even though a
            // renewal path is available; try the short refresh immediately.
            let remaining = {
                let current = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                current.lease.remaining_ms()
            };
            if remaining > MIN_RENEWAL_WINDOW_MS {
                let wait_ms = refresh_wait_ms(remaining);
                {
                    let mut current = state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    record_attempt(&mut current, "members");
                }
                let result = match tokio::time::timeout(
                    Duration::from_millis(wait_ms),
                    source.members(network_id),
                )
                .await
                {
                    Ok(result) => result,
                    Err(_) => Err(MeshError::with_context(
                        ErrorCode::ControllerUnavailable,
                        format!("controller membership refresh exceeded its {wait_ms}ms budget"),
                    )),
                };
                match apply_renewal_result(&state, result, local_device, &mut epoch) {
                    ApplyOutcome::Applied => {
                        let pace = retry
                            .min(Duration::from_millis(RETRY_MAX_MS))
                            .max(Duration::from_millis(RETRY_MIN_MS));
                        tokio::time::sleep(pace).await;
                        recovering = false;
                        continue;
                    }
                    ApplyOutcome::Terminal => return,
                    ApplyOutcome::Transient => recovering = true,
                }
            }
        }
        let remaining = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .lease
            .remaining_ms();
        if remaining <= MIN_RENEWAL_WINDOW_MS {
            return;
        }
        let mut backoff = retry
            .min(Duration::from_millis(RETRY_MAX_MS))
            .max(Duration::from_millis(RETRY_MIN_MS));
        if remaining <= FINAL_WINDOW_MS {
            backoff = backoff.min(Duration::from_millis(FINAL_RETRY_MS));
        }
        let backoff = backoff.min(Duration::from_millis(
            remaining.saturating_sub(MIN_RENEWAL_WINDOW_MS),
        ));
        if backoff.is_zero() {
            return;
        }
        tokio::time::sleep(backoff).await;
    }
}

fn is_terminal_auth_error(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::DeviceRevoked
            | ErrorCode::NetworkUnauthorized
            | ErrorCode::InvalidSignature
            | ErrorCode::UntrustedDevice
            | ErrorCode::ReplayDetected
            | ErrorCode::ProtocolVersionMismatch
    )
}

fn local_is_active(snapshot: &MembersResponse, device: DeviceId) -> bool {
    !snapshot.revoked.contains(&device)
        && snapshot
            .members
            .iter()
            .any(|member| member.device.device_id == device)
}

/// Applies one controller-signed snapshot to the monitor: renews the bounded
/// lease, records the update, and enforces local membership. Both the event
/// long-poll and the short refresh use this single path so the two sources
/// cannot diverge.
fn apply_snapshot(
    state: &mut MonitorState,
    snapshot: MembersResponse,
    local_device: DeviceId,
) -> Result<(), MeshError> {
    let now = Instant::now();
    state.lease.renew(now, now_ms(), &snapshot)?;
    state.updates = state.updates.saturating_add(1);
    state.last_update_ms = now_ms();
    state.last_error = None;
    state.snapshot = snapshot;
    if !local_is_active(&state.snapshot, local_device) {
        return Err(MeshError::with_context(
            ErrorCode::DeviceRevoked,
            "local device was revoked or removed from the network",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_connect::control::{MemberInfo, NetworkInfo};
    use meshvia_connect::identity::DeviceIdentity;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const NETWORK_BYTES: [u8; 16] = [7; 16];

    #[derive(Clone)]
    enum Behavior {
        Snapshot {
            delay_ms: u64,
            epoch: u64,
            ttl_ms: u64,
            server_offset_ms: i64,
            revoke_local: bool,
        },
        Error {
            delay_ms: u64,
            code: ErrorCode,
        },
    }

    fn snapshot_behavior(delay_ms: u64) -> Behavior {
        Behavior::Snapshot {
            delay_ms,
            epoch: 1,
            ttl_ms: 30_000,
            server_offset_ms: 0,
            revoke_local: false,
        }
    }

    struct FakeSource {
        network: NetworkId,
        local: DeviceId,
        record: meshvia_connect::identity::DeviceRecord,
        initial_ttl_ms: u64,
        created: Instant,
        events: Mutex<VecDeque<Behavior>>,
        members: Mutex<VecDeque<Behavior>>,
        default_events: Mutex<Behavior>,
        default_members: Mutex<Behavior>,
        /// Requests that start and finish inside this window fail as if the
        /// controller path were down. A signed response that would be
        /// delivered inside the window is lost, not applied. The third field
        /// is how long a request inside the window hangs before failing.
        outage: Mutex<Option<(Duration, Duration, u64)>>,
        events_calls: AtomicUsize,
        members_calls: AtomicUsize,
        in_flight: AtomicUsize,
        max_in_flight: AtomicUsize,
    }

    /// Counts overlapping requests for the "no concurrent renewal" property.
    struct CallGuard<'a> {
        in_flight: &'a AtomicUsize,
    }

    impl Drop for CallGuard<'_> {
        fn drop(&mut self) {
            self.in_flight.fetch_sub(1, Ordering::Relaxed);
        }
    }

    impl FakeSource {
        fn new(events_default: Behavior, members_default: Behavior) -> Arc<Self> {
            Self::with_initial_ttl(events_default, members_default, 30_000)
        }

        fn with_initial_ttl(
            events_default: Behavior,
            members_default: Behavior,
            initial_ttl_ms: u64,
        ) -> Arc<Self> {
            let identity = DeviceIdentity::generate();
            Arc::new(Self {
                network: NetworkId::from_bytes(NETWORK_BYTES),
                local: identity.device_id(),
                record: identity.record("test-local"),
                initial_ttl_ms,
                created: Instant::now(),
                events: Mutex::new(VecDeque::new()),
                members: Mutex::new(VecDeque::new()),
                default_events: Mutex::new(events_default),
                default_members: Mutex::new(members_default),
                outage: Mutex::new(None),
                events_calls: AtomicUsize::new(0),
                members_calls: AtomicUsize::new(0),
                in_flight: AtomicUsize::new(0),
                max_in_flight: AtomicUsize::new(0),
            })
        }

        fn set_outage(&self, from: Duration, to: Duration) {
            *self.outage.lock().unwrap() = Some((from, to, 10));
        }

        /// A dropped path makes a request wait out its client-side timeout
        /// instead of failing fast; model that with a long failure delay.
        fn set_slow_outage(&self, from: Duration, to: Duration, fail_delay_ms: u64) {
            *self.outage.lock().unwrap() = Some((from, to, fail_delay_ms));
        }

        fn outage(&self) -> Option<(Duration, Duration, u64)> {
            *self.outage.lock().unwrap()
        }

        fn outage_error(&self) -> Option<MeshError> {
            let (from, to, _) = self.outage()?;
            let elapsed = Instant::now().duration_since(self.created);
            (elapsed >= from && elapsed < to)
                .then(|| MeshError::new(ErrorCode::ControllerUnavailable))
        }

        fn outage_fail_delay(&self) -> Duration {
            let (_, _, delay_ms) = self
                .outage()
                .unwrap_or((Duration::ZERO, Duration::ZERO, 10));
            Duration::from_millis(delay_ms)
        }

        fn begin_call(&self) -> CallGuard<'_> {
            let now = self.in_flight.fetch_add(1, Ordering::Relaxed) + 1;
            self.max_in_flight.fetch_max(now, Ordering::Relaxed);
            CallGuard {
                in_flight: &self.in_flight,
            }
        }

        fn queue_events(&self, behavior: Behavior) {
            self.events.lock().unwrap().push_back(behavior);
        }

        fn initial(&self) -> MembersResponse {
            self.response(1, self.initial_ttl_ms, 0, false)
        }

        fn response(
            &self,
            epoch: u64,
            ttl_ms: u64,
            server_offset_ms: i64,
            revoke_local: bool,
        ) -> MembersResponse {
            MembersResponse {
                network: NetworkInfo {
                    network_id: self.network,
                    name: "test".to_owned(),
                    role: "admin".to_owned(),
                    epoch,
                    created_at_ms: 1,
                },
                members: vec![MemberInfo {
                    device: self.record.clone(),
                    role: "admin".to_owned(),
                    joined_at_ms: 1,
                }],
                revoked: if revoke_local {
                    vec![self.local]
                } else {
                    Vec::new()
                },
                server_time_ms: now_ms().saturating_add_signed(server_offset_ms),
                lease_ttl_ms: ttl_ms,
            }
        }

        async fn next(
            &self,
            queue: &Mutex<VecDeque<Behavior>>,
            default: &Mutex<Behavior>,
        ) -> Behavior {
            queue
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| default.lock().unwrap().clone())
        }
    }

    async fn resolve(
        source: &FakeSource,
        behavior: Behavior,
    ) -> Result<MembersResponse, MeshError> {
        match behavior {
            Behavior::Snapshot {
                delay_ms,
                epoch,
                ttl_ms,
                server_offset_ms,
                revoke_local,
            } => {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                Ok(source.response(epoch, ttl_ms, server_offset_ms, revoke_local))
            }
            Behavior::Error { delay_ms, code } => {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                Err(MeshError::new(code))
            }
        }
    }

    #[async_trait]
    impl MembershipSource for FakeSource {
        async fn events(
            &self,
            _network_id: NetworkId,
            _after_epoch: u64,
        ) -> Result<MembersResponse, MeshError> {
            self.events_calls.fetch_add(1, Ordering::Relaxed);
            let _guard = self.begin_call();
            if let Some(error) = self.outage_error() {
                tokio::time::sleep(self.outage_fail_delay()).await;
                return Err(error);
            }
            let behavior = self.next(&self.events, &self.default_events).await;
            let result = resolve(self, behavior).await;
            if result.is_ok() && self.outage_error().is_some() {
                // The controller answered, but the path went down before the
                // response could be delivered.
                return Err(MeshError::new(ErrorCode::ControllerUnavailable));
            }
            result
        }

        async fn members(&self, _network_id: NetworkId) -> Result<MembersResponse, MeshError> {
            self.members_calls.fetch_add(1, Ordering::Relaxed);
            let _guard = self.begin_call();
            if let Some(error) = self.outage_error() {
                tokio::time::sleep(self.outage_fail_delay()).await;
                return Err(error);
            }
            let behavior = self.next(&self.members, &self.default_members).await;
            let result = resolve(self, behavior).await;
            if result.is_ok() && self.outage_error().is_some() {
                return Err(MeshError::new(ErrorCode::ControllerUnavailable));
            }
            result
        }
    }

    fn start(fake: &Arc<FakeSource>, target: Arc<dyn MembershipSource>) -> AuthorizationMonitor {
        AuthorizationMonitor::start_with_source(
            target,
            NetworkId::from_bytes(NETWORK_BYTES),
            fake.local,
            fake.initial(),
            Duration::from_secs(5),
        )
        .expect("monitor starts with a valid initial snapshot")
    }

    #[tokio::test(start_paused = true)]
    async fn normal_renewal_keeps_lease_ahead_of_expiry() {
        let fake = FakeSource::new(snapshot_behavior(15_000), snapshot_behavior(100));
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(120)).await;
        let status = monitor.check(None).expect("lease must stay valid");
        assert!(status.updates >= 6, "updates={}", status.updates);
        assert_eq!(status.renewal_failures, 0);
        assert!(status.lease_remaining_ms > 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_delayed_long_poll_is_cut_and_the_short_refresh_renews() {
        let fake = FakeSource::new(snapshot_behavior(15_000), snapshot_behavior(100));
        fake.queue_events(Behavior::Snapshot {
            delay_ms: 22_000,
            epoch: 1,
            ttl_ms: 30_000,
            server_offset_ms: 0,
            revoke_local: false,
        });
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(60)).await;
        let status = monitor
            .check(None)
            .expect("a lost long-poll must not expire the lease");
        assert!(fake.members_calls.load(Ordering::Relaxed) > 0);
        assert!(status.updates >= 3, "updates={}", status.updates);
    }

    #[tokio::test(start_paused = true)]
    async fn a_single_failed_long_poll_is_retried_without_expiring() {
        let fake = FakeSource::new(snapshot_behavior(15_000), snapshot_behavior(100));
        fake.queue_events(Behavior::Error {
            delay_ms: 100,
            code: ErrorCode::ControllerUnavailable,
        });
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(30)).await;
        let status = monitor
            .check(None)
            .expect("one controller failure is recoverable");
        assert!(status.updates >= 1);
        assert!(status.renewal_failures >= 1);
        assert!(
            fake.members_calls.load(Ordering::Relaxed) >= 1,
            "a failed long-poll must fall back to the short refresh"
        );
        assert!(
            status.last_error.is_none(),
            "a successful refresh clears the error"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_fast_failing_long_poll_does_not_starve_the_short_renewal() {
        let fake = FakeSource::new(
            Behavior::Error {
                delay_ms: 0,
                code: ErrorCode::ControllerUnavailable,
            },
            snapshot_behavior(100),
        );
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(90)).await;
        let status = monitor
            .check(None)
            .expect("the short members endpoint must keep renewing the lease");
        assert!(status.updates >= 3, "updates={}", status.updates);
        assert!(
            fake.members_calls.load(Ordering::Relaxed) >= 3,
            "members_calls={}",
            fake.members_calls.load(Ordering::Relaxed)
        );
        assert!(status.last_error.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn consecutive_failures_fail_closed_at_the_lease_deadline() {
        let fake = FakeSource::with_initial_ttl(
            Behavior::Error {
                delay_ms: 100,
                code: ErrorCode::ControllerUnavailable,
            },
            Behavior::Error {
                delay_ms: 100,
                code: ErrorCode::ControllerUnavailable,
            },
            10_000,
        );
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(8)).await;
        assert!(
            monitor.check(None).is_ok(),
            "the last valid lease must still authorize within its TTL"
        );
        tokio::time::sleep(Duration::from_secs(3)).await;
        let error = monitor
            .check(None)
            .expect_err("the lease must fail closed at expiry");
        assert_eq!(error.code, ErrorCode::SessionExpired);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stale_absolute_snapshot_is_not_terminal_while_the_lease_is_valid() {
        let stale = Behavior::Snapshot {
            delay_ms: 100,
            epoch: 1,
            ttl_ms: 30_000,
            // The signed server time says only 500ms of the lease remain,
            // which is below the local safety margin. Treat it as an unusable
            // renewal, not as proof that the session must die now.
            server_offset_ms: -29_500,
            revoke_local: false,
        };
        let fake = FakeSource::new(stale.clone(), stale);
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(5)).await;
        let status = monitor
            .check(None)
            .expect("the current lease is still valid");
        assert!(status.renewal_failures >= 1);
        assert!(
            status.updates == 0,
            "the stale snapshot must not count as a renewal"
        );
        tokio::time::sleep(Duration::from_secs(26)).await;
        let error = monitor
            .check(None)
            .expect_err("the real lease expiry must fail closed");
        assert_eq!(error.code, ErrorCode::SessionExpired);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stale_generation_is_rejected() {
        let fake = FakeSource::new(snapshot_behavior(15_000), snapshot_behavior(100));
        fake.queue_events(Behavior::Snapshot {
            delay_ms: 100,
            epoch: 0,
            ttl_ms: 30_000,
            server_offset_ms: 0,
            revoke_local: false,
        });
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(1)).await;
        let error = monitor.check(None).expect_err("epoch rollback is terminal");
        assert_eq!(error.code, ErrorCode::ReplayDetected);
    }

    #[tokio::test(start_paused = true)]
    async fn revocation_closes_the_session_immediately() {
        let fake = FakeSource::new(snapshot_behavior(15_000), snapshot_behavior(100));
        fake.queue_events(Behavior::Snapshot {
            delay_ms: 100,
            epoch: 2,
            ttl_ms: 30_000,
            server_offset_ms: 0,
            revoke_local: true,
        });
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(1)).await;
        let error = monitor.check(None).expect_err("revocation is terminal");
        assert_eq!(error.code, ErrorCode::DeviceRevoked);
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_one_monitor_leaves_its_replacement_renewing() {
        let old = FakeSource::new(snapshot_behavior(15_000), snapshot_behavior(100));
        let new = FakeSource::new(snapshot_behavior(15_000), snapshot_behavior(100));
        let old_monitor = start(&old, old.clone());
        let new_monitor = start(&new, new.clone());
        tokio::time::sleep(Duration::from_secs(20)).await;
        old_monitor.stop();
        tokio::time::sleep(Duration::from_secs(40)).await;
        let new_status = new_monitor
            .check(None)
            .expect("the replacement session keeps its own lease");
        assert!(new_status.updates >= 3, "updates={}", new_status.updates);
        assert!(new_status.lease_remaining_ms > 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_restarted_monitor_does_not_inherit_lease_or_generation() {
        let old = FakeSource::new(snapshot_behavior(15_000), snapshot_behavior(100));
        let old_monitor = start(&old, old.clone());
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert!(old_monitor.check(None).unwrap().updates >= 1);

        let new = FakeSource::new(snapshot_behavior(15_000), snapshot_behavior(100));
        let new_monitor = start(&new, new.clone());
        let status = new_monitor.check(None).unwrap();
        assert_eq!(status.updates, 0);
        assert_eq!(status.epoch, 1);
        assert!(status.lease_remaining_ms > 25_000);
    }

    #[tokio::test(start_paused = true)]
    async fn a_long_poll_requires_room_for_the_controllers_full_wait() {
        // Effective remaining is TTL-1s. A 28s TTL leaves 27s: the 17s poll
        // fits after the 10s lead. A 27s TTL leaves 26s, one second short, so
        // the client must wait for the renewal point and use the short
        // refresh instead of starting a poll it would cut before the answer.
        let eligible =
            FakeSource::with_initial_ttl(snapshot_behavior(15_000), snapshot_behavior(100), 28_000);
        let monitor = start(&eligible, eligible.clone());
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(eligible.events_calls.load(Ordering::Relaxed), 1);
        assert_eq!(eligible.members_calls.load(Ordering::Relaxed), 0);
        monitor.stop();

        let short =
            FakeSource::with_initial_ttl(snapshot_behavior(15_000), snapshot_behavior(100), 27_000);
        let monitor = start(&short, short.clone());
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(short.events_calls.load(Ordering::Relaxed), 0);
        assert_eq!(short.members_calls.load(Ordering::Relaxed), 0);
        tokio::time::sleep(Duration::from_millis(14_500)).await;
        assert_eq!(
            short.events_calls.load(Ordering::Relaxed),
            0,
            "a doomed long-poll must not be started before the renewal point"
        );
        assert_eq!(short.members_calls.load(Ordering::Relaxed), 0);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(
            short.members_calls.load(Ordering::Relaxed) >= 1,
            "the short refresh must renew at the lead point"
        );
        monitor.stop();
    }

    #[tokio::test(start_paused = true)]
    async fn an_early_event_snapshot_renews_without_a_short_refresh() {
        let fake = FakeSource::new(snapshot_behavior(200), snapshot_behavior(100));
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(1)).await;
        let status = monitor.check(None).expect("the lease stays valid");
        assert!(status.updates >= 2, "updates={}", status.updates);
        assert_eq!(fake.members_calls.load(Ordering::Relaxed), 0);
        assert_eq!(status.renewal_failures, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_short_refresh_is_bounded_by_the_remaining_lease() {
        // The long-poll fails fast; every short refresh then hangs for far
        // longer than its bounded wait. The monitor must keep retrying within
        // the lease and still fail closed when the controller never answers.
        let fake = FakeSource::new(
            Behavior::Error {
                delay_ms: 10,
                code: ErrorCode::ControllerUnavailable,
            },
            snapshot_behavior(60_000),
        );
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert!(
            monitor.check(None).is_ok(),
            "the still-valid lease authorizes while refreshes are bounded"
        );
        assert!(fake.members_calls.load(Ordering::Relaxed) >= 1);
        tokio::time::sleep(Duration::from_secs(20)).await;
        let error = monitor
            .check(None)
            .expect_err("a controller that never answers must fail closed");
        assert_eq!(error.code, ErrorCode::SessionExpired);
    }

    #[tokio::test(start_paused = true)]
    async fn a_fourteen_second_controller_gap_recovers_well_before_the_deadline() {
        // The long-poll is sent just before the path drops and is cut at its
        // 17s bound; the short retries then fail for the rest of the gap and
        // succeed once it ends, with the lease still valid.
        let fake = FakeSource::new(snapshot_behavior(30_000), snapshot_behavior(100));
        fake.set_outage(Duration::from_secs(1), Duration::from_secs(16));
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(18)).await;
        let status = monitor
            .check(None)
            .expect("the lease must be renewed after the gap");
        assert!(status.updates >= 1, "updates={}", status.updates);
        assert!(status.renewal_failures >= 1);
        assert!(
            status.last_error.is_none(),
            "a successful refresh clears the transient error"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_recovery_just_before_the_deadline_is_not_abandoned() {
        // Reproduces home-topup/trial-4: the controller path is down for most
        // of the lease and comes back 0.75s before the locally enforced end.
        // The pre-fix monitor stopped trying one second early and failed
        // closed even though a valid renewal was still possible.
        let fake = FakeSource::new(snapshot_behavior(30_000), snapshot_behavior(100));
        fake.set_outage(Duration::from_secs(1), Duration::from_millis(28_250));
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_millis(29_500)).await;
        let status = monitor
            .check(None)
            .expect("the last valid instant must be used for a renewal");
        assert!(status.updates >= 1, "updates={}", status.updates);
        assert!(status.lease_remaining_ms > 25_000);
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_path_in_the_final_window_still_gets_fresh_probes() {
        // A dropped path makes every request wait out its client-side timeout
        // instead of failing fast. If the final window used a five-second
        // refresh, one hanging attempt would consume the whole last seconds
        // and no fresh connection would be attempted after the path returns.
        // The monitor must probe with short fresh attempts in that window.
        let fake = FakeSource::new(snapshot_behavior(30_000), snapshot_behavior(100));
        fake.set_slow_outage(Duration::from_secs(1), Duration::from_millis(27_800), 4_000);
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_millis(29_200)).await;
        let status = monitor
            .check(None)
            .expect("a fresh probe after the path returns must renew the lease");
        assert!(status.updates >= 1, "updates={}", status.updates);
        assert!(status.lease_remaining_ms > 25_000);
    }

    #[tokio::test(start_paused = true)]
    async fn an_expired_lease_stays_expired_even_if_a_snapshot_arrives_later() {
        let fake = FakeSource::with_initial_ttl(
            snapshot_behavior(40_000),
            Behavior::Error {
                delay_ms: 10,
                code: ErrorCode::ControllerUnavailable,
            },
            30_000,
        );
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(30)).await;
        let error = monitor
            .check(None)
            .expect_err("the lease must fail closed at its deadline");
        assert_eq!(error.code, ErrorCode::SessionExpired);
        // The delayed controller answer would land at 40s. The monitor task
        // has already ended, so it must not revive the expired authorization.
        tokio::time::sleep(Duration::from_secs(15)).await;
        let error = monitor
            .check(None)
            .expect_err("a late answer must not revive an expired session");
        assert_eq!(error.code, ErrorCode::SessionExpired);
    }

    #[tokio::test(start_paused = true)]
    async fn renewal_attempts_never_overlap() {
        let fake = FakeSource::new(
            Behavior::Error {
                delay_ms: 100,
                code: ErrorCode::ControllerUnavailable,
            },
            snapshot_behavior(100),
        );
        let monitor = start(&fake, fake.clone());
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(
            fake.max_in_flight.load(Ordering::Relaxed),
            1,
            "the monitor must never have two renewal requests in flight"
        );
        assert!(monitor.check(None).is_ok());
    }
}
