//! Remote service authorization.
//!
//! Joining a mesh network never grants terminal, file or desktop access. Each
//! service is enabled explicitly per device with a bounded lifetime. This is
//! the client-side gate; the remote macOS account and system Remote Login /
//! Screen Sharing permissions remain the final authority, and SSH host keys are
//! verified independently of network membership.

use std::time::Duration;

use meshvia_connect::identity::DeviceId;
use meshvia_types::MeshError;

use crate::config::{DesktopConfig, RemoteGrant, RemoteService};

pub const DEFAULT_GRANT_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
pub const MIN_GRANT_TTL: Duration = Duration::from_secs(60);
pub const MAX_GRANT_TTL: Duration = Duration::from_secs(90 * 24 * 60 * 60);

pub struct RemoteAccess;

impl RemoteAccess {
    pub fn grant(
        config: &mut DesktopConfig,
        device_id: DeviceId,
        service: RemoteService,
        now_ms: u64,
        ttl: Duration,
    ) -> Result<RemoteGrant, MeshError> {
        let ttl = ttl.clamp(MIN_GRANT_TTL, MAX_GRANT_TTL);
        let grant = RemoteGrant {
            device_id,
            service,
            granted_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(ttl.as_millis() as u64),
        };
        config
            .remote_grants
            .retain(|existing| !(existing.device_id == device_id && existing.service == service));
        config.remote_grants.push(grant.clone());
        Ok(grant)
    }

    pub fn revoke(config: &mut DesktopConfig, device_id: DeviceId, service: RemoteService) -> bool {
        let before = config.remote_grants.len();
        config
            .remote_grants
            .retain(|grant| !(grant.device_id == device_id && grant.service == service));
        config.remote_grants.len() != before
    }

    pub fn allowed(
        config: &DesktopConfig,
        device_id: DeviceId,
        service: RemoteService,
        now_ms: u64,
    ) -> bool {
        config.grant(device_id, service, now_ms)
    }

    pub fn allowed_services(
        config: &DesktopConfig,
        device_id: DeviceId,
        now_ms: u64,
    ) -> Vec<RemoteService> {
        [
            RemoteService::Terminal,
            RemoteService::Files,
            RemoteService::Desktop,
        ]
        .into_iter()
        .filter(|service| config.grant(device_id, *service, now_ms))
        .collect()
    }

    pub fn prune_expired(config: &mut DesktopConfig, now_ms: u64) -> usize {
        let before = config.remote_grants.len();
        config
            .remote_grants
            .retain(|grant| grant.expires_at_ms > now_ms);
        before - config.remote_grants.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_connect::identity::DeviceIdentity;

    #[test]
    fn default_is_deny_and_grants_are_scoped() {
        let device = DeviceIdentity::generate().device_id();
        let other = DeviceIdentity::generate().device_id();
        let mut config = DesktopConfig::default();
        assert!(!RemoteAccess::allowed(
            &config,
            device,
            RemoteService::Terminal,
            1
        ));
        let grant = RemoteAccess::grant(
            &mut config,
            device,
            RemoteService::Terminal,
            1_000,
            Duration::from_secs(60),
        )
        .unwrap();
        assert_eq!(grant.expires_at_ms, 61_000);
        assert!(RemoteAccess::allowed(
            &config,
            device,
            RemoteService::Terminal,
            60_999
        ));
        assert!(!RemoteAccess::allowed(
            &config,
            device,
            RemoteService::Terminal,
            61_000
        ));
        assert!(!RemoteAccess::allowed(
            &config,
            device,
            RemoteService::Files,
            60_999
        ));
        assert!(!RemoteAccess::allowed(
            &config,
            other,
            RemoteService::Terminal,
            60_999
        ));
        assert_eq!(
            RemoteAccess::allowed_services(&config, device, 60_999),
            vec![RemoteService::Terminal]
        );
        assert!(RemoteAccess::revoke(
            &mut config,
            device,
            RemoteService::Terminal
        ));
        assert!(!RemoteAccess::allowed(
            &config,
            device,
            RemoteService::Terminal,
            60_999
        ));
    }

    #[test]
    fn grant_replacement_and_ttl_clamp() {
        let device = DeviceIdentity::generate().device_id();
        let mut config = DesktopConfig::default();
        let short = RemoteAccess::grant(
            &mut config,
            device,
            RemoteService::Files,
            0,
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(short.expires_at_ms, MIN_GRANT_TTL.as_millis() as u64);
        let long = RemoteAccess::grant(
            &mut config,
            device,
            RemoteService::Files,
            10,
            Duration::from_secs(365 * 24 * 60 * 60),
        )
        .unwrap();
        assert_eq!(long.expires_at_ms, MAX_GRANT_TTL.as_millis() as u64 + 10);
        assert_eq!(config.remote_grants.len(), 1);
        assert_eq!(
            RemoteAccess::prune_expired(&mut config, long.expires_at_ms),
            1
        );
    }
}
