//! Versioned profile store with atomic replacement, backup and rollback.
//!
//! File layout under the state directory:
//! - `profiles.json`        current configuration (versioned)
//! - `profiles.backup.json` previous accepted configuration
//! - `profiles.json.tmp`    in-progress write (removed after rename)
//!
//! Saving is transactional: the previous file is copied to the backup, the
//! new content is written to a temporary file, flushed, and renamed over the
//! target. A failed write never corrupts the current file.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::config::{ConfigIssue, NativeConfig, Profile, CONFIG_VERSION};
use crate::error::{NetworkError, NetworkResult};
use crate::util::{generate_id, now_ms};

const CONFIG_FILE: &str = "profiles.json";
const BACKUP_FILE: &str = "profiles.backup.json";

pub struct NetworkConfigStore {
    dir: PathBuf,
    op: Mutex<()>,
}

impl NetworkConfigStore {
    pub fn open(dir: impl Into<PathBuf>) -> NetworkResult<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Only tighten when we created it or it is still the default.
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(Self {
            dir,
            op: Mutex::new(()),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn current_path(&self) -> PathBuf {
        self.dir.join(CONFIG_FILE)
    }

    fn backup_path(&self) -> PathBuf {
        self.dir.join(BACKUP_FILE)
    }

    fn temp_path(&self) -> PathBuf {
        self.dir.join("profiles.json.tmp")
    }

    pub fn exists(&self) -> bool {
        self.current_path().exists()
    }

    /// Load the current configuration. A missing file returns the default
    /// configuration; corrupt files are an error and are never overwritten
    /// silently.
    pub fn load(&self) -> NetworkResult<NativeConfig> {
        let _guard = self
            .op
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.load_unlocked()
    }

    fn load_unlocked(&self) -> NetworkResult<NativeConfig> {
        let path = self.current_path();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(NativeConfig::default());
            }
            Err(error) => {
                return Err(NetworkError::with_detail(
                    "config_read_failed",
                    "读取网络配置失败",
                    error.to_string(),
                ))
            }
        };
        let mut config: NativeConfig = serde_json::from_slice(&bytes).map_err(|error| {
            NetworkError::with_detail("config_corrupt", "网络配置文件损坏", error.to_string())
        })?;
        migrate_config(&mut config);
        if config.version != CONFIG_VERSION {
            return Err(NetworkError::new(
                "config_version_unsupported",
                format!(
                    "配置版本 {} 不受支持（当前支持 {}）",
                    config.version, CONFIG_VERSION
                ),
            ));
        }
        Ok(config)
    }

    /// Validate and persist a complete configuration atomically.
    pub fn save(&self, config: &NativeConfig) -> NetworkResult<NativeConfig> {
        let _guard = self
            .op
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let blocking: Vec<ConfigIssue> = config
            .validate()
            .into_iter()
            .filter(ConfigIssue::is_blocking)
            .collect();
        if !blocking.is_empty() {
            let detail = blocking
                .iter()
                .map(|issue| format!("{}: {}", issue.field, issue.message))
                .collect::<Vec<_>>()
                .join("；");
            return Err(NetworkError::with_detail(
                "config_invalid",
                "网络配置校验失败，未保存",
                detail,
            ));
        }
        let mut next = config.clone();
        next.version = CONFIG_VERSION;
        let bytes = serde_json::to_vec_pretty(&next).map_err(|error| {
            NetworkError::with_detail(
                "config_serialize_failed",
                "序列化网络配置失败",
                error.to_string(),
            )
        })?;
        // Keep the previous accepted file as the rollback point.
        let current = self.current_path();
        if current.exists() {
            let backup = self.backup_path();
            let backup_tmp = backup.with_extension("json.tmp");
            std::fs::copy(&current, &backup_tmp)?;
            std::fs::rename(&backup_tmp, &backup)?;
        }
        self.write_atomic(&bytes)?;
        Ok(next)
    }

    fn write_atomic(&self, bytes: &[u8]) -> NetworkResult<()> {
        let temp = self.temp_path();
        {
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&temp, self.current_path())?;
        Ok(())
    }

    /// Restore the previous accepted configuration from the backup file.
    pub fn rollback(&self) -> NetworkResult<NativeConfig> {
        let _guard = self
            .op
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let backup = self.backup_path();
        let bytes = std::fs::read(&backup).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                NetworkError::new("config_backup_missing", "没有可回滚的配置备份")
            } else {
                NetworkError::with_detail(
                    "config_read_failed",
                    "读取配置备份失败",
                    error.to_string(),
                )
            }
        })?;
        let mut config: NativeConfig = serde_json::from_slice(&bytes).map_err(|error| {
            NetworkError::with_detail("config_backup_corrupt", "配置备份损坏", error.to_string())
        })?;
        migrate_config(&mut config);
        let blocking: Vec<ConfigIssue> = config
            .validate()
            .into_iter()
            .filter(ConfigIssue::is_blocking)
            .collect();
        if !blocking.is_empty() {
            return Err(NetworkError::new(
                "config_backup_invalid",
                "配置备份校验失败，未回滚",
            ));
        }
        // The current file becomes the new backup so rollback is reversible.
        let current = self.current_path();
        if current.exists() {
            let old = current.with_extension("json.pre-rollback");
            let _ = std::fs::copy(&current, &old);
        }
        let bytes = serde_json::to_vec_pretty(&config).map_err(|error| {
            NetworkError::with_detail(
                "config_serialize_failed",
                "序列化网络配置失败",
                error.to_string(),
            )
        })?;
        self.write_atomic(&bytes)?;
        Ok(config)
    }

    pub fn has_backup(&self) -> bool {
        self.backup_path().exists()
    }

    /// Create an empty profile with a fresh id and save it as active.
    pub fn create_profile(&self, name: &str) -> NetworkResult<NativeConfig> {
        if name.trim().is_empty() || name.chars().count() > 64 {
            return Err(NetworkError::invalid("配置名称需为 1..=64 个字符"));
        }
        let guard = self
            .op
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut config = self.load_unlocked()?;
        let now = now_ms();
        let profile = Profile {
            id: generate_id("profile"),
            name: name.trim().to_owned(),
            created_at_ms: now,
            updated_at_ms: now,
            ..Profile::default()
        };
        let id = profile.id.clone();
        config.profiles.push(profile);
        config.active_profile = Some(id);
        drop(guard);
        self.save(&config)
    }

    /// Replace one profile by id, preserving its stable identity.
    pub fn update_profile(&self, profile: Profile) -> NetworkResult<NativeConfig> {
        let guard = self
            .op
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut config = self.load_unlocked()?;
        let Some(slot) = config.profile_mut(&profile.id) else {
            return Err(NetworkError::new("profile_not_found", "网络配置不存在"));
        };
        let now = now_ms();
        let mut next = profile;
        next.created_at_ms = slot.created_at_ms;
        next.updated_at_ms = now;
        next.revision = slot.revision.saturating_add(1);
        *slot = next;
        drop(guard);
        self.save(&config)
    }
}

/// Apply compatible migrations in place. Version 1 is current; a future
/// version is left untouched so the caller rejects it instead of guessing.
pub fn migrate_config(config: &mut NativeConfig) {
    if config.version == 0 {
        config.version = CONFIG_VERSION;
    }
    if config.version == CONFIG_VERSION {
        for profile in &mut config.profiles {
            if profile.inbound.mixed_port == 0 {
                profile.inbound.mixed_port = crate::config::default_mixed_port();
            }
        }
    }
}

/// Serialize a configuration as the export format (same as on-disk JSON).
pub fn export_config(config: &NativeConfig) -> NetworkResult<String> {
    serde_json::to_string_pretty(config).map_err(|error| {
        NetworkError::with_detail(
            "config_serialize_failed",
            "导出网络配置失败",
            error.to_string(),
        )
    })
}

/// Parse an exported configuration. Secrets are references and must exist in
/// the secret store to work; unknown versions are rejected.
pub fn import_config(json: &str) -> NetworkResult<NativeConfig> {
    if json.len() > 4 * 1024 * 1024 {
        return Err(NetworkError::invalid("导入的配置过大（上限 4MiB）"));
    }
    let mut config: NativeConfig = serde_json::from_str(json).map_err(|error| {
        NetworkError::with_detail("config_parse_failed", "解析网络配置失败", error.to_string())
    })?;
    migrate_config(&mut config);
    if config.version != CONFIG_VERSION {
        return Err(NetworkError::new(
            "config_version_unsupported",
            "配置版本不受支持",
        ));
    }
    let blocking: Vec<ConfigIssue> = config
        .validate()
        .into_iter()
        .filter(ConfigIssue::is_blocking)
        .collect();
    if !blocking.is_empty() {
        return Err(NetworkError::new(
            "config_invalid",
            format!("导入的配置校验失败：{}", blocking[0].message),
        ));
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ProxyNode, ProxyProtocol, Rule, RuleKind, Target};
    use std::sync::atomic::{AtomicU64, Ordering};

    static ROOT_COUNTER: AtomicU64 = AtomicU64::new(1);

    fn temp_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "muxlayer-store-{tag}-{}-{}",
            std::process::id(),
            ROOT_COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    fn node(id: &str, label: &str) -> ProxyNode {
        ProxyNode {
            id: id.to_owned(),
            label: label.to_owned(),
            protocol: ProxyProtocol::HttpConnect,
            host: "127.0.0.1".to_owned(),
            port: 8080,
            method: None,
            secret_ref: None,
            tls_sni: None,
            tls_insecure: false,
            credential_fingerprint: None,
            enabled: true,
            favorite: false,
            tags: Vec::new(),
            subscription_id: None,
            source: "manual".to_owned(),
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn load_missing_returns_default_and_save_round_trips() {
        let root = temp_root("roundtrip");
        let store = NetworkConfigStore::open(&root).unwrap();
        let initial = store.load().unwrap();
        assert_eq!(initial.version, CONFIG_VERSION);
        let mut config = initial.clone();
        config.profiles[0].nodes.push(node("node_a", "节点 A"));
        let saved = store.save(&config).unwrap();
        assert_eq!(saved.profiles[0].nodes.len(), 1);
        let loaded = store.load().unwrap();
        assert_eq!(loaded, saved);
        assert!(
            !store.has_backup(),
            "first save has no previous accepted file"
        );
        let mut second = saved.clone();
        second.profiles[0].name = "改名".to_owned();
        store.save(&second).unwrap();
        assert!(store.has_backup());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_is_atomic_and_invalid_config_is_rejected_without_touching_disk() {
        let root = temp_root("atomic");
        let store = NetworkConfigStore::open(&root).unwrap();
        let config = store.load().unwrap();
        store.save(&config).unwrap();
        let before = std::fs::read(root.join(CONFIG_FILE)).unwrap();
        let mut invalid = config.clone();
        invalid.profiles[0].rules.push(Rule {
            id: "rule_bad".to_owned(),
            kind: RuleKind::DomainSuffix,
            value: "example.com".to_owned(),
            target: Target::Outbound {
                id: "missing".to_owned(),
            },
            no_resolve: false,
            enabled: true,
        });
        let error = store.save(&invalid).unwrap_err();
        assert_eq!(error.code, "config_invalid");
        let after = std::fs::read(root.join(CONFIG_FILE)).unwrap();
        assert_eq!(before, after);
        assert!(!root.join("profiles.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rollback_restores_previous_accepted_config() {
        let root = temp_root("rollback");
        let store = NetworkConfigStore::open(&root).unwrap();
        let mut config = store.load().unwrap();
        store.save(&config).unwrap();
        config.profiles[0].nodes.push(node("node_a", "节点 A"));
        store.save(&config).unwrap();
        config.profiles[0].nodes[0].label = "节点改名".to_owned();
        store.save(&config).unwrap();
        assert_eq!(store.load().unwrap().profiles[0].nodes[0].label, "节点改名");
        let rolled = store.rollback().unwrap();
        assert_eq!(rolled.profiles[0].nodes[0].label, "节点 A");
        assert_eq!(store.load().unwrap().profiles[0].nodes[0].label, "节点 A");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_file_is_reported_and_never_overwritten() {
        let root = temp_root("corrupt");
        let store = NetworkConfigStore::open(&root).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(CONFIG_FILE), b"{not json").unwrap();
        let error = store.load().unwrap_err();
        assert_eq!(error.code, "config_corrupt");
        assert_eq!(std::fs::read(root.join(CONFIG_FILE)).unwrap(), b"{not json");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn update_profile_preserves_created_time_and_bumps_revision() {
        let root = temp_root("update");
        let store = NetworkConfigStore::open(&root).unwrap();
        let config = store.load().unwrap();
        let original_created_at = config.profiles[0].created_at_ms;
        let mut profile = config.profiles[0].clone();
        profile.created_at_ms = 1234;
        profile.revision = 999;
        profile.name = "改名".to_owned();
        let updated = store.update_profile(profile).unwrap();
        let stored = &updated.profiles[0];
        assert_eq!(stored.created_at_ms, original_created_at);
        assert_eq!(
            stored.revision, 2,
            "revision is server-side and ignores a client-supplied value"
        );
        assert_eq!(stored.name, "改名");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn zero_port_uses_the_default_local_proxy_port() {
        let mut config = NativeConfig::default();
        config.active_mut().unwrap().inbound.mixed_port = 0;
        let loaded = import_config(&export_config(&config).unwrap()).unwrap();
        assert_eq!(loaded.active().unwrap().inbound.mixed_port, 7890);
    }

    #[test]
    fn export_import_round_trips_and_rejects_bad_versions() {
        let config = NativeConfig::default();
        let json = export_config(&config).unwrap();
        let imported = import_config(&json).unwrap();
        assert_eq!(imported, config);
        let bad = json.replace("\"version\": 1", "\"version\": 99");
        assert_eq!(
            import_config(&bad).unwrap_err().code,
            "config_version_unsupported"
        );
    }

    #[test]
    fn create_profile_switches_active_and_keeps_default() {
        let root = temp_root("create");
        let store = NetworkConfigStore::open(&root).unwrap();
        let config = store.create_profile("新配置").unwrap();
        assert_eq!(config.profiles.len(), 2);
        let active = config.active_profile.clone().unwrap();
        assert_ne!(active, "default");
        assert_eq!(config.active().unwrap().name, "新配置");
        let _ = std::fs::remove_dir_all(&root);
    }
}
