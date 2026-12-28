//! Platform storage for gateway secrets and the desktop-side gateway view.
//!
//! The registry and the Tauri layer only ever see a `secret_reference`. The
//! password is read from the macOS Keychain on demand. The explicit file store
//! exists only for the documented development switch and non-macOS hosts; a
//! Keychain failure is surfaced and never downgraded silently.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use meshvia_gateway::proxy::ProxyTarget;
use meshvia_gateway::runtime::{SecretResolver, DEFAULT_PROBE_TARGET};
use meshvia_types::{ErrorCode, MeshError};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "com.meshvia.app.gateway";
const MAX_REFERENCE: usize = 256;

#[derive(Debug, Clone)]
pub struct GatewaySecrets {
    backend: Backend,
}

#[derive(Debug, Clone)]
enum Backend {
    #[cfg(target_os = "macos")]
    Keychain,
    File {
        directory: PathBuf,
    },
}

impl GatewaySecrets {
    pub fn open(state_dir: &Path, allow_file_store: bool) -> Result<Arc<Self>, MeshError> {
        #[cfg(target_os = "macos")]
        if !allow_file_store {
            return Ok(Arc::new(Self {
                backend: Backend::Keychain,
            }));
        }
        #[cfg(not(target_os = "macos"))]
        let _ = allow_file_store;
        let directory = state_dir.join("gateway-secrets");
        std::fs::create_dir_all(&directory).map_err(|error| {
            MeshError::with_context(
                ErrorCode::SecretStoreFailed,
                format!("creating {} failed: {error}", directory.display()),
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700));
        }
        Ok(Arc::new(Self {
            backend: Backend::File { directory },
        }))
    }

    /// Store or replace one secret. The caller must not pass a password in a
    /// reference, log line or configuration file.
    pub async fn set(&self, reference: &str, secret: &str) -> Result<(), MeshError> {
        valid_reference(reference)?;
        if secret.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::SecretStoreFailed,
                "gateway secret must not be empty",
            ));
        }
        match &self.backend {
            #[cfg(target_os = "macos")]
            Backend::Keychain => {
                let service = KEYCHAIN_SERVICE.to_owned();
                let account = reference.to_owned();
                let secret = secret.as_bytes().to_vec();
                tokio::task::spawn_blocking(move || {
                    security_framework::passwords::set_generic_password(&service, &account, &secret)
                })
                .await
                .map_err(|error| {
                    MeshError::with_context(ErrorCode::SecretStoreFailed, error.to_string())
                })?
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::SecretStoreFailed,
                        format!("keychain write failed: {error}"),
                    )
                })
            }
            Backend::File { directory } => {
                let path = secret_path(directory, reference);
                let bytes = secret.as_bytes().to_vec();
                tokio::task::spawn_blocking(move || write_secret_file(&path, &bytes))
                    .await
                    .map_err(|error| {
                        MeshError::with_context(ErrorCode::SecretStoreFailed, error.to_string())
                    })?
            }
        }
    }

    pub async fn delete(&self, reference: &str) -> Result<(), MeshError> {
        valid_reference(reference)?;
        match &self.backend {
            #[cfg(target_os = "macos")]
            Backend::Keychain => {
                let service = KEYCHAIN_SERVICE.to_owned();
                let account = reference.to_owned();
                let result = tokio::task::spawn_blocking(move || {
                    security_framework::passwords::delete_generic_password(&service, &account)
                })
                .await
                .map_err(|error| {
                    MeshError::with_context(ErrorCode::SecretStoreFailed, error.to_string())
                })?;
                match result {
                    Ok(()) => Ok(()),
                    Err(error) if error.code() == -25300 => Ok(()),
                    Err(error) => Err(MeshError::with_context(
                        ErrorCode::SecretStoreFailed,
                        format!("keychain delete failed: {error}"),
                    )),
                }
            }
            Backend::File { directory } => {
                let path = secret_path(directory, reference);
                tokio::task::spawn_blocking(move || match std::fs::remove_file(&path) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(MeshError::with_context(
                        ErrorCode::SecretStoreFailed,
                        format!("deleting a gateway secret failed: {error}"),
                    )),
                })
                .await
                .map_err(|error| {
                    MeshError::with_context(ErrorCode::SecretStoreFailed, error.to_string())
                })?
            }
        }
    }
}

#[async_trait]
impl SecretResolver for GatewaySecrets {
    async fn resolve(&self, reference: &str) -> Result<Zeroizing<String>, MeshError> {
        valid_reference(reference)?;
        match &self.backend {
            #[cfg(target_os = "macos")]
            Backend::Keychain => {
                let service = KEYCHAIN_SERVICE.to_owned();
                let account = reference.to_owned();
                let result = tokio::task::spawn_blocking(move || {
                    security_framework::passwords::get_generic_password(&service, &account)
                })
                .await
                .map_err(|error| {
                    MeshError::with_context(ErrorCode::SecretStoreFailed, error.to_string())
                })?;
                match result {
                    Ok(bytes) => String::from_utf8(bytes).map(Zeroizing::new).map_err(|_| {
                        MeshError::with_context(
                            ErrorCode::SecretStoreFailed,
                            "gateway secret is not UTF-8",
                        )
                    }),
                    Err(error) => Err(MeshError::with_context(
                        ErrorCode::SecretStoreFailed,
                        format!("keychain read failed: {error}"),
                    )),
                }
            }
            Backend::File { directory } => {
                let path = secret_path(directory, reference);
                tokio::task::spawn_blocking(move || read_secret_file(&path))
                    .await
                    .map_err(|error| {
                        MeshError::with_context(ErrorCode::SecretStoreFailed, error.to_string())
                    })?
            }
        }
    }
}

pub fn default_probe_target() -> ProxyTarget {
    let (host, port) = DEFAULT_PROBE_TARGET
        .rsplit_once(':')
        .expect("the built-in probe target includes a port");
    ProxyTarget::new(
        host,
        port.parse().expect("the built-in probe port is numeric"),
    )
    .expect("the built-in probe target is valid")
}

fn valid_reference(reference: &str) -> Result<(), MeshError> {
    if reference.is_empty()
        || reference.len() > MAX_REFERENCE
        || reference.chars().any(char::is_control)
        || reference.chars().any(char::is_whitespace)
    {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "gateway secret reference is invalid",
        ));
    }
    Ok(())
}

fn secret_path(directory: &Path, reference: &str) -> PathBuf {
    let digest = Sha256::digest(reference.as_bytes());
    directory.join(format!("{}.secret", hex::encode(digest)))
}

fn write_secret_file(path: &Path, secret: &[u8]) -> Result<(), MeshError> {
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, secret).map_err(|error| {
        MeshError::with_context(
            ErrorCode::SecretStoreFailed,
            format!("writing a gateway secret failed: {error}"),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600)).map_err(
            |error| {
                MeshError::with_context(
                    ErrorCode::SecretStoreFailed,
                    format!("protecting a gateway secret failed: {error}"),
                )
            },
        )?;
    }
    std::fs::rename(&temporary, path).map_err(|error| {
        MeshError::with_context(
            ErrorCode::SecretStoreFailed,
            format!("replacing a gateway secret failed: {error}"),
        )
    })
}

fn read_secret_file(path: &Path) -> Result<Zeroizing<String>, MeshError> {
    let bytes = std::fs::read(path).map_err(|error| {
        MeshError::with_context(
            ErrorCode::SecretStoreFailed,
            format!("reading a gateway secret failed: {error}"),
        )
    })?;
    String::from_utf8(bytes).map(Zeroizing::new).map_err(|_| {
        MeshError::with_context(ErrorCode::SecretStoreFailed, "gateway secret is not UTF-8")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "meshvia-gateway-secret-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[tokio::test]
    async fn file_store_round_trips_and_deletes_without_leaking_the_reference() {
        let dir = temp_dir("roundtrip");
        let store = GatewaySecrets::open(&dir, true).unwrap();
        store.set("gateway/ob_test", "test-password").await.unwrap();
        let secret = store.resolve("gateway/ob_test").await.unwrap();
        assert_eq!(&*secret, "test-password");
        let entries: Vec<_> = std::fs::read_dir(dir.join("gateway-secrets"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].to_string_lossy().contains("ob_test"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join("gateway-secrets").join(&entries[0]);
            let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        store.delete("gateway/ob_test").await.unwrap();
        assert!(store.resolve("gateway/ob_test").await.is_err());
        store.delete("gateway/ob_test").await.unwrap();
    }

    #[tokio::test]
    async fn missing_secret_is_an_error_not_an_empty_password() {
        let dir = temp_dir("missing");
        let store = GatewaySecrets::open(&dir, true).unwrap();
        let error = store.resolve("gateway/missing").await.unwrap_err();
        assert_eq!(error.code, ErrorCode::SecretStoreFailed);
    }
}
