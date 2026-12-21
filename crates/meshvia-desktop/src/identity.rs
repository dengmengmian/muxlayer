//! Device identity lifecycle for the desktop agent.
//!
//! The Keychain store is the default on macOS. A file store is available only
//! through the explicit `MESHVIA_DESKTOP_STORE=file` development switch; a
//! Keychain failure is surfaced, never silently downgraded to a file.

use std::path::Path;
use std::sync::Arc;

use meshvia_connect::identity::{
    load_or_create_identity, DeviceIdentity, FileIdentityStore, IdentityStore,
};
use meshvia_types::MeshError;
use serde::Serialize;

const PROFILE: &str = "desktop";

#[derive(Debug, Clone, Serialize)]
pub struct IdentitySummary {
    pub device_id: String,
    pub fingerprint: String,
    pub identity_public: String,
    pub noise_public: String,
    pub created_at_ms: u64,
    pub store: String,
    pub profile: String,
}

pub struct IdentityHandle {
    identity: Arc<DeviceIdentity>,
    store: String,
}

impl IdentityHandle {
    pub async fn open(state_dir: &Path, allow_file_store: bool) -> Result<Self, MeshError> {
        let (store, label): (Box<dyn IdentityStore>, String) = if allow_file_store {
            (
                Box::new(FileIdentityStore::new(state_dir.join("identity"))),
                "file (explicit development store)".to_owned(),
            )
        } else {
            #[cfg(target_os = "macos")]
            {
                (
                    Box::new(
                        meshvia_connect::identity::KeychainIdentityStore::with_service(
                            "com.meshvia.app.identity",
                        ),
                    ),
                    "macos-keychain".to_owned(),
                )
            }
            #[cfg(not(target_os = "macos"))]
            {
                (
                    Box::new(FileIdentityStore::new(state_dir.join("identity"))),
                    "file (no platform keychain available)".to_owned(),
                )
            }
        };
        let identity = load_or_create_identity(store.as_ref(), PROFILE).await?;
        Ok(Self {
            identity: Arc::new(identity),
            store: label,
        })
    }

    pub fn identity(&self) -> Arc<DeviceIdentity> {
        self.identity.clone()
    }

    pub fn summary(&self, display_name: &str) -> IdentitySummary {
        let identity = &self.identity;
        IdentitySummary {
            device_id: identity.device_id().to_hex(),
            fingerprint: identity.device_id().fingerprint(),
            identity_public: hex::encode(identity.identity_public()),
            noise_public: hex::encode(identity.noise_public()),
            created_at_ms: identity.created_at_ms(),
            store: format!("{} · {}", self.store, display_name),
            profile: PROFILE.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn file_identity_is_stable_across_opens() {
        let dir =
            std::env::temp_dir().join(format!("meshvia-desktop-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = IdentityHandle::open(&dir, true).await.unwrap();
        let second = IdentityHandle::open(&dir, true).await.unwrap();
        assert_eq!(
            first.summary("Mac").device_id,
            second.summary("Mac").device_id
        );
        let identity = first.identity();
        assert_eq!(identity.device_id().to_hex().len(), 64);
    }
}
