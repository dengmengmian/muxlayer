//! Unified ownership for the network modes that can observe or redirect the
//! host's traffic: explicit proxy ingress, system proxy, transparent
//! application proxy and TUN.
//!
//! The platform extension and the desktop service both consult this state
//! machine before changing system networking. It encodes only what has been
//! established as safe:
//!
//! - the explicit loopback ingress is the common gateway listener and can run
//!   alongside the other modes;
//! - transparent application proxy and TUN must never capture the same flow,
//!   so they are mutually exclusive;
//! - the system proxy points applications at the explicit loopback ingress,
//!   which TUN does not carry, but the two together have not been validated on
//!   a real tunnel and are therefore refused rather than guessed safe;
//! - a third-party VPN or a default route owned by something else is a
//!   `CONFLICT`, never something MuxLayer overwrites.
//!
//! Route/extension changes are asynchronous. A mode owns resources from the
//! moment `STARTING` is entered until `STOPPING` is confirmed finished (or
//! recovery completes), so a second activation cannot race the first one.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv6Addr};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    ExplicitProxy,
    SystemProxy,
    TransparentProxy,
    Tun,
}

impl NetworkMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExplicitProxy => "explicit_proxy",
            Self::SystemProxy => "system_proxy",
            Self::TransparentProxy => "transparent_proxy",
            Self::Tun => "tun",
        }
    }

    const fn owns_system_traffic(self) -> bool {
        !matches!(self, Self::ExplicitProxy)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModeState {
    Disconnected,
    Starting,
    Connected,
    Stopping,
    Recovering,
    Error,
    Conflict,
}

impl ModeState {
    /// States that normally hold platform resources. The ownership decision is
    /// tracked explicitly by [`NetworkModeOwnership`] because an `Error` can
    /// come from a failed start (no resources) or a runtime failure after
    /// activation (resources still need stopping/recovery).
    pub const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Connected | Self::Stopping | Self::Recovering
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModeError {
    UnsupportedCombination {
        requested: NetworkMode,
        conflicting: Vec<NetworkMode>,
    },
    InvalidTransition {
        mode: NetworkMode,
        from: ModeState,
        action: &'static str,
    },
    ExternalConflict {
        mode: NetworkMode,
        reason: String,
    },
    InvalidBypassPlan(String),
}

impl std::fmt::Display for ModeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedCombination {
                requested,
                conflicting,
            } => write!(
                formatter,
                "mode {} is not allowed together with {:?}",
                requested.as_str(),
                conflicting
            ),
            Self::InvalidTransition { mode, from, action } => {
                write!(
                    formatter,
                    "cannot {action} mode {} from {from:?}",
                    mode.as_str()
                )
            }
            Self::ExternalConflict { mode, reason } => {
                write!(
                    formatter,
                    "mode {} conflicts with external state: {reason}",
                    mode.as_str()
                )
            }
            Self::InvalidBypassPlan(message) => write!(formatter, "invalid bypass plan: {message}"),
        }
    }
}

impl std::error::Error for ModeError {}

/// Detailed third-party network conflict classification. A bare/dormant utun
/// is not a conflict; only actual overlapping routes, tunnel address space or
/// unprovable VPN traffic ownership is classified.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "detail")]
pub enum TunConflictKind {
    /// No overlapping route, address range or active takeover was observed.
    #[default]
    NoConflict,
    /// Specific third-party routes exist (e.g. a mesh subnet). Coexistence is
    /// not proven for a full split-default takeover, so start is refused with
    /// an actionable partial-conflict reason.
    Partial(String),
    /// Third-party split-default/default route or overlapping tunnel address
    /// space directly collides with MuxLayer's route space.
    Explicit(String),
    /// A VPN provider is running but route ownership could not be established;
    /// the user must inspect the environment before activation.
    Unconfirmed(String),
}

/// Host networking facts gathered before starting a system-owning mode.
/// The values are evidence from the platform, never defaults invented to let
/// activation proceed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvironmentOwnership {
    /// A VPN/network extension outside MuxLayer is active.
    pub third_party_vpn: bool,
    /// The current default route owner (interface or process label), if it is
    /// not owned by MuxLayer.
    pub external_default_route_owner: Option<String>,
    /// A route installed or required by an active mode is already present
    /// from another owner.
    pub conflicting_routes: bool,
    /// Fine-grained conflict classification (R1.7).
    pub conflict: TunConflictKind,
}

/// Platform-visible set of addresses that must stay on the host's physical
/// path while TUN owns the default route: upstream proxy endpoints and DNS
/// bootstrap resolvers. Private/LAN ranges are deliberately *not* added as a
/// blanket bypass; policy decides them per flow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunBypassPlan {
    pub excluded_ips: Vec<IpAddr>,
    /// Loopback is excluded by the Packet Tunnel itself; it must never appear
    /// in a tunnel's ingress packet flow.
    pub loopback_excluded_by_platform: bool,
    /// Always false: the plan never silently bypasses private ranges.
    pub private_ranges_bypassed: bool,
}

pub const MAX_BYPASS_ENDPOINTS: usize = 128;

/// Builds the bypass list for a TUN route installation from explicit upstream
/// evidence. A recursive/unspecified/multicast endpoint is rejected instead
/// of producing a broad route exclusion.
pub fn plan_tun_bypass(
    upstream_endpoints: &[IpAddr],
    dns_bootstrap: &[IpAddr],
) -> Result<TunBypassPlan, ModeError> {
    let mut seen = BTreeSet::new();
    for address in upstream_endpoints.iter().chain(dns_bootstrap.iter()) {
        if address.is_unspecified() || address.is_multicast() {
            return Err(ModeError::InvalidBypassPlan(format!(
                "endpoint {address} is not a unicast host address"
            )));
        }
        if address.is_loopback() {
            // Loopback never reaches the tunnel; no host route is needed and
            // adding one would be redundant rather than harmful.
            continue;
        }
        seen.insert(*address);
    }
    if seen.len() > MAX_BYPASS_ENDPOINTS {
        return Err(ModeError::InvalidBypassPlan(format!(
            "{} bypass endpoints exceed the {MAX_BYPASS_ENDPOINTS} limit",
            seen.len()
        )));
    }
    Ok(TunBypassPlan {
        excluded_ips: seen.into_iter().collect(),
        loopback_excluded_by_platform: true,
        private_ranges_bypassed: false,
    })
}

/// True when a host address can safely be written as a /32 or /128 bypass
/// route. Used by the extension packet-tunnel settings builder.
pub fn is_valid_bypass_address(address: &IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => !v4.is_unspecified() && !v4.is_broadcast() && !v4.is_multicast(),
        IpAddr::V6(v6) => *v6 != Ipv6Addr::UNSPECIFIED && !v6.is_multicast(),
    }
}

#[derive(Debug, Clone, Default)]
pub struct NetworkModeOwnership {
    states: BTreeMap<NetworkMode, ModeState>,
    owned: BTreeSet<NetworkMode>,
    last_error: BTreeMap<NetworkMode, String>,
}

impl NetworkModeOwnership {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self, mode: NetworkMode) -> ModeState {
        self.states
            .get(&mode)
            .copied()
            .unwrap_or(ModeState::Disconnected)
    }

    pub fn last_error(&self, mode: NetworkMode) -> Option<&str> {
        self.last_error.get(&mode).map(String::as_str)
    }

    /// Modes that currently hold or are acquiring/releasing resources.
    pub fn owned_modes(&self) -> Vec<NetworkMode> {
        self.owned.iter().copied().collect()
    }

    pub fn owns_resources(&self, mode: NetworkMode) -> bool {
        self.owned.contains(&mode)
    }

    /// Check whether starting `requested` is allowed with the modes that
    /// currently own platform resources.
    pub fn check_combination(&self, requested: NetworkMode) -> Result<(), ModeError> {
        let mut conflicting = Vec::new();
        for mode in self.owned_modes() {
            if mode == requested || !requested.owns_system_traffic() {
                continue;
            }
            let clash = match (requested, mode) {
                (NetworkMode::Tun, NetworkMode::TransparentProxy | NetworkMode::SystemProxy) => {
                    true
                }
                (NetworkMode::TransparentProxy | NetworkMode::SystemProxy, NetworkMode::Tun) => {
                    true
                }
                // Two instances of the same system-owning mode are rejected
                // by the state transition below; other combinations are
                // already validated product combinations.
                _ => false,
            };
            if clash {
                conflicting.push(mode);
            }
        }
        if conflicting.is_empty() {
            Ok(())
        } else {
            Err(ModeError::UnsupportedCombination {
                requested,
                conflicting,
            })
        }
    }

    /// Request activation. Returns the state to display (`Starting`); callers
    /// must confirm with [`confirm_connected`](Self::confirm_connected) only
    /// after the platform reports real success.
    pub fn request_start(
        &mut self,
        mode: NetworkMode,
        environment: &EnvironmentOwnership,
    ) -> Result<ModeState, ModeError> {
        let from = self.state(mode);
        if self.owned.contains(&mode) || from.is_active() {
            return Err(ModeError::InvalidTransition {
                mode,
                from,
                action: "start",
            });
        }
        self.check_combination(mode)?;
        if mode.owns_system_traffic() {
            match &environment.conflict {
                TunConflictKind::NoConflict => {}
                TunConflictKind::Partial(detail) => {
                    let reason = format!("partial_conflict:{detail}");
                    self.set_error(mode, reason.clone());
                    return Err(ModeError::ExternalConflict { mode, reason });
                }
                TunConflictKind::Explicit(detail) => {
                    let reason = format!("explicit_conflict:{detail}");
                    self.set_error(mode, reason.clone());
                    return Err(ModeError::ExternalConflict { mode, reason });
                }
                TunConflictKind::Unconfirmed(detail) => {
                    let reason = format!("unconfirmed_conflict:{detail}");
                    self.set_error(mode, reason.clone());
                    return Err(ModeError::ExternalConflict { mode, reason });
                }
            }
            if environment.third_party_vpn {
                self.set_error(mode, "third_party_vpn");
                return Err(ModeError::ExternalConflict {
                    mode,
                    reason: "third_party_vpn".to_owned(),
                });
            }
            if let Some(owner) = &environment.external_default_route_owner {
                self.set_error(mode, format!("external_default_route:{owner}"));
                return Err(ModeError::ExternalConflict {
                    mode,
                    reason: format!("external_default_route:{owner}"),
                });
            }
            if environment.conflicting_routes {
                self.set_error(mode, "conflicting_routes");
                return Err(ModeError::ExternalConflict {
                    mode,
                    reason: "conflicting_routes".to_owned(),
                });
            }
        }
        self.last_error.remove(&mode);
        self.owned.insert(mode);
        self.states.insert(mode, ModeState::Starting);
        Ok(ModeState::Starting)
    }

    pub fn confirm_connected(&mut self, mode: NetworkMode) -> Result<ModeState, ModeError> {
        let from = self.state(mode);
        if from != ModeState::Starting {
            return Err(ModeError::InvalidTransition {
                mode,
                from,
                action: "confirm_connected",
            });
        }
        self.states.insert(mode, ModeState::Connected);
        Ok(ModeState::Connected)
    }

    /// Record that activation failed before the platform reported connected.
    /// No platform resources were acquired, so ownership is released.
    pub fn fail_start(&mut self, mode: NetworkMode, detail: impl Into<String>) -> ModeState {
        self.last_error.insert(mode, detail.into());
        self.owned.remove(&mode);
        self.states.insert(mode, ModeState::Error);
        ModeState::Error
    }

    /// A failure while connected keeps ownership: the platform still has to be
    /// stopped or recovered before a restart is accepted.
    pub fn fail_connected(&mut self, mode: NetworkMode, detail: impl Into<String>) -> ModeState {
        self.last_error.insert(mode, detail.into());
        self.states.insert(mode, ModeState::Error);
        ModeState::Error
    }

    pub fn request_stop(&mut self, mode: NetworkMode) -> Result<ModeState, ModeError> {
        let from = self.state(mode);
        match from {
            ModeState::Starting | ModeState::Connected | ModeState::Error
                if self.owned.contains(&mode) =>
            {
                self.states.insert(mode, ModeState::Stopping);
                Ok(ModeState::Stopping)
            }
            ModeState::Conflict if self.owned.contains(&mode) => {
                self.states.insert(mode, ModeState::Stopping);
                Ok(ModeState::Stopping)
            }
            ModeState::Stopping => Ok(ModeState::Stopping),
            ModeState::Disconnected
            | ModeState::Conflict
            | ModeState::Error
            | ModeState::Starting
            | ModeState::Connected => {
                self.owned.remove(&mode);
                self.states.insert(mode, ModeState::Disconnected);
                Ok(ModeState::Disconnected)
            }
            ModeState::Recovering => Err(ModeError::InvalidTransition {
                mode,
                from,
                action: "stop",
            }),
        }
    }

    /// Confirm that platform resources were released. Idempotent.
    pub fn confirm_stopped(&mut self, mode: NetworkMode) -> Result<ModeState, ModeError> {
        let from = self.state(mode);
        match from {
            ModeState::Stopping
            | ModeState::Starting
            | ModeState::Connected
            | ModeState::Error
            | ModeState::Conflict
            | ModeState::Disconnected => {
                self.owned.remove(&mode);
                self.states.insert(mode, ModeState::Disconnected);
                self.last_error.remove(&mode);
                Ok(ModeState::Disconnected)
            }
            ModeState::Recovering => Err(ModeError::InvalidTransition {
                mode,
                from,
                action: "confirm_stopped",
            }),
        }
    }

    /// Enter journal-driven recovery after a crash or an interrupted stop.
    pub fn begin_recovery(&mut self, mode: NetworkMode) -> ModeState {
        self.states.insert(mode, ModeState::Recovering);
        ModeState::Recovering
    }

    pub fn finish_recovery(&mut self, mode: NetworkMode) -> ModeState {
        self.owned.remove(&mode);
        self.states.insert(mode, ModeState::Disconnected);
        self.last_error.remove(&mode);
        ModeState::Disconnected
    }

    pub fn mark_conflict(&mut self, mode: NetworkMode, detail: impl Into<String>) -> ModeState {
        // Dynamic reconciliation already released our own resources safely;
        // keep the conflict visible without pretending ownership remains.
        self.owned.remove(&mode);
        self.set_error(mode, detail);
        ModeState::Conflict
    }

    fn set_error(&mut self, mode: NetworkMode, detail: impl Into<String>) {
        self.last_error.insert(mode, detail.into());
        self.states.insert(mode, ModeState::Conflict);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(value: &str) -> IpAddr {
        value.parse().unwrap()
    }

    #[test]
    fn tun_and_transparent_proxy_are_mutually_exclusive() {
        let mut ownership = NetworkModeOwnership::new();
        let env = EnvironmentOwnership::default();
        assert_eq!(
            ownership.request_start(NetworkMode::TransparentProxy, &env),
            Ok(ModeState::Starting)
        );
        assert_eq!(
            ownership.confirm_connected(NetworkMode::TransparentProxy),
            Ok(ModeState::Connected)
        );

        let error = ownership
            .request_start(NetworkMode::Tun, &env)
            .expect_err("TUN must not run while transparent proxy owns the flow");
        assert_eq!(
            error,
            ModeError::UnsupportedCombination {
                requested: NetworkMode::Tun,
                conflicting: vec![NetworkMode::TransparentProxy],
            }
        );
        assert_eq!(ownership.state(NetworkMode::Tun), ModeState::Disconnected);
    }

    #[test]
    fn tun_and_system_proxy_are_mutually_exclusive_until_validated() {
        let mut ownership = NetworkModeOwnership::new();
        let env = EnvironmentOwnership::default();
        assert_eq!(
            ownership.request_start(NetworkMode::Tun, &env),
            Ok(ModeState::Starting)
        );
        assert_eq!(
            ownership.confirm_connected(NetworkMode::Tun),
            Ok(ModeState::Connected)
        );
        let error = ownership
            .request_start(NetworkMode::SystemProxy, &env)
            .expect_err("unvalidated TUN + system proxy combination is refused");
        assert_eq!(
            error,
            ModeError::UnsupportedCombination {
                requested: NetworkMode::SystemProxy,
                conflicting: vec![NetworkMode::Tun],
            }
        );
        // Explicit proxy is the shared loopback listener and remains allowed.
        assert_eq!(
            ownership.request_start(NetworkMode::ExplicitProxy, &env),
            Ok(ModeState::Starting)
        );
    }

    #[test]
    fn external_vpn_or_route_owner_puts_tun_in_conflict_without_ownership() {
        let mut ownership = NetworkModeOwnership::new();
        let env = EnvironmentOwnership {
            third_party_vpn: true,
            external_default_route_owner: None,
            conflicting_routes: false,
            conflict: TunConflictKind::NoConflict,
        };
        let error = ownership
            .request_start(NetworkMode::Tun, &env)
            .expect_err("third-party VPN must block TUN");
        assert_eq!(
            error,
            ModeError::ExternalConflict {
                mode: NetworkMode::Tun,
                reason: "third_party_vpn".to_owned(),
            }
        );
        assert_eq!(ownership.state(NetworkMode::Tun), ModeState::Conflict);
        assert!(!ownership.owns_resources(NetworkMode::Tun));
        assert!(ownership.owned_modes().is_empty());

        let mut ownership = NetworkModeOwnership::new();
        let env = EnvironmentOwnership {
            third_party_vpn: false,
            external_default_route_owner: Some("utun7".to_owned()),
            conflicting_routes: false,
            conflict: TunConflictKind::NoConflict,
        };
        assert!(ownership.request_start(NetworkMode::Tun, &env).is_err());
        assert_eq!(ownership.state(NetworkMode::Tun), ModeState::Conflict);
        assert_eq!(
            ownership.last_error(NetworkMode::Tun),
            Some("external_default_route:utun7")
        );
        // A later clean environment can start normally and clears the conflict.
        ownership
            .request_start(NetworkMode::Tun, &EnvironmentOwnership::default())
            .expect("clean env");
        assert_eq!(ownership.state(NetworkMode::Tun), ModeState::Starting);
    }

    #[test]
    fn conflict_classification_distinguishes_partial_explicit_unconfirmed_and_clean() {
        for (conflict, expected) in [
            (
                TunConflictKind::Partial("utun9 routes".to_owned()),
                "partial_conflict:utun9 routes",
            ),
            (
                TunConflictKind::Explicit("utun9 split default".to_owned()),
                "explicit_conflict:utun9 split default",
            ),
            (
                TunConflictKind::Unconfirmed("VPN app running".to_owned()),
                "unconfirmed_conflict:VPN app running",
            ),
        ] {
            let mut ownership = NetworkModeOwnership::new();
            let env = EnvironmentOwnership {
                conflict,
                ..EnvironmentOwnership::default()
            };
            let error = ownership.request_start(NetworkMode::Tun, &env).unwrap_err();
            assert_eq!(
                error,
                ModeError::ExternalConflict {
                    mode: NetworkMode::Tun,
                    reason: expected.to_owned(),
                }
            );
            assert_eq!(ownership.state(NetworkMode::Tun), ModeState::Conflict);
            assert!(!ownership.owns_resources(NetworkMode::Tun));
        }
        // A clean environment (including a dormant non-conflicting utun already
        // classified as NoConflict by the service) can still start TUN.
        let mut ownership = NetworkModeOwnership::new();
        ownership
            .request_start(NetworkMode::Tun, &EnvironmentOwnership::default())
            .unwrap();
    }

    #[test]
    fn full_lifecycle_and_idempotent_stop() {
        let mut ownership = NetworkModeOwnership::new();
        let env = EnvironmentOwnership::default();
        assert_eq!(
            ownership.request_start(NetworkMode::Tun, &env),
            Ok(ModeState::Starting)
        );
        assert!(matches!(
            ownership.request_start(NetworkMode::Tun, &env),
            Err(ModeError::InvalidTransition {
                from: ModeState::Starting,
                ..
            })
        ));
        assert_eq!(
            ownership.confirm_connected(NetworkMode::Tun),
            Ok(ModeState::Connected)
        );
        assert_eq!(
            ownership.request_stop(NetworkMode::Tun),
            Ok(ModeState::Stopping)
        );
        assert!(ownership.owns_resources(NetworkMode::Tun));
        assert_eq!(
            ownership.request_stop(NetworkMode::Tun),
            Ok(ModeState::Stopping),
            "second stop while stopping is idempotent"
        );
        assert_eq!(
            ownership.confirm_stopped(NetworkMode::Tun),
            Ok(ModeState::Disconnected)
        );
        assert_eq!(
            ownership.confirm_stopped(NetworkMode::Tun),
            Ok(ModeState::Disconnected),
            "confirming an already released mode is idempotent"
        );
        assert!(ownership.owned_modes().is_empty());
    }

    #[test]
    fn failure_and_recovery_paths_never_claim_connected() {
        let mut ownership = NetworkModeOwnership::new();
        let env = EnvironmentOwnership::default();
        ownership.request_start(NetworkMode::Tun, &env).unwrap();
        assert_eq!(
            ownership.fail_start(NetworkMode::Tun, "extension_not_activated"),
            ModeState::Error
        );
        assert!(!ownership.owns_resources(NetworkMode::Tun));
        assert_eq!(
            ownership.request_stop(NetworkMode::Tun),
            Ok(ModeState::Disconnected)
        );

        ownership.request_start(NetworkMode::Tun, &env).unwrap();
        ownership.confirm_connected(NetworkMode::Tun).unwrap();
        assert_eq!(
            ownership.fail_connected(NetworkMode::Tun, "gateway_disconnected"),
            ModeState::Error
        );
        // Error from a connected mode still requires an explicit stop path
        // before a new start is accepted.
        assert_eq!(
            ownership.request_stop(NetworkMode::Tun),
            Ok(ModeState::Stopping)
        );
        assert_eq!(
            ownership.begin_recovery(NetworkMode::Tun),
            ModeState::Recovering
        );
        assert!(ownership.owns_resources(NetworkMode::Tun));
        assert!(matches!(
            ownership.request_start(NetworkMode::Tun, &env),
            Err(ModeError::InvalidTransition {
                from: ModeState::Recovering,
                ..
            })
        ));
        assert_eq!(
            ownership.finish_recovery(NetworkMode::Tun),
            ModeState::Disconnected
        );
        assert!(!ownership.owns_resources(NetworkMode::Tun));
    }

    #[test]
    fn bypass_plan_excludes_only_declared_unicast_endpoints() {
        let plan = plan_tun_bypass(
            &[ip("203.0.113.10"), ip("2001:db8::10"), ip("203.0.113.10")],
            &[ip("192.0.2.53")],
        )
        .expect("valid plan");
        assert_eq!(
            plan.excluded_ips,
            vec![ip("192.0.2.53"), ip("203.0.113.10"), ip("2001:db8::10")]
        );
        assert!(plan.loopback_excluded_by_platform);
        assert!(!plan.private_ranges_bypassed);
        // No private range was added just because it is private.
        assert!(!plan
            .excluded_ips
            .iter()
            .any(|address| { matches!(address, IpAddr::V4(v4) if v4.is_private()) }));
    }

    #[test]
    fn bypass_plan_rejects_wildcard_or_multicast_endpoints() {
        for bad in ["0.0.0.0", "::", "224.0.0.1", "ff02::1"] {
            let error = plan_tun_bypass(&[ip(bad)], &[]).expect_err("must reject");
            assert!(matches!(error, ModeError::InvalidBypassPlan(_)));
        }
        let mut many = Vec::new();
        for index in 0..(MAX_BYPASS_ENDPOINTS + 1) {
            many.push(IpAddr::from([203, 0, 113, index as u8]));
        }
        assert!(matches!(
            plan_tun_bypass(&many, &[]),
            Err(ModeError::InvalidBypassPlan(_))
        ));
        assert!(is_valid_bypass_address(&ip("203.0.113.10")));
        assert!(!is_valid_bypass_address(&ip("255.255.255.255")));
        assert!(!is_valid_bypass_address(&ip("ff02::1")));
    }
}
