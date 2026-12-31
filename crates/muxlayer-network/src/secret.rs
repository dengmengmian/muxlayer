//! Separate secret storage for node credentials and subscription URLs.
//!
//! MacOS production uses the Keychain under a dedicated service name; the
//! file store exists for tests and non-macOS development where Keychain is not
//! available. Secrets never appear in the profile JSON, logs or error text.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::error::{NetworkError, NetworkResult};

pub const KEYCHAIN_SERVICE: &str = "com.mengmian.agentgate.network";
pub const MASTER_KEY_ACCOUNT: &str = "master-key/v1";
pub const MASTER_KEY_BYTES: usize = 32;
pub const MAX_SECRET_REFERENCE: usize = 128;
pub const MAX_SECRET_BYTES: usize = 16 * 1024;

pub trait MasterKeyProvider: Send + Sync {
    fn may_prompt(&self) -> bool {
        false
    }
    /// Read the existing master key. `Ok(None)` means it has not been created.
    fn read_master_key(&self) -> NetworkResult<Option<Zeroizing<Vec<u8>>>>;
    /// Atomically add the key only if no key exists yet. Returns `true` when
    /// this call created it and `false` when another caller/process won.
    fn create_master_key_atomic(&self, key: &[u8; MASTER_KEY_BYTES]) -> NetworkResult<bool>;
}

/// Legacy per-reference Keychain lookup. Implementations must never show UI:
/// `Ok(None)` = absent, `Ok(Some(value))` = readable now, `Err` = present or
/// unknown but unavailable without user re-authentication/reimport.
pub trait LegacySecretProvider: Send + Sync {
    fn read_legacy_noninteractive(&self, reference: &str) -> NetworkResult<Option<String>>;
}

pub trait SecretStore: Send + Sync {
    fn may_prompt(&self) -> bool {
        false
    }
    /// Marks the start of a user-initiated operation. A store that caches an
    /// authorization denial may retry once here, while still sharing one
    /// attempt across every lookup inside that operation.
    fn begin_active_operation(&self) {}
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
    fn may_prompt(&self) -> bool {
        true
    }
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

/// Locally authenticated-encrypted store; the only Keychain item is the
/// random master key. Legacy per-reference Keychain items are migrated lazily
/// without interactive prompts.
pub struct EncryptedSecretStore {
    dir: PathBuf,
    keys: Arc<dyn MasterKeyProvider>,
    legacy: Option<Arc<dyn LegacySecretProvider>>,
    key_state: Mutex<KeyState>,
    write_lock: Mutex<()>,
}

enum KeyState {
    Unloaded,
    Ready(Zeroizing<[u8; MASTER_KEY_BYTES]>),
    Failed(NetworkError),
}

const BLOB_MAGIC: &[u8; 4] = b"MLS1";
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
const MAX_BLOB_BYTES: usize = 4 + NONCE_BYTES + MAX_SECRET_BYTES + TAG_BYTES;
const LEGACY_REIMPORT_MESSAGE: &str =
    "旧版系统钥匙串中的凭据无法在非交互模式下读取，请使用原订阅重新导入该凭据";

fn cached_lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn parse_master_key(bytes: Zeroizing<Vec<u8>>) -> NetworkResult<Zeroizing<[u8; MASTER_KEY_BYTES]>> {
    if bytes.len() != MASTER_KEY_BYTES {
        return Err(NetworkError::new(
            "secret_key_corrupt",
            "系统钥匙串中的主密钥已损坏",
        ));
    }
    let mut key = [0u8; MASTER_KEY_BYTES];
    key.copy_from_slice(&bytes);
    Ok(Zeroizing::new(key))
}

fn random_nonce() -> NetworkResult<[u8; NONCE_BYTES]> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut nonce = [0u8; NONCE_BYTES];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| NetworkError::new("secret_key_unavailable", "无法生成安全随机数"))?;
    Ok(nonce)
}

fn encrypt_secret(
    key: &Zeroizing<[u8; MASTER_KEY_BYTES]>,
    reference: &str,
    secret: &str,
) -> NetworkResult<Vec<u8>> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
    let unbound = UnboundKey::new(&AES_256_GCM, &key[..])
        .map_err(|_| NetworkError::new("secret_decrypt_failed", "凭据加密初始化失败"))?;
    let sealing_key = LessSafeKey::new(unbound);
    let nonce_bytes = random_nonce()?;
    let mut ciphertext = secret.as_bytes().to_vec();
    let tag = sealing_key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(reference.as_bytes()),
            &mut ciphertext,
        )
        .map_err(|_| NetworkError::new("secret_decrypt_failed", "凭据加密失败"))?;
    let mut blob = Vec::with_capacity(4 + NONCE_BYTES + ciphertext.len() + TAG_BYTES);
    blob.extend_from_slice(BLOB_MAGIC);
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&ciphertext);
    blob.extend_from_slice(tag.as_ref());
    Ok(blob)
}

fn decrypt_secret(
    key: &Zeroizing<[u8; MASTER_KEY_BYTES]>,
    reference: &str,
    blob: &[u8],
) -> NetworkResult<String> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
    if blob.len() < 4 + NONCE_BYTES + TAG_BYTES || &blob[..4] != BLOB_MAGIC {
        return Err(NetworkError::new("secret_invalid", "凭据密文格式无效"));
    }
    let mut nonce_bytes = [0u8; NONCE_BYTES];
    nonce_bytes.copy_from_slice(&blob[4..4 + NONCE_BYTES]);
    let mut in_out = blob[4 + NONCE_BYTES..].to_vec();
    let unbound = UnboundKey::new(&AES_256_GCM, &key[..])
        .map_err(|_| NetworkError::new("secret_decrypt_failed", "凭据解密初始化失败"))?;
    let opening_key = LessSafeKey::new(unbound);
    let plaintext = opening_key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(reference.as_bytes()),
            &mut in_out,
        )
        .map_err(|_| NetworkError::new("secret_invalid", "凭据密文校验失败"))?;
    if plaintext.is_empty() || plaintext.len() > MAX_SECRET_BYTES {
        return Err(NetworkError::new("secret_invalid", "解密后的凭据长度无效"));
    }
    String::from_utf8(plaintext.to_vec())
        .map_err(|_| NetworkError::new("secret_invalid", "凭据不是 UTF-8"))
}

static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn write_atomic(dir: &Path, path: &Path, bytes: &[u8]) -> NetworkResult<()> {
    use std::io::Write as _;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| NetworkError::new("secret_store_failed", "凭据文件路径无效"))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let temp_path = dir.join(format!(
        ".{file_name}.{}.{}.{}.tmp",
        std::process::id(),
        nanos,
        counter
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp_path).map_err(|error| {
        NetworkError::with_detail(
            "secret_write_failed",
            "创建凭据临时文件失败",
            error.to_string(),
        )
    })?;
    let write_result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&temp_path);
        return Err(NetworkError::with_detail(
            "secret_write_failed",
            "写入凭据失败",
            error.to_string(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) =
            std::fs::set_permissions(&temp_path, std::fs::Permissions::from_mode(0o600))
        {
            let _ = std::fs::remove_file(&temp_path);
            return Err(NetworkError::with_detail(
                "secret_write_failed",
                "设置凭据权限失败",
                error.to_string(),
            ));
        }
    }
    if let Err(error) = std::fs::rename(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(NetworkError::with_detail(
            "secret_write_failed",
            "保存凭据失败",
            error.to_string(),
        ));
    }
    Ok(())
}

impl EncryptedSecretStore {
    pub fn open(
        dir: impl Into<PathBuf>,
        keys: Arc<dyn MasterKeyProvider>,
        legacy: Option<Arc<dyn LegacySecretProvider>>,
    ) -> NetworkResult<Self> {
        let dir = dir.into();
        let reject_symlink = |metadata: &std::fs::Metadata| {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                Err(NetworkError::new(
                    "secret_store_failed",
                    "凭据存储目录不能是符号链接",
                ))
            } else {
                Ok(())
            }
        };
        match std::fs::symlink_metadata(&dir) {
            Ok(metadata) => reject_symlink(&metadata)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(NetworkError::with_detail(
                    "secret_read_failed",
                    "读取凭据目录状态失败",
                    error.to_string(),
                ))
            }
        }
        std::fs::create_dir_all(&dir)?;
        let metadata = std::fs::symlink_metadata(&dir).map_err(|error| {
            NetworkError::with_detail(
                "secret_read_failed",
                "读取凭据目录状态失败",
                error.to_string(),
            )
        })?;
        reject_symlink(&metadata)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self {
            dir,
            keys,
            legacy,
            key_state: Mutex::new(KeyState::Unloaded),
            write_lock: Mutex::new(()),
        })
    }

    fn secret_path(&self, reference: &str) -> PathBuf {
        let digest = Sha256::digest(reference.as_bytes());
        self.dir.join(format!("{}.secret", hex::encode(digest)))
    }

    fn tombstone_path(&self, reference: &str) -> PathBuf {
        let digest = Sha256::digest(reference.as_bytes());
        self.dir.join(format!("{}.deleted", hex::encode(digest)))
    }

    fn read_encrypted_file(&self, path: &Path) -> NetworkResult<Option<Vec<u8>>> {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) => {
                if !metadata.is_file() {
                    return Err(NetworkError::new(
                        "secret_invalid",
                        "凭据存储路径不是普通文件",
                    ));
                }
                if metadata.len() > MAX_BLOB_BYTES as u64 {
                    return Err(NetworkError::new("secret_invalid", "凭据密文过大"));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(NetworkError::with_detail(
                    "secret_read_failed",
                    "读取凭据失败",
                    error.to_string(),
                ))
            }
        }
        match std::fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(NetworkError::with_detail(
                "secret_read_failed",
                "读取凭据失败",
                error.to_string(),
            )),
        }
    }

    fn acquire_key(&self, allow_create: bool) -> NetworkResult<Zeroizing<[u8; MASTER_KEY_BYTES]>> {
        let mut state = cached_lock(&self.key_state);
        match &*state {
            KeyState::Ready(key) => return Ok(key.clone()),
            KeyState::Failed(error) => return Err(error.clone()),
            KeyState::Unloaded => {}
        }
        match self.load_or_create_key(allow_create) {
            Ok(key) => {
                *state = KeyState::Ready(Zeroizing::new(*key));
                Ok(key)
            }
            Err(error) => {
                *state = KeyState::Failed(error.clone());
                Err(error)
            }
        }
    }

    fn has_existing_ciphertext(&self) -> NetworkResult<bool> {
        let entries = std::fs::read_dir(&self.dir).map_err(|error| {
            NetworkError::with_detail("secret_read_failed", "读取凭据目录失败", error.to_string())
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                NetworkError::with_detail(
                    "secret_read_failed",
                    "读取凭据目录失败",
                    error.to_string(),
                )
            })?;
            if entry
                .path()
                .extension()
                .and_then(|extension| extension.to_str())
                == Some("secret")
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn load_or_create_key(
        &self,
        allow_create: bool,
    ) -> NetworkResult<Zeroizing<[u8; MASTER_KEY_BYTES]>> {
        if let Some(bytes) = self.keys.read_master_key()? {
            return parse_master_key(bytes);
        }
        if !allow_create || self.has_existing_ciphertext()? {
            return Err(NetworkError::new(
                "secret_key_missing",
                "系统钥匙串中的主密钥丢失，无法读取或覆盖已有密文（请恢复原主密钥）",
            ));
        }
        use ring::rand::{SecureRandom, SystemRandom};
        let mut key = [0u8; MASTER_KEY_BYTES];
        SystemRandom::new()
            .fill(&mut key)
            .map_err(|_| NetworkError::new("secret_key_unavailable", "无法生成安全随机主密钥"))?;
        if self.keys.create_master_key_atomic(&key)? {
            return Ok(Zeroizing::new(key));
        }
        // Another process created the key first; use its key, never overwrite.
        match self.keys.read_master_key()? {
            Some(bytes) => parse_master_key(bytes),
            None => Err(NetworkError::new(
                "secret_key_unavailable",
                "创建系统钥匙串主密钥失败",
            )),
        }
    }

    fn has_tombstone(&self, reference: &str) -> NetworkResult<bool> {
        match std::fs::symlink_metadata(self.tombstone_path(reference)) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(NetworkError::with_detail(
                "secret_read_failed",
                "读取凭据状态失败",
                error.to_string(),
            )),
        }
    }

    fn migrate_legacy(&self, reference: &str) -> NetworkResult<Option<String>> {
        let Some(legacy) = &self.legacy else {
            return Ok(None);
        };
        match legacy.read_legacy_noninteractive(reference) {
            Ok(Some(value)) => {
                if value.is_empty() || value.len() > MAX_SECRET_BYTES || value.contains('\0') {
                    return Err(NetworkError::new("secret_invalid", "旧版凭据内容无效"));
                }
                let key = self.acquire_key(true)?;
                let blob = encrypt_secret(&key, reference, &value)?;
                write_atomic(&self.dir, &self.secret_path(reference), &blob)?;
                let _ = std::fs::remove_file(self.tombstone_path(reference));
                Ok(Some(value))
            }
            Ok(None) => Ok(None),
            Err(error) => Err(NetworkError::with_detail(
                "secret_requires_reimport",
                LEGACY_REIMPORT_MESSAGE,
                error.to_string(),
            )),
        }
    }
}

impl SecretStore for EncryptedSecretStore {
    fn may_prompt(&self) -> bool {
        self.keys.may_prompt()
    }

    fn begin_active_operation(&self) {
        let mut state = match self.key_state.try_lock() {
            Ok(state) => state,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        if matches!(*state, KeyState::Failed(_)) {
            *state = KeyState::Unloaded;
        }
    }

    fn set(&self, reference: &str, secret: &str) -> NetworkResult<()> {
        validate_secret(reference, secret)?;
        let _guard = cached_lock(&self.write_lock);
        let path = self.secret_path(reference);
        let existing = self.read_encrypted_file(&path)?;
        let key = self.acquire_key(existing.is_none())?;
        if let Some(blob) = existing {
            decrypt_secret(&key, reference, &blob)?;
        }
        let blob = encrypt_secret(&key, reference, secret)?;
        write_atomic(&self.dir, &path, &blob)?;
        let _ = std::fs::remove_file(self.tombstone_path(reference));
        Ok(())
    }

    fn get(&self, reference: &str) -> NetworkResult<String> {
        if !valid_secret_reference(reference) {
            return Err(NetworkError::new(
                "secret_reference_invalid",
                "凭据引用格式无效",
            ));
        }
        let path = self.secret_path(reference);
        if let Some(blob) = self.read_encrypted_file(&path)? {
            let key = self.acquire_key(false)?;
            return decrypt_secret(&key, reference, &blob);
        }
        if self.has_tombstone(reference)? {
            return Err(NetworkError::new("secret_not_found", "凭据不存在"));
        }
        let _guard = cached_lock(&self.write_lock);
        // Another thread may have migrated while we waited for the lock.
        if let Some(blob) = self.read_encrypted_file(&path)? {
            let key = self.acquire_key(false)?;
            return decrypt_secret(&key, reference, &blob);
        }
        if self.has_tombstone(reference)? {
            return Err(NetworkError::new("secret_not_found", "凭据不存在"));
        }
        match self.migrate_legacy(reference)? {
            Some(value) => Ok(value),
            None => Err(NetworkError::new("secret_not_found", "凭据不存在")),
        }
    }

    fn delete(&self, reference: &str) -> NetworkResult<()> {
        if !valid_secret_reference(reference) {
            return Err(NetworkError::new(
                "secret_reference_invalid",
                "凭据引用格式无效",
            ));
        }
        let _guard = cached_lock(&self.write_lock);
        write_atomic(&self.dir, &self.tombstone_path(reference), b"deleted")?;
        match std::fs::remove_file(self.secret_path(reference)) {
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

#[cfg(target_os = "macos")]
pub struct KeychainMasterKeyProvider {
    service: String,
}

#[cfg(target_os = "macos")]
impl KeychainMasterKeyProvider {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }
}

#[cfg(target_os = "macos")]
impl MasterKeyProvider for KeychainMasterKeyProvider {
    fn may_prompt(&self) -> bool {
        true
    }

    fn read_master_key(&self) -> NetworkResult<Option<Zeroizing<Vec<u8>>>> {
        match security_framework::passwords::get_generic_password(&self.service, MASTER_KEY_ACCOUNT)
        {
            Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
            Err(error) if error.code() == -25300 => Ok(None),
            Err(error) => Err(NetworkError::with_detail(
                "secret_key_unavailable",
                "无法访问系统钥匙串中的主密钥，请授权后重试",
                format!("keychain error {}", error.code()),
            )),
        }
    }

    fn create_master_key_atomic(&self, key: &[u8; MASTER_KEY_BYTES]) -> NetworkResult<bool> {
        let result =
            security_framework::os::macos::keychain::SecKeychain::default().and_then(|keychain| {
                keychain.add_generic_password(&self.service, MASTER_KEY_ACCOUNT, key)
            });
        match result {
            Ok(()) => Ok(true),
            Err(error) if error.code() == -25299 => Ok(false),
            Err(error) => Err(NetworkError::with_detail(
                "secret_key_unavailable",
                "创建系统钥匙串主密钥失败",
                format!("keychain error {}", error.code()),
            )),
        }
    }
}

#[cfg(target_os = "macos")]
pub struct KeychainLegacySecretProvider {
    service: String,
}

#[cfg(target_os = "macos")]
impl KeychainLegacySecretProvider {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }
}

#[cfg(target_os = "macos")]
impl LegacySecretProvider for KeychainLegacySecretProvider {
    fn read_legacy_noninteractive(&self, reference: &str) -> NetworkResult<Option<String>> {
        use security_framework::item::{ItemClass, ItemSearchOptions, SearchResult};

        fn search(options: &ItemSearchOptions) -> NetworkResult<Vec<SearchResult>> {
            match options.search() {
                Ok(results) => Ok(results),
                Err(error) if error.code() == -25300 => Ok(Vec::new()),
                Err(error) => Err(NetworkError::with_detail(
                    "legacy_unreadable",
                    "查询旧钥匙串条目失败",
                    format!("keychain error {}", error.code()),
                )),
            }
        }

        let mut data_options = ItemSearchOptions::new();
        data_options
            .class(ItemClass::generic_password())
            .service(&self.service)
            .account(reference)
            .load_data(true)
            .skip_authenticated_items(true);
        let results = search(&data_options)?;
        for result in results {
            if let SearchResult::Data(bytes) = result {
                return String::from_utf8(bytes)
                    .map(Some)
                    .map_err(|_| NetworkError::new("secret_invalid", "旧版凭据不是 UTF-8"));
            }
        }
        // Distinguish an absent item from an existing item skipped because its
        // ACL would require interactive authentication.
        let mut metadata_options = ItemSearchOptions::new();
        metadata_options
            .class(ItemClass::generic_password())
            .service(&self.service)
            .account(reference)
            .load_attributes(true)
            .skip_authenticated_items(true);
        let metadata = search(&metadata_options)?;
        if metadata.is_empty() {
            Ok(None)
        } else {
            Err(NetworkError::new(
                "legacy_unreadable",
                "旧钥匙串条目需要交互授权",
            ))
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
        let master_service = format!("{service}.master");
        let keys = Arc::new(KeychainMasterKeyProvider::new(master_service));
        let legacy = Arc::new(KeychainLegacySecretProvider::new(service.clone()));
        let vault_dir = if service == build_service {
            state_dir.join("network-vault-v1")
        } else {
            let digest = Sha256::digest(service.as_bytes());
            state_dir.join(format!("network-vault-v1-{}", hex::encode(&digest[..8])))
        };
        Ok(Arc::new(EncryptedSecretStore::open(
            vault_dir,
            keys,
            Some(legacy),
        )?))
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
