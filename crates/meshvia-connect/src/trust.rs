//! Local trust store: networks the user explicitly joined and the device keys
//! pinned for each network. Public keys only; no private key material.
//!
//! A paired device's Ed25519 identity key can never be silently replaced: the
//! same DeviceId always has the same identity key by construction. A new X25519
//! Noise key is accepted only when a newer self-signed certificate from the
//! same identity is presented (key rotation), or when the device is newly
//! approved through the controller's pairing flow.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use meshvia_types::{ErrorCode, MeshError, NetworkId};

use crate::identity::{DeviceId, DeviceRecord};

pub const TRUST_STORE_VERSION: u16 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetworkTrust {
    pub network_id: NetworkId,
    pub name: String,
    pub role: String,
    pub epoch: u64,
    pub peers: BTreeMap<String, DeviceRecord>,
    pub revoked: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TrustStoreData {
    version: u16,
    networks: BTreeMap<String, NetworkTrust>,
}

impl Default for TrustStoreData {
    fn default() -> Self {
        Self {
            version: TRUST_STORE_VERSION,
            networks: BTreeMap::new(),
        }
    }
}

pub struct TrustStore {
    path: PathBuf,
    data: Mutex<TrustStoreData>,
}

impl TrustStore {
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, MeshError> {
        let path = path.into();
        let data = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("trust store {} is invalid: {error}", path.display()),
                )
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => TrustStoreData::default(),
            Err(error) => {
                return Err(MeshError::with_context(
                    ErrorCode::IdentityStoreFailed,
                    format!("reading trust store {} failed: {error}", path.display()),
                ));
            }
        };
        Ok(Self {
            path,
            data: Mutex::new(data),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn save(&self, data: &TrustStoreData) -> Result<(), MeshError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                MeshError::with_context(
                    ErrorCode::IdentityStoreFailed,
                    format!("creating {} failed: {error}", parent.display()),
                )
            })?;
        }
        let temporary = self.path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(data).map_err(|error| {
            MeshError::with_context(ErrorCode::IdentityStoreFailed, error.to_string())
        })?;
        std::fs::write(&temporary, bytes).map_err(|error| {
            MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("writing {} failed: {error}", temporary.display()),
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&temporary, &self.path).map_err(|error| {
            MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("renaming {} failed: {error}", self.path.display()),
            )
        })
    }

    pub fn upsert_network(
        &self,
        network_id: NetworkId,
        name: impl Into<String>,
        role: impl Into<String>,
        epoch: u64,
    ) -> Result<(), MeshError> {
        let name = name.into();
        let role = role.into();
        let mut data = self
            .data
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match data.networks.get_mut(&network_id.to_hex()) {
            Some(entry) => {
                if epoch < entry.epoch {
                    return Err(MeshError::with_context(
                        ErrorCode::ReplayDetected,
                        "refusing a controller membership epoch rollback",
                    ));
                }
                entry.epoch = epoch;
                entry.role = role;
                entry.name = name;
            }
            None => {
                data.networks.insert(
                    network_id.to_hex(),
                    NetworkTrust {
                        network_id,
                        name,
                        role,
                        epoch,
                        peers: BTreeMap::new(),
                        revoked: BTreeSet::new(),
                    },
                );
            }
        }
        self.save(&data)
    }

    pub fn network(&self, network_id: NetworkId) -> Option<NetworkTrust> {
        self.data
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .networks
            .get(&network_id.to_hex())
            .cloned()
    }

    pub fn networks(&self) -> Vec<NetworkTrust> {
        self.data
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .networks
            .values()
            .cloned()
            .collect()
    }

    /// Adds or rotates a peer. An existing DeviceId can never change its
    /// Ed25519 identity key. A Noise key rotation requires a newer, valid
    /// certificate from the same identity.
    pub fn upsert_peer(
        &self,
        network_id: NetworkId,
        record: DeviceRecord,
    ) -> Result<(), MeshError> {
        record.verify()?;
        let mut data = self
            .data
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let network = data.networks.get_mut(&network_id.to_hex()).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "network is not present in the local trust store",
            )
        })?;
        if network.revoked.contains(&record.device_id.to_hex()) {
            return Err(MeshError::with_context(
                ErrorCode::DeviceRevoked,
                "device has been revoked in this network",
            ));
        }
        let key = record.device_id.to_hex();
        if let Some(existing) = network.peers.get(&key) {
            if existing.identity_public != record.identity_public
                || existing.device_id != record.device_id
            {
                return Err(MeshError::with_context(
                    ErrorCode::UntrustedDevice,
                    "refusing to replace a paired device identity key",
                ));
            }
            if existing.noise_public != record.noise_public
                && record.certificate.issued_at_ms <= existing.certificate.issued_at_ms
            {
                return Err(MeshError::with_context(
                    ErrorCode::UntrustedDevice,
                    "refusing a non-newer device key rotation",
                ));
            }
        }
        network.peers.insert(key, record);
        self.save(&data)
    }

    pub fn upsert_network_members(
        &self,
        network_id: NetworkId,
        epoch: u64,
        members: &[DeviceRecord],
        revoked: &[DeviceId],
    ) -> Result<(), MeshError> {
        let mut data = self
            .data
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let network = data.networks.get_mut(&network_id.to_hex()).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "network is not present in the local trust store",
            )
        })?;
        if epoch < network.epoch {
            return Err(MeshError::with_context(
                ErrorCode::ReplayDetected,
                "refusing a controller membership epoch rollback",
            ));
        }
        network.epoch = epoch;
        for device in revoked {
            network.revoked.insert(device.to_hex());
        }
        for member in members {
            member.verify()?;
            let key = member.device_id.to_hex();
            if network.revoked.contains(&key) {
                continue;
            }
            if let Some(existing) = network.peers.get(&key) {
                if existing.identity_public != member.identity_public {
                    return Err(MeshError::with_context(
                        ErrorCode::UntrustedDevice,
                        "controller attempted to replace a paired device identity key",
                    ));
                }
            }
            network.peers.insert(key, member.clone());
        }
        self.save(&data)
    }

    pub fn revoke(&self, network_id: NetworkId, device_id: DeviceId) -> Result<(), MeshError> {
        let mut data = self
            .data
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let network = data
            .networks
            .get_mut(&network_id.to_hex())
            .ok_or_else(|| MeshError::new(ErrorCode::NetworkUnauthorized))?;
        network.revoked.insert(device_id.to_hex());
        network.peers.remove(&device_id.to_hex());
        self.save(&data)
    }

    pub fn peer(&self, network_id: NetworkId, device_id: DeviceId) -> Option<DeviceRecord> {
        self.network(network_id)
            .and_then(|network| network.peers.get(&device_id.to_hex()).cloned())
    }

    pub fn is_revoked(&self, network_id: NetworkId, device_id: DeviceId) -> bool {
        self.network(network_id)
            .map(|network| network.revoked.contains(&device_id.to_hex()))
            .unwrap_or(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::DeviceIdentity;

    fn store() -> (TrustStore, NetworkId) {
        let path = std::env::temp_dir().join(format!(
            "meshvia-p1-trust-test-{}-{}.json",
            std::process::id(),
            getrandom::u32().expect("OS randomness")
        ));
        let store = TrustStore::load(&path).unwrap();
        let network = NetworkId::from_bytes([9; 16]);
        store.upsert_network(network, "test", "admin", 1).unwrap();
        (store, network)
    }

    #[test]
    fn refuses_identity_replacement_and_accepts_newer_noise_rotation() {
        let (store, network) = store();
        let identity = DeviceIdentity::generate();
        let record = identity.record("Node");
        store.upsert_peer(network, record.clone()).unwrap();

        let other = DeviceIdentity::generate();
        let mut forged = other.record("Node");
        forged.device_id = record.device_id;
        forged.certificate.device_id = record.device_id;
        let forged_error = store.upsert_peer(network, forged).unwrap_err();
        assert!(matches!(
            forged_error.code,
            ErrorCode::InvalidDeviceId | ErrorCode::UntrustedDevice
        ));

        let rotated = identity.rotate_noise_key();
        let rotated_record = rotated.record("Node");
        store.upsert_peer(network, rotated_record.clone()).unwrap();
        assert_eq!(
            store
                .peer(network, identity.device_id())
                .unwrap()
                .noise_public,
            rotated_record.noise_public
        );

        // An older certificate cannot roll the key back.
        assert_eq!(
            store.upsert_peer(network, record).unwrap_err().code,
            ErrorCode::UntrustedDevice
        );
    }

    #[test]
    fn membership_epoch_cannot_roll_back() {
        let (store, network) = store();
        store.upsert_network_members(network, 5, &[], &[]).unwrap();
        assert_eq!(
            store
                .upsert_network_members(network, 4, &[], &[])
                .unwrap_err()
                .code,
            ErrorCode::ReplayDetected
        );
        assert_eq!(
            store
                .upsert_network(network, "test", "admin", 3)
                .unwrap_err()
                .code,
            ErrorCode::ReplayDetected
        );
        assert_eq!(store.network(network).unwrap().epoch, 5);
    }

    #[test]
    fn revoke_removes_trust_and_rejects_new_membership() {
        let (store, network) = store();
        let identity = DeviceIdentity::generate();
        let record = identity.record("Node");
        store.upsert_peer(network, record.clone()).unwrap();
        store.revoke(network, identity.device_id()).unwrap();
        assert!(store.is_revoked(network, identity.device_id()));
        assert!(store.peer(network, identity.device_id()).is_none());
        assert_eq!(
            store.upsert_peer(network, record).unwrap_err().code,
            ErrorCode::DeviceRevoked
        );
    }
}
