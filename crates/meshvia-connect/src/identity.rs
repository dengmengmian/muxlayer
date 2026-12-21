//! P1 device identity: Ed25519 long-term identity, X25519 Noise static key,
//! a signed binding certificate and a small secure-storage abstraction.
//!
//! The Ed25519 key is the device's stable identity. `DeviceId` is
//! `SHA-256("meshvia-p1-device-id-v1" || ed25519_public)`. A separate X25519
//! static key is used by the Noise session; the Ed25519 key signs a certificate
//! binding that X25519 public key, so a Noise peer can be tied to the stable
//! device identity without reusing the signing key for Diffie-Hellman.

use async_trait::async_trait;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret};
use zeroize::Zeroizing;

use meshvia_types::{ErrorCode, MeshError};

pub const DEVICE_ID_DOMAIN: &[u8] = b"meshvia-p1-device-id-v1";
pub const DEVICE_CERT_DOMAIN: &[u8] = b"meshvia-p1-device-cert-v1";
pub const IDENTITY_STORE_VERSION: u16 = 1;
pub const IDENTITY_SERVICE: &str = "com.meshvia.p1.identity";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DeviceId([u8; 32]);

impl DeviceId {
    pub fn from_public(identity_public: &[u8; 32]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(DEVICE_ID_DOMAIN);
        hasher.update(identity_public);
        Self(hasher.finalize().into())
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn fingerprint(&self) -> String {
        let hex = self.to_hex();
        hex[..16].to_owned()
    }

    pub fn parse(value: &str) -> Result<Self, MeshError> {
        let bytes = hex::decode(value.trim()).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidDeviceId, "device id is not valid hex")
        })?;
        let bytes: [u8; 32] = bytes.try_into().map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidDeviceId, "device id must be 32 bytes")
        })?;
        Ok(Self(bytes))
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "mv1:{}", self.to_hex())
    }
}

impl TryFrom<String> for DeviceId {
    type Error = MeshError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value.strip_prefix("mv1:").unwrap_or(&value))
    }
}

impl From<DeviceId> for String {
    fn from(value: DeviceId) -> Self {
        value.to_hex()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_key32(value: &str, field: &str) -> Result<[u8; 32], MeshError> {
    let bytes = hex::decode(value.trim()).map_err(|_| {
        MeshError::with_context(
            ErrorCode::InvalidDeviceId,
            format!("{field} is not valid hex"),
        )
    })?;
    bytes.try_into().map_err(|_| {
        MeshError::with_context(
            ErrorCode::InvalidDeviceId,
            format!("{field} must be 32 bytes"),
        )
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceCertificate {
    pub version: u16,
    pub device_id: DeviceId,
    pub identity_public: String,
    pub noise_public: String,
    pub issued_at_ms: u64,
    pub signature: String,
}

impl DeviceCertificate {
    fn signing_bytes(
        version: u16,
        device_id: &DeviceId,
        identity_public: &[u8; 32],
        noise_public: &[u8; 32],
        issued_at_ms: u64,
    ) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(DEVICE_CERT_DOMAIN.len() + 2 + 32 + 32 + 32 + 8);
        bytes.extend_from_slice(DEVICE_CERT_DOMAIN);
        bytes.extend_from_slice(&version.to_be_bytes());
        bytes.extend_from_slice(device_id.as_bytes());
        bytes.extend_from_slice(identity_public);
        bytes.extend_from_slice(noise_public);
        bytes.extend_from_slice(&issued_at_ms.to_be_bytes());
        bytes
    }

    pub fn verify(&self) -> Result<(), MeshError> {
        if self.version != 1 {
            return Err(MeshError::with_context(
                ErrorCode::ProtocolVersionMismatch,
                format!("unsupported device certificate version {}", self.version),
            ));
        }
        let identity_public = parse_key32(&self.identity_public, "identity public key")?;
        let noise_public = parse_key32(&self.noise_public, "noise public key")?;
        let expected_device = DeviceId::from_public(&identity_public);
        if expected_device != self.device_id {
            return Err(MeshError::with_context(
                ErrorCode::InvalidDeviceId,
                "device certificate id does not match its identity key",
            ));
        }
        let signature_bytes = hex::decode(&self.signature).map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidSignature,
                "certificate signature is not hex",
            )
        })?;
        let signature_bytes: [u8; 64] = signature_bytes.try_into().map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidSignature, "certificate signature length")
        })?;
        let signature = Signature::from_bytes(&signature_bytes);
        let verifying_key = VerifyingKey::from_bytes(&identity_public).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidSignature, "invalid identity public key")
        })?;
        let message = Self::signing_bytes(
            self.version,
            &self.device_id,
            &identity_public,
            &noise_public,
            self.issued_at_ms,
        );
        verifying_key
            .verify_strict(&message, &signature)
            .map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidSignature,
                    "device certificate signature verification failed",
                )
            })
    }

    pub fn noise_public_bytes(&self) -> Result<[u8; 32], MeshError> {
        parse_key32(&self.noise_public, "noise public key")
    }

    pub fn identity_public_bytes(&self) -> Result<[u8; 32], MeshError> {
        parse_key32(&self.identity_public, "identity public key")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceRecord {
    pub device_id: DeviceId,
    pub identity_public: String,
    pub noise_public: String,
    pub certificate: DeviceCertificate,
    pub display_name: String,
    pub added_at_ms: u64,
}

impl DeviceRecord {
    pub fn verify(&self) -> Result<(), MeshError> {
        self.certificate.verify()?;
        if self.certificate.device_id != self.device_id
            || self.certificate.identity_public != self.identity_public
            || self.certificate.noise_public != self.noise_public
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidDeviceId,
                "device record fields do not match its certificate",
            ));
        }
        Ok(())
    }

    pub fn noise_public_bytes(&self) -> Result<[u8; 32], MeshError> {
        parse_key32(&self.noise_public, "noise public key")
    }

    pub fn identity_public_bytes(&self) -> Result<[u8; 32], MeshError> {
        parse_key32(&self.identity_public, "identity public key")
    }

    pub fn verify_identity_signature(
        &self,
        message: &[u8],
        signature: &[u8],
    ) -> Result<(), MeshError> {
        let identity_public = self.identity_public_bytes()?;
        let verifying_key = VerifyingKey::from_bytes(&identity_public).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidSignature, "invalid identity public key")
        })?;
        let signature: [u8; 64] = signature.try_into().map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidSignature, "signature length")
        })?;
        verifying_key
            .verify_strict(message, &Signature::from_bytes(&signature))
            .map_err(|_| {
                MeshError::with_context(ErrorCode::InvalidSignature, "device signature invalid")
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IdentitySecret {
    version: u16,
    ed25519_secret: String,
    noise_secret: String,
    created_at_ms: u64,
}

pub struct DeviceIdentity {
    device_id: DeviceId,
    signing: SigningKey,
    noise: StaticSecret,
    noise_public: [u8; 32],
    created_at_ms: u64,
}

impl fmt::Debug for DeviceIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceIdentity")
            .field("device_id", &self.device_id)
            .finish_non_exhaustive()
    }
}

impl DeviceIdentity {
    pub fn generate() -> Self {
        let signing = SigningKey::generate(&mut crate::os_rng());
        let noise = StaticSecret::random();
        Self::from_parts(signing, noise, now_ms())
    }

    fn from_parts(signing: SigningKey, noise: StaticSecret, created_at_ms: u64) -> Self {
        let identity_public = signing.verifying_key().to_bytes();
        let device_id = DeviceId::from_public(&identity_public);
        let noise_public = X25519PublicKey::from(&noise).to_bytes();
        Self {
            device_id,
            signing,
            noise,
            noise_public,
            created_at_ms,
        }
    }

    pub fn device_id(&self) -> DeviceId {
        self.device_id
    }

    pub fn identity_public(&self) -> [u8; 32] {
        self.signing.verifying_key().to_bytes()
    }

    pub fn noise_public(&self) -> [u8; 32] {
        self.noise_public
    }

    pub fn noise_secret_bytes(&self) -> [u8; 32] {
        self.noise.to_bytes()
    }

    pub fn created_at_ms(&self) -> u64 {
        self.created_at_ms
    }

    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.signing.sign(message).to_bytes().to_vec()
    }

    pub fn certificate(&self) -> DeviceCertificate {
        self.certificate_at(self.created_at_ms)
    }

    /// Re-sign the same long-term identity and Noise key with a newer
    /// certificate timestamp. The controller accepts a display-name update
    /// only when the certificate is strictly newer than the stored one; this
    /// is what lets a rename propagate without changing the device identity.
    pub fn certificate_at(&self, issued_at_ms: u64) -> DeviceCertificate {
        let identity_public = self.identity_public();
        let noise_public = self.noise_public;
        let version = 1u16;
        let message = DeviceCertificate::signing_bytes(
            version,
            &self.device_id,
            &identity_public,
            &noise_public,
            issued_at_ms,
        );
        let signature = self.signing.sign(&message).to_bytes();
        DeviceCertificate {
            version,
            device_id: self.device_id,
            identity_public: hex::encode(identity_public),
            noise_public: hex::encode(noise_public),
            issued_at_ms,
            signature: hex::encode(signature),
        }
    }

    pub fn record(&self, display_name: impl Into<String>) -> DeviceRecord {
        self.record_at(display_name, self.created_at_ms)
    }

    pub fn record_at(&self, display_name: impl Into<String>, issued_at_ms: u64) -> DeviceRecord {
        let certificate = self.certificate_at(issued_at_ms);
        DeviceRecord {
            device_id: self.device_id,
            identity_public: certificate.identity_public.clone(),
            noise_public: certificate.noise_public.clone(),
            certificate,
            display_name: display_name.into(),
            added_at_ms: now_ms(),
        }
    }

    pub fn to_secret_bytes(&self) -> Result<Zeroizing<Vec<u8>>, MeshError> {
        let secret = IdentitySecret {
            version: IDENTITY_STORE_VERSION,
            ed25519_secret: hex::encode(self.signing.to_bytes()),
            noise_secret: hex::encode(self.noise.to_bytes()),
            created_at_ms: self.created_at_ms,
        };
        let bytes = serde_json::to_vec(&secret).map_err(|error| {
            MeshError::with_context(ErrorCode::IdentityStoreFailed, error.to_string())
        })?;
        Ok(Zeroizing::new(bytes))
    }

    pub fn from_secret_bytes(bytes: &[u8]) -> Result<Self, MeshError> {
        let secret: IdentitySecret = serde_json::from_slice(bytes).map_err(|error| {
            MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("identity secret is not valid JSON: {error}"),
            )
        })?;
        if secret.version != IDENTITY_STORE_VERSION {
            return Err(MeshError::with_context(
                ErrorCode::ProtocolVersionMismatch,
                format!("unsupported identity store version {}", secret.version),
            ));
        }
        let ed = parse_key32(&secret.ed25519_secret, "ed25519 secret")?;
        let noise = parse_key32(&secret.noise_secret, "noise secret")?;
        Ok(Self::from_parts(
            SigningKey::from_bytes(&ed),
            StaticSecret::from(noise),
            secret.created_at_ms,
        ))
    }

    /// Creates a fresh X25519 static key while keeping the same Ed25519 identity
    /// and DeviceId. The new certificate is signed by the identity key.
    pub fn rotate_noise_key(&self) -> Self {
        let noise = StaticSecret::random();
        Self::from_parts(
            self.signing.clone(),
            noise,
            self.created_at_ms.saturating_add(1).max(now_ms()),
        )
    }
}

#[async_trait]
pub trait IdentityStore: Send + Sync {
    async fn load(&self, profile: &str) -> Result<Option<Zeroizing<Vec<u8>>>, MeshError>;
    async fn save(&self, profile: &str, secret: &[u8]) -> Result<(), MeshError>;
    async fn delete(&self, profile: &str) -> Result<(), MeshError>;
}

fn valid_profile(profile: &str) -> Result<(), MeshError> {
    if profile.is_empty()
        || profile.len() > 64
        || !profile
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "identity profile must be 1..=64 ascii alphanumeric, '-' or '_'",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct FileIdentityStore {
    root: PathBuf,
}

impl FileIdentityStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path(&self, profile: &str) -> PathBuf {
        self.root.join(format!("{profile}.identity.json"))
    }

    fn ensure_root(&self) -> Result<(), MeshError> {
        std::fs::create_dir_all(&self.root).map_err(|error| {
            MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("creating {} failed: {error}", self.root.display()),
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }
}

#[async_trait]
impl IdentityStore for FileIdentityStore {
    async fn load(&self, profile: &str) -> Result<Option<Zeroizing<Vec<u8>>>, MeshError> {
        valid_profile(profile)?;
        let path = self.path(profile);
        match tokio::fs::read(&path).await {
            Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("reading {} failed: {error}", path.display()),
            )),
        }
    }

    async fn save(&self, profile: &str, secret: &[u8]) -> Result<(), MeshError> {
        valid_profile(profile)?;
        self.ensure_root()?;
        let path = self.path(profile);
        let temporary = path.with_extension("json.tmp");
        tokio::fs::write(&temporary, secret)
            .await
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::IdentityStoreFailed,
                    format!("writing {} failed: {error}", temporary.display()),
                )
            })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))
                .await
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::IdentityStoreFailed,
                        format!("chmod {} failed: {error}", temporary.display()),
                    )
                })?;
        }
        tokio::fs::rename(&temporary, &path).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("renaming {} failed: {error}", path.display()),
            )
        })
    }

    async fn delete(&self, profile: &str) -> Result<(), MeshError> {
        valid_profile(profile)?;
        let path = self.path(profile);
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("deleting {} failed: {error}", path.display()),
            )),
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone)]
pub struct KeychainIdentityStore {
    service: String,
}

#[cfg(target_os = "macos")]
impl KeychainIdentityStore {
    pub fn new() -> Self {
        Self {
            service: IDENTITY_SERVICE.to_owned(),
        }
    }

    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }
}

#[cfg(target_os = "macos")]
impl Default for KeychainIdentityStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "macos")]
#[async_trait]
impl IdentityStore for KeychainIdentityStore {
    async fn load(&self, profile: &str) -> Result<Option<Zeroizing<Vec<u8>>>, MeshError> {
        valid_profile(profile)?;
        let service = self.service.clone();
        let account = profile.to_owned();
        let result = tokio::task::spawn_blocking(move || {
            security_framework::passwords::get_generic_password(&service, &account)
        })
        .await
        .map_err(|error| {
            MeshError::with_context(ErrorCode::IdentityStoreFailed, error.to_string())
        })?;
        match result {
            Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
            Err(error) if error.code() == -25300 => Ok(None), // errSecItemNotFound
            Err(error) => Err(MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("keychain read failed: {error}"),
            )),
        }
    }

    async fn save(&self, profile: &str, secret: &[u8]) -> Result<(), MeshError> {
        valid_profile(profile)?;
        let service = self.service.clone();
        let account = profile.to_owned();
        let secret = secret.to_vec();
        tokio::task::spawn_blocking(move || {
            security_framework::passwords::set_generic_password(&service, &account, &secret)
        })
        .await
        .map_err(|error| {
            MeshError::with_context(ErrorCode::IdentityStoreFailed, error.to_string())
        })?
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("keychain write failed: {error}"),
            )
        })
    }

    async fn delete(&self, profile: &str) -> Result<(), MeshError> {
        valid_profile(profile)?;
        let service = self.service.clone();
        let account = profile.to_owned();
        let result = tokio::task::spawn_blocking(move || {
            security_framework::passwords::delete_generic_password(&service, &account)
        })
        .await
        .map_err(|error| {
            MeshError::with_context(ErrorCode::IdentityStoreFailed, error.to_string())
        })?;
        match result {
            Ok(()) => Ok(()),
            Err(error) if error.code() == -25300 => Ok(()),
            Err(error) => Err(MeshError::with_context(
                ErrorCode::IdentityStoreFailed,
                format!("keychain delete failed: {error}"),
            )),
        }
    }
}

pub async fn load_or_create_identity(
    store: &dyn IdentityStore,
    profile: &str,
) -> Result<DeviceIdentity, MeshError> {
    if let Some(secret) = store.load(profile).await? {
        return DeviceIdentity::from_secret_bytes(&secret);
    }
    let identity = DeviceIdentity::generate();
    let secret = identity.to_secret_bytes()?;
    store.save(profile, &secret).await?;
    Ok(identity)
}

pub async fn load_identity(
    store: &dyn IdentityStore,
    profile: &str,
) -> Result<Option<DeviceIdentity>, MeshError> {
    match store.load(profile).await? {
        Some(secret) => Ok(Some(DeviceIdentity::from_secret_bytes(&secret)?)),
        None => Ok(None),
    }
}

pub fn state_root_default() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("MeshVia")
            .join("p1");
    }
    PathBuf::from(".meshvia-p1")
}

pub fn ensure_private_dir(path: &Path) -> Result<(), MeshError> {
    std::fs::create_dir_all(path).map_err(|error| {
        MeshError::with_context(
            ErrorCode::IdentityStoreFailed,
            format!("creating {} failed: {error}", path.display()),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_is_stable_and_domain_separated() {
        let identity = DeviceIdentity::generate();
        let public = identity.identity_public();
        assert_eq!(DeviceId::from_public(&public), identity.device_id());
        assert_eq!(
            DeviceId::from_public(&public).to_hex(),
            identity.device_id().to_hex()
        );
        let plain: [u8; 32] = Sha256::digest(public).into();
        assert_ne!(DeviceId::from_public(&public).as_bytes(), &plain);
    }

    #[test]
    fn certificate_binds_identity_and_noise_key() {
        let identity = DeviceIdentity::generate();
        let certificate = identity.certificate();
        certificate.verify().unwrap();
        let record = identity.record("Node A");
        record.verify().unwrap();

        let other = DeviceIdentity::generate();
        let mut forged = certificate.clone();
        forged.noise_public = hex::encode(other.noise_public());
        assert!(forged.verify().is_err());

        let mut forged_id = certificate;
        forged_id.device_id = other.device_id();
        assert!(forged_id.verify().is_err());
    }

    #[test]
    fn reissued_certificate_keeps_identity_and_advances_issue_time() {
        let identity = DeviceIdentity::generate();
        let later = identity.created_at_ms().saturating_add(60_000);
        let record = identity.record_at("Renamed Node", later);
        record.verify().unwrap();
        assert_eq!(record.device_id, identity.device_id());
        assert_eq!(
            record.identity_public,
            hex::encode(identity.identity_public())
        );
        assert_eq!(record.certificate.issued_at_ms, later);
        assert_eq!(record.display_name, "Renamed Node");
    }

    #[test]
    fn identity_secret_round_trip_and_rotation() {
        let identity = DeviceIdentity::generate();
        let bytes = identity.to_secret_bytes().unwrap();
        let restored = DeviceIdentity::from_secret_bytes(&bytes).unwrap();
        assert_eq!(restored.device_id(), identity.device_id());
        assert_eq!(restored.noise_public(), identity.noise_public());
        assert!(!format!("{identity:?}").contains(&hex::encode(identity.identity_public())));

        let rotated = identity.rotate_noise_key();
        assert_eq!(rotated.device_id(), identity.device_id());
        assert_ne!(rotated.noise_public(), identity.noise_public());
        rotated.certificate().verify().unwrap();
    }

    #[test]
    fn record_signature_verification_rejects_wrong_key() {
        let identity = DeviceIdentity::generate();
        let record = identity.record("Node A");
        let message = b"meshvia-p1-test";
        let signature = identity.sign(message);
        record
            .verify_identity_signature(message, &signature)
            .unwrap();
        assert!(record
            .verify_identity_signature(b"different", &signature)
            .is_err());
        assert!(record
            .verify_identity_signature(message, &[0u8; 64])
            .is_err());
    }

    #[tokio::test]
    async fn file_store_round_trip_is_private() {
        let root =
            std::env::temp_dir().join(format!("meshvia-p1-identity-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = FileIdentityStore::new(&root);
        let identity = load_or_create_identity(&store, "node-a").await.unwrap();
        let again = load_or_create_identity(&store, "node-a").await.unwrap();
        assert_eq!(identity.device_id(), again.device_id());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(root.join("node-a.identity.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        store.delete("node-a").await.unwrap();
        assert!(load_identity(&store, "node-a").await.unwrap().is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
