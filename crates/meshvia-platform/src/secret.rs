//! Secret storage contract.
//!
//! Values are zeroized on drop, have no `Clone`, and never appear in `Debug`
//! output, errors or event payloads. Platform adapters map this to Keychain,
//! Android Keystore, DPAPI or an OS credential store as appropriate.

use crate::host::PlatformResult;
use async_trait::async_trait;
use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SecretKey(String);

impl SecretKey {
    pub const MAX_LEN: usize = 128;

    pub fn new(value: impl Into<String>) -> Result<Self, MeshError> {
        let value = value.into();
        if value.is_empty() || value.len() > Self::MAX_LEN {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSecretKey,
                "secret key length must be 1..=128",
            ));
        }
        if value
            .chars()
            .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':')))
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSecretKey,
                "secret key contains unsupported characters",
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SecretKey {
    type Error = MeshError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<SecretKey> for String {
    fn from(value: SecretKey) -> Self {
        value.0
    }
}

pub struct SecretValue(Zeroizing<Vec<u8>>);

impl SecretValue {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(Zeroizing::new(bytes.into()))
    }

    pub fn expose_secret(&self) -> &[u8] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretValue([REDACTED])")
    }
}

#[async_trait]
pub trait SecretStore: Send + Sync {
    async fn get(&self, key: &SecretKey) -> PlatformResult<Option<SecretValue>>;
    async fn set(&self, key: &SecretKey, value: SecretValue) -> PlatformResult<()>;
    /// Returns whether a value existed.
    async fn delete(&self, key: &SecretKey) -> PlatformResult<bool>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemoryStore {
        values: Mutex<HashMap<String, Vec<u8>>>,
    }

    #[async_trait]
    impl SecretStore for MemoryStore {
        async fn get(&self, key: &SecretKey) -> PlatformResult<Option<SecretValue>> {
            Ok(self
                .values
                .lock()
                .unwrap()
                .get(key.as_str())
                .map(|bytes| SecretValue::new(bytes.clone())))
        }

        async fn set(&self, key: &SecretKey, value: SecretValue) -> PlatformResult<()> {
            self.values
                .lock()
                .unwrap()
                .insert(key.as_str().to_owned(), value.expose_secret().to_vec());
            Ok(())
        }

        async fn delete(&self, key: &SecretKey) -> PlatformResult<bool> {
            Ok(self.values.lock().unwrap().remove(key.as_str()).is_some())
        }
    }

    #[test]
    fn secret_values_never_render_in_debug_or_events() {
        let value = SecretValue::new(b"super-secret".to_vec());
        assert_eq!(format!("{value:?}"), "SecretValue([REDACTED])");
        assert!(!format!("{value:?}").contains("super-secret"));
    }

    #[test]
    fn secret_keys_are_validated() {
        assert!(SecretKey::new("device.private-key:v1").is_ok());
        assert!(SecretKey::new("bad key").is_err());
        assert!(SecretKey::new("").is_err());
        assert!(SecretKey::new("x".repeat(SecretKey::MAX_LEN + 1)).is_err());
    }

    #[tokio::test]
    async fn store_round_trip_and_delete() {
        let store = MemoryStore::default();
        let key = SecretKey::new("device.key").unwrap();
        assert!(store.get(&key).await.unwrap().is_none());
        store
            .set(&key, SecretValue::new(b"value".to_vec()))
            .await
            .unwrap();
        assert_eq!(
            store.get(&key).await.unwrap().unwrap().expose_secret(),
            b"value"
        );
        assert!(store.delete(&key).await.unwrap());
        assert!(!store.delete(&key).await.unwrap());
    }
}
