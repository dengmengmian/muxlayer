use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use muxlayer_network::error::{NetworkError, NetworkResult};
use muxlayer_network::secret::{
    EncryptedSecretStore, LegacySecretProvider, MasterKeyProvider, SecretStore,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

struct FakeMasterKey {
    key: Mutex<Option<Vec<u8>>>,
    deny: AtomicBool,
    corrupt: AtomicBool,
    reads: AtomicUsize,
    creates: AtomicUsize,
    delay_ms: AtomicUsize,
    race_on_create: Mutex<Option<[u8; 32]>>,
}

impl FakeMasterKey {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            key: Mutex::new(None),
            deny: AtomicBool::new(false),
            corrupt: AtomicBool::new(false),
            reads: AtomicUsize::new(0),
            creates: AtomicUsize::new(0),
            delay_ms: AtomicUsize::new(0),
            race_on_create: Mutex::new(None),
        })
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn creates(&self) -> usize {
        self.creates.load(Ordering::SeqCst)
    }

    fn key(&self) -> Option<Vec<u8>> {
        self.key.lock().unwrap().clone()
    }

    fn set_race(&self, key: [u8; 32]) {
        *self.race_on_create.lock().unwrap() = Some(key);
    }
}

impl MasterKeyProvider for FakeMasterKey {
    fn may_prompt(&self) -> bool {
        true
    }

    fn read_master_key(&self) -> NetworkResult<Option<Zeroizing<Vec<u8>>>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let delay = self.delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay as u64));
        }
        if self.deny.load(Ordering::SeqCst) {
            return Err(NetworkError::new(
                "secret_key_unavailable",
                "主密钥授权被拒绝",
            ));
        }
        if self.corrupt.load(Ordering::SeqCst) {
            return Ok(Some(Zeroizing::new(vec![1, 2, 3, 4])));
        }
        Ok(self
            .key
            .lock()
            .unwrap()
            .as_ref()
            .map(|key| Zeroizing::new(key.clone())))
    }

    fn create_master_key_atomic(&self, key: &[u8; 32]) -> NetworkResult<bool> {
        self.creates.fetch_add(1, Ordering::SeqCst);
        if self.deny.load(Ordering::SeqCst) {
            return Err(NetworkError::new(
                "secret_key_unavailable",
                "主密钥授权被拒绝",
            ));
        }
        let mut stored = self.key.lock().unwrap();
        if let Some(winner) = self.race_on_create.lock().unwrap().take() {
            if stored.is_none() {
                *stored = Some(winner.to_vec());
            }
            return Ok(false);
        }
        if stored.is_some() {
            return Ok(false);
        }
        *stored = Some(key.to_vec());
        Ok(true)
    }
}

#[derive(Clone)]
struct LegacyEntry {
    value: String,
    accessible: bool,
}

struct FakeLegacy {
    entries: Mutex<BTreeMap<String, LegacyEntry>>,
    reads: AtomicUsize,
}

impl FakeLegacy {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(BTreeMap::new()),
            reads: AtomicUsize::new(0),
        })
    }

    fn insert(&self, reference: &str, value: &str, accessible: bool) {
        self.entries.lock().unwrap().insert(
            reference.to_owned(),
            LegacyEntry {
                value: value.to_owned(),
                accessible,
            },
        );
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn contains(&self, reference: &str) -> bool {
        self.entries.lock().unwrap().contains_key(reference)
    }
}

impl LegacySecretProvider for FakeLegacy {
    fn read_legacy_noninteractive(&self, reference: &str) -> NetworkResult<Option<String>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let entries = self.entries.lock().unwrap();
        match entries.get(reference) {
            None => Ok(None),
            Some(entry) if entry.accessible => Ok(Some(entry.value.clone())),
            Some(_) => Err(NetworkError::new(
                "legacy_unreadable",
                "旧钥匙串条目受 ACL 保护",
            )),
        }
    }
}

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(1);

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "muxlayer-encrypted-{name}-{}-{}-{}",
        std::process::id(),
        nanos,
        TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn secret_path(dir: &Path, reference: &str) -> PathBuf {
    let digest = Sha256::digest(reference.as_bytes());
    dir.join(format!("{}.secret", hex::encode(digest)))
}

fn all_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files
}

fn assert_no_plaintext(root: &Path, secret: &str, reference: &str) {
    for file in all_files(root) {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            !name.contains(reference),
            "filename leaked reference: {name}"
        );
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !bytes
                .windows(secret.len())
                .any(|window| window == secret.as_bytes()),
            "secret plaintext found on disk in {name}"
        );
    }
}

const NODES: usize = 104;

fn refs() -> Vec<String> {
    (0..NODES)
        .map(|index| format!("node/node_{index}"))
        .collect()
}

#[test]
fn missing_secret_does_not_read_or_create_master_key() {
    let root = temp_dir("empty");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    let legacy = FakeLegacy::new();
    let store =
        EncryptedSecretStore::open(secrets.clone(), keys.clone(), Some(legacy.clone())).unwrap();

    let error = store.get("https_debug/ca").unwrap_err();
    assert_eq!(error.code, "secret_not_found");
    assert_eq!(
        keys.reads(),
        0,
        "reading absent CA must not touch master key"
    );
    assert_eq!(
        keys.creates(),
        0,
        "reading absent CA must not create master key"
    );
    assert_eq!(legacy.reads(), 1, "legacy is checked non-interactively");
    assert!(all_files(&secrets).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn writes_authenticated_ciphertext_atomically_with_0600_and_reopens() {
    let root = temp_dir("roundtrip");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    let store = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
    store.set("node/node_a", "top-secret-value").unwrap();

    let path = secret_path(&secrets, "node/node_a");
    assert!(path.exists());
    assert_eq!(all_files(&secrets), vec![path.clone()]);
    assert_no_plaintext(&secrets, "top-secret-value", "node_a");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = std::fs::metadata(&secrets).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
    }
    assert_eq!(store.get("node/node_a").unwrap(), "top-secret-value");
    assert_eq!(keys.reads(), 1);
    assert_eq!(keys.creates(), 1);
    drop(store);

    let reopened = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
    assert_eq!(reopened.get("node/node_a").unwrap(), "top-secret-value");
    assert_eq!(keys.reads(), 2);
    assert_eq!(keys.creates(), 1);

    reopened.set("node/node_a", "second-value").unwrap();
    assert_eq!(reopened.get("node/node_a").unwrap(), "second-value");
    assert_eq!(all_files(&secrets), vec![path]);
    reopened.delete("node/node_a").unwrap();
    assert_eq!(
        reopened.get("node/node_a").unwrap_err().code,
        "secret_not_found"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tampering_and_reference_swapping_fail_authentication() {
    let root = temp_dir("tamper");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    let store = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
    store.set("node/node_a", "alpha-secret").unwrap();
    store.set("node/node_b", "beta-secret").unwrap();

    let path_a = secret_path(&secrets, "node/node_a");
    let path_b = secret_path(&secrets, "node/node_b");
    let original = std::fs::read(&path_a).unwrap();
    let mut tampered = original.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    std::fs::write(&path_a, &tampered).unwrap();
    assert_eq!(store.get("node/node_a").unwrap_err().code, "secret_invalid");
    std::fs::write(&path_a, &original).unwrap();

    let swapped = std::fs::read(&path_a).unwrap();
    std::fs::write(&path_b, &swapped).unwrap();
    assert_eq!(
        store.get("node/node_b").unwrap_err().code,
        "secret_invalid",
        "ciphertext must be bound to its reference"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn denied_key_is_shared_across_104_nodes_and_retried_on_next_active_operation() {
    let root = temp_dir("denied");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    let refs = refs();
    {
        let store = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
        for reference in &refs {
            store.set(reference, "secret-value").unwrap();
        }
    }
    assert_eq!(keys.creates(), 1);

    let store = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
    keys.deny.store(true, Ordering::SeqCst);
    let before = keys.reads();
    let mut errors = 0;
    for reference in &refs {
        assert!(store.get(reference).is_err());
        errors += 1;
    }
    assert_eq!(errors, NODES);
    assert_eq!(
        keys.reads() - before,
        1,
        "a denied probe must try authorization only once for all 104 nodes"
    );

    store.begin_active_operation();
    keys.deny.store(false, Ordering::SeqCst);
    let before = keys.reads();
    for reference in &refs {
        assert_eq!(store.get(reference).unwrap(), "secret-value");
    }
    assert_eq!(
        keys.reads() - before,
        1,
        "the next active operation retries once and reuses the key"
    );
    let before = keys.reads();
    for reference in &refs {
        assert_eq!(store.get(reference).unwrap(), "secret-value");
    }
    assert_eq!(keys.reads(), before, "in-process key cache is reused");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn concurrent_lookups_authorize_only_once() {
    let root = temp_dir("concurrent");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    keys.delay_ms.store(20, Ordering::SeqCst);
    let refs = refs();
    {
        let store = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
        for reference in &refs {
            store.set(reference, "concurrent-value").unwrap();
        }
    }
    let store = Arc::new(EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap());
    let before = keys.reads();
    let barrier = Arc::new(Barrier::new(NODES));
    let handles: Vec<_> = refs
        .into_iter()
        .map(|reference| {
            let store = store.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                (reference.clone(), store.get(&reference))
            })
        })
        .collect();
    for handle in handles {
        let (reference, result) = handle.join().unwrap();
        assert_eq!(result.unwrap(), "concurrent-value", "{reference}");
    }
    assert_eq!(
        keys.reads() - before,
        1,
        "104 concurrent lookups must share one master key read"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn missing_corrupt_or_denied_key_never_overwrites_existing_ciphertext() {
    let root = temp_dir("preserve");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    {
        let store = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
        store.set("node/node_a", "keep-me").unwrap();
    }
    let path = secret_path(&secrets, "node/node_a");
    let original = std::fs::read(&path).unwrap();

    keys.deny.store(true, Ordering::SeqCst);
    let denied = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
    assert!(denied.set("node/node_a", "overwrite").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(denied.get("node/node_a").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);

    keys.deny.store(false, Ordering::SeqCst);
    keys.corrupt.store(true, Ordering::SeqCst);
    let corrupt = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
    let error = corrupt.set("node/node_a", "overwrite").unwrap_err();
    assert_eq!(error.code, "secret_key_corrupt");
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(
        corrupt.get("node/node_a").unwrap_err().code,
        "secret_key_corrupt"
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);

    keys.corrupt.store(false, Ordering::SeqCst);
    *keys.key.lock().unwrap() = None;
    let lost = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
    let error = lost.set("node/node_a", "overwrite").unwrap_err();
    assert_eq!(error.code, "secret_key_missing");
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(
        lost.get("node/node_a").unwrap_err().code,
        "secret_key_missing"
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(
        keys.creates(),
        1,
        "missing key must not be silently recreated for existing ciphertext"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn concurrent_creators_never_overwrite_the_winning_master_key() {
    let root = temp_dir("race");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    let winner = [7u8; 32];
    keys.set_race(winner);
    let first = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
    first.set("node/node_a", "alpha").unwrap();
    assert_eq!(
        keys.key().unwrap(),
        winner.to_vec(),
        "a racing creator must keep the key it lost to"
    );
    let second = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
    second.set("node/node_b", "beta").unwrap();
    assert_eq!(second.get("node/node_a").unwrap(), "alpha");
    assert_eq!(first.get("node/node_b").unwrap(), "beta");
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn symlinked_secret_directory_is_rejected_without_chmod_following() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let root = temp_dir("symlink");
    let target = root.join("target");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
    let link = root.join("secrets");
    symlink(&target, &link).unwrap();
    let keys = FakeMasterKey::new();
    let Err(error) = EncryptedSecretStore::open(link, keys, None) else {
        panic!("symlinked secret directory must be rejected");
    };
    assert_eq!(error.code, "secret_store_failed");
    let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        mode, 0o755,
        "open must not chmod through a directory symlink"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn missing_master_key_cannot_create_new_reference_or_migrate_while_ciphertext_exists() {
    let root = temp_dir("missing-new-ref");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    {
        let store = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
        store.set("node/node_a", "existing-value").unwrap();
    }
    let path_a = secret_path(&secrets, "node/node_a");
    let original = std::fs::read(&path_a).unwrap();
    *keys.key.lock().unwrap() = None;
    let legacy = FakeLegacy::new();
    legacy.insert("node/node_b", "legacy-b", true);
    let store =
        EncryptedSecretStore::open(secrets.clone(), keys.clone(), Some(legacy.clone())).unwrap();

    let error = store.set("node/node_b", "new-value").unwrap_err();
    assert_eq!(error.code, "secret_key_missing");
    assert!(!secret_path(&secrets, "node/node_b").exists());
    assert_eq!(std::fs::read(&path_a).unwrap(), original);
    assert_eq!(
        keys.creates(),
        1,
        "a missing key must not be recreated while ciphertext exists"
    );

    let error = store.get("node/node_b").unwrap_err();
    assert_eq!(error.code, "secret_key_missing");
    assert!(!secret_path(&secrets, "node/node_b").exists());
    assert!(
        legacy.contains("node/node_b"),
        "legacy original must be preserved"
    );
    assert_eq!(keys.creates(), 1);
    assert_eq!(std::fs::read(&path_a).unwrap(), original);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn wrong_32_byte_master_key_cannot_overwrite_existing_ciphertext() {
    let root = temp_dir("wrong-key-overwrite");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    {
        let store = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
        store.set("node/node_a", "original-value").unwrap();
    }
    let path = secret_path(&secrets, "node/node_a");
    let original = std::fs::read(&path).unwrap();
    *keys.key.lock().unwrap() = Some(vec![9u8; 32]);
    let store = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();

    let error = store.set("node/node_a", "overwrite-value").unwrap_err();
    assert_eq!(error.code, "secret_invalid");
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(store.get("node/node_a").unwrap_err().code, "secret_invalid");
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn begin_active_operation_does_not_block_on_inflight_authorization() {
    let root = temp_dir("nonblocking-reset");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    {
        let store = EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap();
        store.set("node/node_a", "value").unwrap();
    }
    let store = Arc::new(EncryptedSecretStore::open(secrets.clone(), keys.clone(), None).unwrap());
    keys.delay_ms.store(300, Ordering::SeqCst);
    let before = keys.reads();
    let lookup = {
        let store = store.clone();
        std::thread::spawn(move || store.get("node/node_a"))
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    while keys.reads() == before {
        assert!(
            Instant::now() < deadline,
            "lookup did not start reading the key"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let start = Instant::now();
    store.begin_active_operation();
    assert!(
        start.elapsed() < Duration::from_millis(100),
        "begin_active_operation must not wait for an in-flight key authorization"
    );
    assert_eq!(lookup.join().unwrap().unwrap(), "value");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn legacy_secret_migrates_lazily_and_deletion_does_not_resurrect_it() {
    let root = temp_dir("legacy");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    let legacy = FakeLegacy::new();
    legacy.insert("node/legacy", "legacy-secret-value", true);
    let store =
        EncryptedSecretStore::open(secrets.clone(), keys.clone(), Some(legacy.clone())).unwrap();
    assert_eq!(store.get("node/legacy").unwrap(), "legacy-secret-value");
    assert_eq!(legacy.reads(), 1);
    assert!(secret_path(&secrets, "node/legacy").exists());
    assert_no_plaintext(&secrets, "legacy-secret-value", "legacy");

    let reopened =
        EncryptedSecretStore::open(secrets.clone(), keys.clone(), Some(legacy.clone())).unwrap();
    assert_eq!(reopened.get("node/legacy").unwrap(), "legacy-secret-value");
    assert_eq!(
        legacy.reads(),
        1,
        "migrated secret must not touch legacy again"
    );

    reopened.delete("node/legacy").unwrap();
    assert_eq!(
        legacy.reads(),
        1,
        "deleting encrypted copy must not reread legacy"
    );
    assert_eq!(
        reopened.get("node/legacy").unwrap_err().code,
        "secret_not_found"
    );
    assert_eq!(
        legacy.reads(),
        1,
        "deleted secret must not resurrect from legacy"
    );
    assert!(
        legacy.contains("node/legacy"),
        "legacy original must be preserved"
    );
    assert_eq!(
        std::fs::read_dir(&secrets)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().and_then(|e| e.to_str()) == Some("secret"))
            .count(),
        0
    );

    reopened.set("node/legacy", "new-value").unwrap();
    assert_eq!(reopened.get("node/legacy").unwrap(), "new-value");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn inaccessible_legacy_secret_reports_reimport_and_creates_nothing() {
    let root = temp_dir("legacy-inaccessible");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    let legacy = FakeLegacy::new();
    legacy.insert("node/old", "lost-in-acl", false);
    let store =
        EncryptedSecretStore::open(secrets.clone(), keys.clone(), Some(legacy.clone())).unwrap();
    let error = store.get("node/old").unwrap_err();
    assert_eq!(error.code, "secret_requires_reimport");
    assert!(error.message.contains("重新导入"));
    assert!(error.message.contains("原订阅"));
    assert!(!error.message.contains("原签名"));
    assert_eq!(legacy.reads(), 1);
    assert_eq!(
        keys.reads(),
        0,
        "unreadable legacy must not trigger key access"
    );
    assert_eq!(keys.creates(), 0);
    assert!(all_files(&secrets).is_empty());
    assert!(
        legacy.contains("node/old"),
        "original legacy item must remain"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn denied_key_keeps_legacy_original_until_user_retries() {
    let root = temp_dir("legacy-denied");
    let secrets = root.join("secrets");
    let keys = FakeMasterKey::new();
    keys.deny.store(true, Ordering::SeqCst);
    let legacy = FakeLegacy::new();
    legacy.insert("node/keep", "legacy-keep", true);
    let store =
        EncryptedSecretStore::open(secrets.clone(), keys.clone(), Some(legacy.clone())).unwrap();
    assert_eq!(
        store.get("node/keep").unwrap_err().code,
        "secret_key_unavailable"
    );
    assert!(all_files(&secrets).is_empty());
    assert!(legacy.contains("node/keep"));

    store.begin_active_operation();
    keys.deny.store(false, Ordering::SeqCst);
    assert_eq!(store.get("node/keep").unwrap(), "legacy-keep");
    assert!(secret_path(&secrets, "node/keep").exists());
    assert!(legacy.contains("node/keep"));
    let _ = std::fs::remove_dir_all(&root);
}
