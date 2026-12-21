//! Membership authorization monitor for a live P1 session.
//!
//! The monitor keeps a signed event long-poll open with the controller. Every
//! response renews a bounded lease. A revocation push closes the session
//! immediately; if the controller becomes unreachable, the last valid lease
//! expires and the session fails closed. Membership state never becomes a
//! second, long-lived truth source: the controller-signed snapshot remains the
//! authority and this module only enforces its bounded validity.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use meshvia_connect::control::{ControllerClient, MembersResponse};
use meshvia_connect::identity::DeviceId;
use meshvia_connect::lease::AuthorizationLease;
use meshvia_connect::wire::now_ms;
use meshvia_types::{ErrorCode, MeshError, NetworkId};
use serde::Serialize;

pub const MAX_RETRY: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Serialize)]
pub struct AuthorizationStatus {
    pub epoch: u64,
    pub lease_remaining_ms: u64,
    pub lease_ttl_ms: u64,
    pub updates: u64,
    pub clock_skew_ms: i64,
    pub last_update_ms: u64,
    pub last_error: Option<MeshError>,
}

struct MonitorState {
    lease: AuthorizationLease,
    snapshot: MembersResponse,
    updates: u64,
    last_update_ms: u64,
    last_error: Option<MeshError>,
    terminal: Option<MeshError>,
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
        let lease =
            AuthorizationLease::from_snapshot(std::time::Instant::now(), now_ms(), &initial)?;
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
            last_update_ms: now_ms(),
            last_error: None,
            terminal: None,
        }));
        let task_state = state.clone();
        let retry = retry.clamp(Duration::from_millis(200), MAX_RETRY);
        let task = tokio::spawn(async move {
            let mut epoch = initial.network.epoch;
            loop {
                // After a transient event-stream error, recover the lease with
                // the short signed-members request *before* resuming the event
                // long-poll. The event long-poll can legitimately wait until
                // its deadline; with only a few seconds of lease left, using it
                // as the first request after the outage can expire the lease
                // even though the Controller is healthy again. Keep retrying
                // the members request until it succeeds or the lease expires.
                let needs_refresh = task_state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .last_error
                    .is_some();
                if needs_refresh {
                    match client.members(network_id).await {
                        Ok(snapshot) => {
                            let recovered_epoch = snapshot.network.epoch;
                            let mut state = task_state
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            if let Err(error) = apply_snapshot(&mut state, snapshot, local_device) {
                                state.terminal = Some(error);
                                break;
                            }
                            epoch = recovered_epoch;
                            continue;
                        }
                        Err(_) => {
                            tokio::time::sleep(retry).await;
                            continue;
                        }
                    }
                }
                match client.events(network_id, epoch).await {
                    Ok(snapshot) => {
                        epoch = snapshot.network.epoch;
                        let mut state = task_state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if let Err(error) = apply_snapshot(&mut state, snapshot, local_device) {
                            state.terminal = Some(error);
                            break;
                        }
                    }
                    Err(error)
                        if matches!(
                            error.code,
                            ErrorCode::DeviceRevoked
                                | ErrorCode::NetworkUnauthorized
                                | ErrorCode::InvalidSignature
                                | ErrorCode::UntrustedDevice
                                | ErrorCode::ReplayDetected
                                | ErrorCode::ProtocolVersionMismatch
                        ) =>
                    {
                        let mut state = task_state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.terminal = Some(error);
                        break;
                    }
                    Err(error) => {
                        // A transient error means the event channel is broken
                        // or the Controller is momentarily unreachable. Mark it
                        // and let the next loop iteration use the short members
                        // request; do not resume the event long-poll with a
                        // lease that may expire while it waits.
                        let mut state = task_state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.last_error = Some(error);
                    }
                }
                tokio::time::sleep(retry).await;
            }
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
        Ok(AuthorizationStatus {
            epoch: state.lease.epoch(),
            lease_remaining_ms: state.lease.remaining_ms(),
            lease_ttl_ms: state.lease.ttl_ms(),
            updates: state.updates,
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

fn local_is_active(snapshot: &MembersResponse, device: DeviceId) -> bool {
    !snapshot.revoked.contains(&device)
        && snapshot
            .members
            .iter()
            .any(|member| member.device.device_id == device)
}

/// Applies one controller-signed snapshot to the monitor: renews the bounded
/// lease, records the update, and enforces local membership. Both the event
/// long-poll and the immediate members refresh after a transient failure use
/// this single path so the two sources cannot diverge.
fn apply_snapshot(
    state: &mut MonitorState,
    snapshot: MembersResponse,
    local_device: DeviceId,
) -> Result<(), MeshError> {
    let now = std::time::Instant::now();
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
