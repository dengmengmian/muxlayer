//! Separate secret storage for node credentials and subscription URLs.
//!
//! MacOS production uses the Keychain under a dedicated service name; the
//! file store exists for tests and non-macOS development where Keychain is not
//! available. Secrets never appear in the profile JSON, logs or error text.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::error::{NetworkError, NetworkResult};

pub const KEYCHAIN_SERVICE: &str = "com.mengmian.agentgate.network";
pub const MAX_SECRET_REFERENCE: usize = 128;
pub const MAX_SECRET_BYTES: usize = 16 * 1024;

pub trait SecretStore: Send + Sync {
    fn set(&self, reference: &str, secret: &str) -> NetworkResult<()>;
    fn get(&self, reference: &str) -> NetworkResult<String>;
    fn delete(&self, reference: &str) -> NetworkResult<()>;
}

pub fn valid_secret_reference(reference: &str) -> bool {
    !reference.is_empty()
        && reference.len() <= MAX_SECRET_REFERENCE
        && reference.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '/' | '.' | ':')
        })
}

fn validate_secret(reference: &str, secret: &str) -> NetworkResult<()> {
    if !valid_secret_reference(reference) {
        return Err(NetworkError::new(
            "secret_reference_invalid",
            "凭据引用格式无效",
        ));
    }
    if secret.is_empty() {
        return Err(NetworkError::new("secret_empty", "凭据不能为空"));
    }
    if secret.len() > MAX_SECRET_BYTES {
        return Err(NetworkError::new("secret_too_large", "凭据内容过大"));
    }
    if secret.contains('\0') {
        return Err(NetworkError::new("secret_invalid", "凭据包含非法字符"));
    }
    Ok(())
}

/// In-memory store for unit tests only. It is never selected by the
/// production service.
#[derive(Default)]
pub struct MemorySecretStore {
    entries: Mutex<std::collections::BTreeMap<String, String>>,
}

impl SecretStore for MemorySecretStore {
    fn set(&self, reference: &str, secret: &str) -> NetworkResult<()> {
        validate_secret(reference, secret)?;
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(reference.to_owned(), secret.to_owned());
        Ok(())
    }

    fn get(&self, reference: &str) -> NetworkResult<String> {
        if !valid_secret_reference(reference) {
            return Err(NetworkError::new(
                "secret_reference_invalid",
                "凭据引用格式无效",
            ));
        }
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(reference)
            .cloned()
            .ok_or_else(|| NetworkError::new("secret_not_found", "凭据不存在"))
    }

    fn delete(&self, reference: &str) -> NetworkResult<()> {
        if !valid_secret_reference(reference) {
            return Err(NetworkError::new(
                "secret_reference_invalid",
                "凭据引用格式无效",
            ));
        }
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(reference);
        Ok(())
    }
}

/// File-backed secret store (0600 files, hashed file names). Used on platforms
/// without Keychain integration and in tests.
pub struct FileSecretStore {
    dir: PathBuf,
}

impl FileSecretStore {
    pub fn open(dir: impl Into<PathBuf>) -> NetworkResult<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(Self { dir })
    }

    fn path(&self, reference: &str) -> PathBuf {
        let digest = Sha256::digest(reference.as_bytes());
        self.dir.join(format!("{}.secret", hex::encode(digest)))
    }
}

impl SecretStore for FileSecretStore {
    fn set(&self, reference: &str, secret: &str) -> NetworkResult<()> {
        validate_secret(reference, secret)?;
        let path = self.path(reference);
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, secret.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&temporary, &path)?;
        Ok(())
    }

    fn get(&self, reference: &str) -> NetworkResult<String> {
        if !valid_secret_reference(reference) {
            return Err(NetworkError::new(
                "secret_reference_invalid",
                "凭据引用格式无效",
            ));
        }
        let path = self.path(reference);
        let bytes = std::fs::read(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                NetworkError::new("secret_not_found", "凭据不存在")
            } else {
                NetworkError::with_detail("secret_read_failed", "读取凭据失败", error.to_string())
            }
        })?;
        String::from_utf8(bytes).map_err(|_| NetworkError::new("secret_invalid", "凭据不是 UTF-8"))
    }

    fn delete(&self, reference: &str) -> NetworkResult<()> {
        if !valid_secret_reference(reference) {
            return Err(NetworkError::new(
                "secret_reference_invalid",
                "凭据引用格式无效",
            ));
        }
        match std::fs::remove_file(self.path(reference)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(NetworkError::with_detail(
                "secret_delete_failed",
                "删除凭据失败",
                error.to_string(),
            )),
        }
    }
}

/// macOS Keychain secret store.
#[cfg(target_os = "macos")]
pub struct KeychainSecretStore {
    service: String,
}

#[cfg(target_os = "macos")]
impl Default for KeychainSecretStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "macos")]
impl KeychainSecretStore {
    pub fn new() -> Self {
        Self {
            service: KEYCHAIN_SERVICE.to_owned(),
        }
    }

    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }
}

#[cfg(target_os = "macos")]
impl SecretStore for KeychainSecretStore {
    fn set(&self, reference: &str, secret: &str) -> NetworkResult<()> {
        validate_secret(reference, secret)?;
        security_framework::passwords::set_generic_password(
            &self.service,
            reference,
            secret.as_bytes(),
        )
        .map_err(|error| {
            NetworkError::with_detail(
                "secret_store_failed",
                "写入系统凭据存储失败",
                format!("keychain error {}", error.code()),
            )
        })
    }

    fn get(&self, reference: &str) -> NetworkResult<String> {
        if !valid_secret_reference(reference) {
            return Err(NetworkError::new(
                "secret_reference_invalid",
                "凭据引用格式无效",
            ));
        }
        match security_framework::passwords::get_generic_password(&self.service, reference) {
            Ok(bytes) => String::from_utf8(bytes)
                .map_err(|_| NetworkError::new("secret_invalid", "凭据不是 UTF-8")),
            Err(error) if error.code() == -25300 => {
                Err(NetworkError::new("secret_not_found", "凭据不存在"))
            }
            Err(error) => Err(NetworkError::with_detail(
                "secret_store_failed",
                "读取系统凭据存储失败",
                format!("keychain error {}", error.code()),
            )),
        }
    }

    fn delete(&self, reference: &str) -> NetworkResult<()> {
        if !valid_secret_reference(reference) {
            return Err(NetworkError::new(
                "secret_reference_invalid",
                "凭据引用格式无效",
            ));
        }
        match security_framework::passwords::delete_generic_password(&self.service, reference) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == -25300 => Ok(()),
            Err(error) => Err(NetworkError::with_detail(
                "secret_store_failed",
                "删除系统凭据存储失败",
                format!("keychain error {}", error.code()),
            )),
        }
    }
}

/// Open the production secret store for the current platform.
///
/// `MUXLAYER_SECRET_STORE=file` stores secrets in the state directory with
/// 0600 permissions instead of the macOS Keychain, and
/// `MUXLAYER_KEYCHAIN_SERVICE` selects a separate Keychain service. Both are
/// opt-in hooks for isolated test candidates so they never write into a user's
/// production Keychain entries; normal launches keep the Keychain default.
pub fn open_default_secret_store(
    state_dir: &Path,
) -> NetworkResult<std::sync::Arc<dyn SecretStore>> {
    if std::env::var("MUXLAYER_SECRET_STORE")
        .map(|value| value.eq_ignore_ascii_case("file"))
        .unwrap_or(false)
    {
        return Ok(std::sync::Arc::new(FileSecretStore::open(
            state_dir.join("secrets"),
        )?));
    }
    #[cfg(target_os = "macos")]
    {
        let build_service = option_env!("MUXLAYER_KEYCHAIN_SERVICE_ID")
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(KEYCHAIN_SERVICE);
        let service = std::env::var("MUXLAYER_KEYCHAIN_SERVICE")
            .ok()
            .filter(|value| {
                !value.trim().is_empty()
                    && value.len() <= 128
                    && value.chars().all(|character| {
                        character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
                    })
            })
            .unwrap_or_else(|| build_service.to_owned());
        let _ = state_dir;
        Ok(std::sync::Arc::new(KeychainSecretStore::with_service(
            service,
        )))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(std::sync::Arc::new(FileSecretStore::open(
            state_dir.join("secrets"),
        )?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trips_and_never_leaks_reference_in_errors() {
        let store = MemorySecretStore::default();
        store.set("node/node_a", "secret-value").unwrap();
        assert_eq!(store.get("node/node_a").unwrap(), "secret-value");
        store.delete("node/node_a").unwrap();
        let error = store.get("node/node_a").unwrap_err();
        assert_eq!(error.code, "secret_not_found");
        assert!(!error.to_string().contains("secret-value"));
    }

    #[test]
    fn invalid_references_and_empty_secrets_are_rejected() {
        let store = MemorySecretStore::default();
        assert_eq!(
            store.set("bad ref", "x").unwrap_err().code,
            "secret_reference_invalid"
        );
        assert_eq!(store.set("node/a", "").unwrap_err().code, "secret_empty");
        assert_eq!(
            store.set("node/a", "x\0y").unwrap_err().code,
            "secret_invalid"
        );
    }

    /// Opt-in real Keychain check (not part of the default test gate because
    /// it writes and deletes one temporary login-keychain item).
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "writes one temporary item to the real login Keychain"]
    fn macos_keychain_round_trips_and_deletes_its_own_item() {
        let service = format!("com.mengmian.agentgate.test.{}", std::process::id());
        let reference = "test/keychain-roundtrip";
        let store = KeychainSecretStore::with_service(&service);
        store.set(reference, "keychain-test-secret").unwrap();
        assert_eq!(store.get(reference).unwrap(), "keychain-test-secret");
        store.set(reference, "keychain-test-secret-v2").unwrap();
        assert_eq!(store.get(reference).unwrap(), "keychain-test-secret-v2");
        store.delete(reference).unwrap();
        assert_eq!(store.get(reference).unwrap_err().code, "secret_not_found");
    }

    #[test]
    fn file_store_hashes_names_and_restricts_permissions() {
        let root =
            std::env::temp_dir().join(format!("muxlayer-secret-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = FileSecretStore::open(&root).unwrap();
        store.set("node/node_a", "top-secret").unwrap();
        let entries: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].contains("node_a"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(root.join(&entries[0]))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert_eq!(store.get("node/node_a").unwrap(), "top-secret");
        store.delete("node/node_a").unwrap();
        store.delete("node/node_a").unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
