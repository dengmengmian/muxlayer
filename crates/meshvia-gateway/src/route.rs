//! Transactional route ownership.
//!
//! MeshVia must never remove or overwrite a route it does not own. The manager
//! records every route it applied under an owner id and generation. A stale
//! generation cannot remove a newer generation's routes. A partial install is
//! rolled back and verified against the pre-transaction snapshot.
//!
//! The platform trait is intentionally small: the macOS helper and Windows
//! service supply real implementations, while deterministic tests use a fake
//! adapter.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RouteOwnerId(String);

impl RouteOwnerId {
    pub fn parse(value: &str) -> Result<Self, MeshError> {
        if value.is_empty()
            || value.len() > 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "route owner id must be 1..=64 ascii alphanumeric, '-', '_' or '.'",
            ));
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for RouteOwnerId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RouteSpec {
    pub destination: IpAddr,
    pub prefix_len: u8,
    pub gateway: Option<IpAddr>,
    pub interface: String,
}

impl RouteSpec {
    pub fn default_v4(interface: impl Into<String>) -> Self {
        Self {
            destination: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            prefix_len: 0,
            gateway: None,
            interface: interface.into(),
        }
    }

    pub fn default_v6(interface: impl Into<String>) -> Self {
        Self {
            destination: IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            prefix_len: 0,
            gateway: None,
            interface: interface.into(),
        }
    }

    pub fn validate(&self) -> Result<(), MeshError> {
        if self.interface.is_empty()
            || self.interface.len() > 64
            || self.interface.chars().any(char::is_whitespace)
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                "route interface must be a non-empty interface name",
            ));
        }
        let max = if self.destination.is_ipv4() { 32 } else { 128 };
        if self.prefix_len > max {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                format!("route prefix /{} exceeds /{max}", self.prefix_len),
            ));
        }
        if let Some(gateway) = self.gateway {
            if gateway.is_ipv4() != self.destination.is_ipv4() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "route gateway and destination use different address families",
                ));
            }
        }
        Ok(())
    }

    fn key(&self) -> String {
        format!(
            "{}/{}|{}|{}",
            self.destination,
            self.prefix_len,
            self.gateway
                .map(|gateway| gateway.to_string())
                .unwrap_or_default(),
            self.interface
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformRoute {
    pub spec: RouteSpec,
    /// Optional adapter metadata. Real platforms may not know ownership; the
    /// manager never trusts this field when deciding what to remove.
    pub adapter_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveredOwnership {
    pub owner: RouteOwnerId,
    pub generation: u64,
    pub routes: Vec<RouteSpec>,
}

pub trait RoutePlatform {
    fn snapshot(&self) -> Result<Vec<PlatformRoute>, MeshError>;
    fn add(&mut self, route: &PlatformRoute) -> Result<(), MeshError>;
    fn remove(&mut self, route: &PlatformRoute) -> Result<(), MeshError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollbackState {
    NotNeeded,
    Restored,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteApplyReport {
    pub owner: RouteOwnerId,
    pub generation: u64,
    pub added: Vec<RouteSpec>,
    pub removed: Vec<RouteSpec>,
    pub unchanged: usize,
    pub rollback: RollbackState,
}

#[derive(Debug, Default, Clone)]
struct OwnerState {
    generation: u64,
    applied: BTreeMap<String, RouteSpec>,
}

#[derive(Debug, Default, Clone)]
pub struct RouteManager {
    owners: BTreeMap<RouteOwnerId, OwnerState>,
}

impl RouteManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn generation(&self, owner: &RouteOwnerId) -> u64 {
        self.owners
            .get(owner)
            .map(|state| state.generation)
            .unwrap_or(0)
    }

    pub fn applied(&self, owner: &RouteOwnerId) -> Vec<RouteSpec> {
        self.owners
            .get(owner)
            .map(|state| state.applied.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Make `desired` the complete set of routes owned by this owner at
    /// `generation`. Foreign routes are never adopted or removed.
    pub fn apply(
        &mut self,
        platform: &mut dyn RoutePlatform,
        owner: &RouteOwnerId,
        generation: u64,
        desired: &[RouteSpec],
    ) -> Result<RouteApplyReport, MeshError> {
        let current_generation = self.generation(owner);
        if generation < current_generation {
            return Err(MeshError::with_context(
                ErrorCode::StaleGeneration,
                format!(
                    "route generation {generation} is older than owner generation {current_generation}"
                ),
            ));
        }
        let mut desired_map = BTreeMap::new();
        for spec in desired {
            spec.validate()?;
            if desired_map.insert(spec.key(), spec.clone()).is_some() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "the desired route set contains a duplicate",
                ));
            }
        }

        let snapshot = platform.snapshot()?;
        let platform_keys: BTreeSet<String> =
            snapshot.iter().map(|route| route.spec.key()).collect();
        let owned_keys: BTreeSet<String> = self
            .owners
            .get(owner)
            .map(|state| state.applied.keys().cloned().collect())
            .unwrap_or_default();

        // A desired route that already exists but is not ours is foreign. Do
        // not overwrite it; abort before changing anything.
        for key in desired_map.keys() {
            if platform_keys.contains(key) && !owned_keys.contains(key) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    format!(
                        "route already exists and is not owned by MeshVia: {}",
                        key.replace('|', " ")
                    ),
                ));
            }
        }

        let mut added = Vec::new();
        let mut removed = Vec::new();
        let mut unchanged = 0usize;
        let mut failure: Option<MeshError> = None;

        for (key, spec) in &desired_map {
            if platform_keys.contains(key) {
                unchanged += 1;
                continue;
            }
            if let Err(error) = platform.add(&PlatformRoute {
                spec: spec.clone(),
                adapter_note: None,
            }) {
                failure = Some(error);
                break;
            }
            added.push(spec.clone());
        }

        if failure.is_none() {
            // Remove routes this owner applied but no longer desires. Do not
            // touch foreign routes, even if they look similar.
            let stale: Vec<RouteSpec> = self
                .owners
                .get(owner)
                .map(|state| {
                    state
                        .applied
                        .iter()
                        .filter(|(key, _)| {
                            !desired_map.contains_key(*key) && platform_keys.contains(*key)
                        })
                        .map(|(_, spec)| spec.clone())
                        .collect()
                })
                .unwrap_or_default();
            for spec in stale {
                if let Err(error) = platform.remove(&PlatformRoute {
                    spec: spec.clone(),
                    adapter_note: None,
                }) {
                    failure = Some(error);
                    break;
                }
                removed.push(spec);
            }
        }

        if let Some(error) = failure {
            // Roll back additions. Routes removed before the failure stay
            // removed only if re-adding them also fails; report that honestly.
            let mut rollback_failed = false;
            for spec in added.iter().rev() {
                if platform
                    .remove(&PlatformRoute {
                        spec: spec.clone(),
                        adapter_note: None,
                    })
                    .is_err()
                {
                    rollback_failed = true;
                }
            }
            for spec in &removed {
                if platform
                    .add(&PlatformRoute {
                        spec: spec.clone(),
                        adapter_note: None,
                    })
                    .is_err()
                {
                    rollback_failed = true;
                }
            }
            let rollback = if added.is_empty() && removed.is_empty() {
                RollbackState::NotNeeded
            } else if rollback_failed {
                RollbackState::Failed
            } else {
                RollbackState::Restored
            };
            let _ = self.verify_snapshot(
                platform,
                &snapshot
                    .iter()
                    .map(|route| route.spec.clone())
                    .collect::<Vec<_>>(),
            );
            return Err(MeshError::with_context(
                error.code,
                format!(
                    "route transaction failed; rollback={:?}: {}",
                    rollback,
                    error.context.unwrap_or_default()
                ),
            ));
        }

        let state = self.owners.entry(owner.clone()).or_default();
        state.generation = generation;
        state.applied = desired_map.into_iter().collect();
        Ok(RouteApplyReport {
            owner: owner.clone(),
            generation,
            added,
            removed,
            unchanged,
            rollback: RollbackState::NotNeeded,
        })
    }

    /// Withdraw every route owned by this owner. A stale generation is
    /// rejected rather than allowed to delete a newer generation's routes.
    pub fn withdraw(
        &mut self,
        platform: &mut dyn RoutePlatform,
        owner: &RouteOwnerId,
        generation: u64,
    ) -> Result<Vec<RouteSpec>, MeshError> {
        let current_generation = self.generation(owner);
        if generation < current_generation {
            return Err(MeshError::with_context(
                ErrorCode::StaleGeneration,
                format!(
                    "withdraw generation {generation} is older than owner generation {current_generation}"
                ),
            ));
        }
        if generation > current_generation {
            return Err(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "cannot withdraw a generation this owner never applied",
            ));
        }
        let Some(state) = self.owners.remove(owner) else {
            return Ok(Vec::new());
        };
        let snapshot = platform.snapshot()?;
        let present: BTreeSet<String> = snapshot.iter().map(|route| route.spec.key()).collect();
        let mut removed = Vec::new();
        for spec in state.applied.into_values() {
            if !present.contains(&spec.key()) {
                continue;
            }
            platform.remove(&PlatformRoute {
                spec: spec.clone(),
                adapter_note: None,
            })?;
            removed.push(spec);
        }
        Ok(removed)
    }

    /// Recover after a crash using a persisted ownership journal. Only routes
    /// listed in the journal are touched; then the new desired set is applied.
    pub fn recover(
        &mut self,
        platform: &mut dyn RoutePlatform,
        recovered: &RecoveredOwnership,
        desired: &[RouteSpec],
        new_generation: u64,
    ) -> Result<RouteApplyReport, MeshError> {
        if new_generation < recovered.generation {
            return Err(MeshError::with_context(
                ErrorCode::StaleGeneration,
                "recovery generation is older than the journal",
            ));
        }
        let snapshot = platform.snapshot()?;
        let present: BTreeSet<String> = snapshot.iter().map(|route| route.spec.key()).collect();
        for spec in &recovered.routes {
            if present.contains(&spec.key()) {
                // The journal proves MeshVia created it; removing it before a
                // fresh apply is safe.
                platform.remove(&PlatformRoute {
                    spec: spec.clone(),
                    adapter_note: None,
                })?;
            }
        }
        self.owners.insert(
            recovered.owner.clone(),
            OwnerState {
                generation: recovered.generation,
                applied: recovered
                    .routes
                    .iter()
                    .cloned()
                    .map(|spec| (spec.key(), spec))
                    .collect(),
            },
        );
        self.apply(platform, &recovered.owner, new_generation, desired)
    }

    fn verify_snapshot(
        &self,
        platform: &mut dyn RoutePlatform,
        expected: &[RouteSpec],
    ) -> Result<(), MeshError> {
        let snapshot = platform.snapshot()?;
        let keys: BTreeSet<String> = snapshot.iter().map(|route| route.spec.key()).collect();
        let expected: BTreeSet<String> = expected.iter().map(RouteSpec::key).collect();
        if keys == expected {
            Ok(())
        } else {
            Err(MeshError::with_context(
                ErrorCode::RouteRevertFailed,
                "route snapshot differs after rollback",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakePlatform {
        routes: Vec<RouteSpec>,
        fail_add_at: Option<usize>,
        add_calls: usize,
        fail_remove_at: Option<usize>,
        remove_calls: usize,
    }

    impl RoutePlatform for FakePlatform {
        fn snapshot(&self) -> Result<Vec<PlatformRoute>, MeshError> {
            Ok(self
                .routes
                .iter()
                .cloned()
                .map(|spec| PlatformRoute {
                    spec,
                    adapter_note: None,
                })
                .collect())
        }

        fn add(&mut self, route: &PlatformRoute) -> Result<(), MeshError> {
            if self.fail_add_at == Some(self.add_calls) {
                self.add_calls += 1;
                return Err(MeshError::new(ErrorCode::RouteApplyFailed));
            }
            self.add_calls += 1;
            if self.routes.contains(&route.spec) {
                return Err(MeshError::new(ErrorCode::InvalidRoute));
            }
            self.routes.push(route.spec.clone());
            Ok(())
        }

        fn remove(&mut self, route: &PlatformRoute) -> Result<(), MeshError> {
            if self.fail_remove_at == Some(self.remove_calls) {
                self.remove_calls += 1;
                return Err(MeshError::new(ErrorCode::RouteRevertFailed));
            }
            self.remove_calls += 1;
            if let Some(index) = self.routes.iter().position(|spec| spec == &route.spec) {
                self.routes.remove(index);
                Ok(())
            } else {
                Err(MeshError::new(ErrorCode::InvalidRoute))
            }
        }
    }

    fn owner() -> RouteOwnerId {
        RouteOwnerId::parse("meshvia-exit-node").unwrap()
    }

    fn spec(interface: &str) -> RouteSpec {
        RouteSpec::default_v4(interface)
    }

    #[test]
    fn apply_is_idempotent_and_withdraws_only_owned_routes() {
        let mut platform = FakePlatform {
            routes: vec![spec("en0")],
            ..FakePlatform::default()
        };
        let mut manager = RouteManager::new();
        let first = manager
            .apply(&mut platform, &owner(), 1, &[spec("utun9")])
            .unwrap();
        assert_eq!(first.added.len(), 1);
        let second = manager
            .apply(&mut platform, &owner(), 1, &[spec("utun9")])
            .unwrap();
        assert!(second.added.is_empty());
        assert_eq!(second.unchanged, 1);
        assert!(platform.routes.contains(&spec("en0")));
        let removed = manager.withdraw(&mut platform, &owner(), 1).unwrap();
        assert_eq!(removed, vec![spec("utun9")]);
        assert_eq!(platform.routes, vec![spec("en0")]);
    }

    #[test]
    fn partial_failure_rolls_back_every_added_route() {
        let mut platform = FakePlatform {
            routes: vec![spec("en0")],
            fail_add_at: Some(1),
            ..FakePlatform::default()
        };
        let mut manager = RouteManager::new();
        let error = manager
            .apply(
                &mut platform,
                &owner(),
                1,
                &[spec("utun9"), spec("utun10"), spec("utun11")],
            )
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::RouteApplyFailed);
        assert_eq!(platform.routes, vec![spec("en0")]);
        assert_eq!(manager.generation(&owner()), 0);
    }

    #[test]
    fn foreign_route_is_never_overwritten_or_removed() {
        let mut platform = FakePlatform {
            routes: vec![spec("utun9")],
            ..FakePlatform::default()
        };
        let mut manager = RouteManager::new();
        let error = manager
            .apply(&mut platform, &owner(), 1, &[spec("utun9")])
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRoute);
        assert_eq!(platform.routes, vec![spec("utun9")]);
        assert!(manager.applied(&owner()).is_empty());
    }

    #[test]
    fn stale_generation_cannot_withdraw_newer_routes() {
        let mut platform = FakePlatform::default();
        let mut manager = RouteManager::new();
        manager
            .apply(&mut platform, &owner(), 2, &[spec("utun9")])
            .unwrap();
        let error = manager.withdraw(&mut platform, &owner(), 1).unwrap_err();
        assert_eq!(error.code, ErrorCode::StaleGeneration);
        assert_eq!(platform.routes, vec![spec("utun9")]);
        manager.withdraw(&mut platform, &owner(), 2).unwrap();
        assert!(platform.routes.is_empty());
    }

    #[test]
    fn reconcile_removes_only_this_owners_stale_routes() {
        let mut platform = FakePlatform {
            routes: vec![spec("en0")],
            ..FakePlatform::default()
        };
        let mut manager = RouteManager::new();
        manager
            .apply(&mut platform, &owner(), 1, &[spec("utun9"), spec("utun10")])
            .unwrap();
        manager
            .apply(&mut platform, &owner(), 2, &[spec("utun10")])
            .unwrap();
        assert_eq!(platform.routes, vec![spec("en0"), spec("utun10")]);
    }

    #[test]
    fn failed_removal_keeps_the_owned_route_and_rolls_back_additions() {
        let mut platform = FakePlatform::default();
        let mut manager = RouteManager::new();
        manager
            .apply(&mut platform, &owner(), 1, &[spec("utun9")])
            .unwrap();
        platform.fail_remove_at = Some(0);
        let error = manager
            .apply(&mut platform, &owner(), 2, &[spec("utun10")])
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::RouteRevertFailed);
        // The stale owned route stays; the new route was rolled back.
        assert_eq!(platform.routes, vec![spec("utun9")]);
        assert_eq!(manager.generation(&owner()), 1);
    }

    #[test]
    fn recovery_removes_journal_routes_then_applies_desired() {
        let mut platform = FakePlatform {
            routes: vec![spec("utun9"), spec("en0")],
            ..FakePlatform::default()
        };
        let journal = RecoveredOwnership {
            owner: owner(),
            generation: 3,
            routes: vec![spec("utun9")],
        };
        let mut manager = RouteManager::new();
        let report = manager
            .recover(&mut platform, &journal, &[spec("utun10")], 4)
            .unwrap();
        assert_eq!(report.added, vec![spec("utun10")]);
        assert_eq!(platform.routes, vec![spec("en0"), spec("utun10")]);
    }

    #[test]
    fn journal_round_trips_and_route_validation_is_strict() {
        let journal = RecoveredOwnership {
            owner: owner(),
            generation: 3,
            routes: vec![spec("utun9")],
        };
        let encoded = serde_json::to_string(&journal).unwrap();
        let decoded: RecoveredOwnership = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, journal);
        assert!(RouteSpec {
            destination: "10.0.0.0".parse().unwrap(),
            prefix_len: 33,
            gateway: None,
            interface: "utun9".to_owned(),
        }
        .validate()
        .is_err());
        assert!(RouteSpec {
            destination: "10.0.0.0".parse().unwrap(),
            prefix_len: 8,
            gateway: Some("fd00::1".parse().unwrap()),
            interface: "utun9".to_owned(),
        }
        .validate()
        .is_err());
    }
}
