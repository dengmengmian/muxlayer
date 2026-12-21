//! Remote service authorization model (skeleton, not an authentication server).
//! Network membership alone must never authorize file, shell, or desktop access.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RemotePermission {
    Terminal,
    FilesRead,
    FilesWrite,
    AiSession,
    DesktopView,
    DesktopControl,
}

#[derive(Debug, Default, Clone)]
pub struct DeviceGrant {
    pub network_member: bool,
    allowed: BTreeSet<RemotePermission>,
}

impl DeviceGrant {
    pub fn grant(&mut self, permission: RemotePermission) {
        self.allowed.insert(permission);
    }

    pub fn revoke(&mut self, permission: RemotePermission) {
        self.allowed.remove(&permission);
    }

    pub fn permits(&self, permission: RemotePermission) -> bool {
        self.network_member && self.allowed.contains(&permission)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denies_remote_access_by_default() {
        let grant = DeviceGrant::default();
        assert!(!grant.permits(RemotePermission::Terminal));
    }

    #[test]
    fn membership_does_not_implicitly_grant_privileges() {
        let grant = DeviceGrant {
            network_member: true,
            ..DeviceGrant::default()
        };
        assert!(!grant.permits(RemotePermission::FilesRead));
        assert!(!grant.permits(RemotePermission::DesktopControl));
    }

    #[test]
    fn grants_are_service_specific_and_revocable() {
        let mut grant = DeviceGrant {
            network_member: true,
            ..DeviceGrant::default()
        };
        grant.grant(RemotePermission::FilesRead);
        assert!(grant.permits(RemotePermission::FilesRead));
        assert!(!grant.permits(RemotePermission::FilesWrite));
        grant.revoke(RemotePermission::FilesRead);
        assert!(!grant.permits(RemotePermission::FilesRead));
    }
}
