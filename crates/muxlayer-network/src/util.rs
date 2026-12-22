//! Small deterministic helpers shared by the network center modules.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

static ID_COUNTER: AtomicU64 = AtomicU64::new(1);

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Generate a stable-looking opaque id with a readable prefix. The id is
/// intentionally NOT derived from an endpoint or label: renaming a node or
/// refreshing a subscription must never change the identity an application
/// policy is bound to.
pub fn generate_id(prefix: &str) -> String {
    let counter = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seed = format!("{prefix}:{nanos}:{counter}:{}", std::process::id());
    let digest = Sha256::digest(seed.as_bytes());
    format!("{prefix}_{}", &hex::encode(digest)[..12])
}

/// Stable fingerprint of a credential or URL used only for change detection.
/// The value itself never leaves the secret store.
pub fn secret_fingerprint(kind: &str, value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(kind.as_bytes());
    hasher.update([0u8]);
    hasher.update(value.as_bytes());
    hex::encode(&hasher.finalize()[..8])
}

/// A keychain reference for one node secret / subscription URL. References
/// are opaque to the UI and contain no credential material.
pub fn node_secret_reference(node_id: &str) -> String {
    format!("node/{node_id}")
}

pub fn subscription_secret_reference(subscription_id: &str) -> String {
    format!("subscription/{subscription_id}")
}

/// Fresh reference for a rotated node credential. Rotating to a new
/// reference keeps rollback transactional: the previous reference still
/// holds the old valid secret until the new configuration is committed.
pub fn rotated_node_secret_reference(node_id: &str) -> String {
    let suffix = generate_id("rev");
    let suffix = suffix.rsplit('_').next().unwrap_or("0");
    format!("node/{node_id}-{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_ids_are_unique_and_prefixed() {
        let first = generate_id("node");
        let second = generate_id("node");
        assert!(first.starts_with("node_"));
        assert_eq!(first.len(), 17);
        assert_ne!(first, second);
    }

    #[test]
    fn secret_fingerprints_do_not_contain_the_secret() {
        let fingerprint = secret_fingerprint("password", "hunter2");
        assert!(!fingerprint.contains("hunter2"));
        assert_eq!(fingerprint, secret_fingerprint("password", "hunter2"));
        assert_ne!(fingerprint, secret_fingerprint("password", "hunter3"));
    }
}
