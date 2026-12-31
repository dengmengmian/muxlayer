//! Platform dispatch for filesystem safety primitives.
//!
//! The verified fd-relative implementation is Unix-only. Non-Unix builds get
//! conservative stubs that refuse destructive operations; scanning and UI can
//! still compile without claiming cleanup support on those platforms.

#[cfg(unix)]
mod fs_safety_unix;

#[cfg(unix)]
pub use fs_safety_unix::*;

#[cfg(not(unix))]
mod stub {
    use std::path::{Component, Path, PathBuf};

    use crate::platform::os_bytes;
    use crate::types::{FileIdentity, OutcomeStatus, UnitFile, UnitSnapshot};

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct FsError {
        pub kind: &'static str,
        pub message: String,
    }

    impl FsError {
        pub fn new(kind: &'static str, message: impl Into<String>) -> Self {
            Self {
                kind,
                message: message.into(),
            }
        }
    }

    #[allow(dead_code)]
    pub fn normalize_absolute(path: &Path) -> Result<PathBuf, String> {
        if path.as_os_str().is_empty() || !path.is_absolute() {
            return Err("路径必须是绝对路径".to_string());
        }
        let mut out = PathBuf::new();
        for comp in path.components() {
            match comp {
                Component::Prefix(p) => out.push(p.as_os_str()),
                Component::RootDir => out.push("\\"),
                Component::CurDir => {}
                Component::ParentDir => return Err("路径不能包含 ..".to_string()),
                Component::Normal(os) => {
                    if os_bytes(os).contains(&0) {
                        return Err("路径不能包含 NUL".to_string());
                    }
                    out.push(os);
                }
            }
        }
        if out.as_os_str().is_empty() {
            return Err("路径为空".to_string());
        }
        Ok(out)
    }

    pub fn is_valid_session_name(name: &str) -> bool {
        if !name.starts_with("s-") || name.len() < 3 || name.len() > 160 {
            return false;
        }
        name[2..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }

    pub fn is_valid_crate_unit_name(name: &str) -> bool {
        if name.is_empty() || name.len() > 200 || name.starts_with('.') {
            return false;
        }
        if !name.contains('-') {
            return false;
        }
        name.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }

    pub fn is_whitelisted_incremental_file(name: &str) -> bool {
        if matches!(
            name,
            "dep-graph.bin" | "query-cache.bin" | "work-products.bin"
        ) {
            return true;
        }
        if let Some(stem) = name
            .strip_suffix(".o")
            .or_else(|| name.strip_suffix(".rmeta"))
        {
            return !stem.is_empty()
                && !stem.starts_with('.')
                && stem
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        }
        false
    }

    #[allow(dead_code)]
    pub fn unit_snapshot(_unit_path: &Path) -> Result<UnitSnapshot, FsError> {
        Err(FsError::new(
            "unsupported_platform",
            "当前平台尚未支持清理校验",
        ))
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum LockState {
        Idle(FileIdentity),
        Building,
        Unknown(String),
    }

    impl LockState {
        pub fn is_idle(&self) -> bool {
            matches!(self, LockState::Idle(_))
        }
    }

    #[allow(dead_code)]
    pub fn cargo_lock_path(_dir: &Path) -> Option<PathBuf> {
        None
    }

    pub fn existing_cargo_lock_paths(_dir: &Path) -> Vec<PathBuf> {
        Vec::new()
    }

    pub fn read_lock_identity(_lock_path: &Path) -> Option<FileIdentity> {
        None
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum CargoLockState {
        Idle(Vec<(PathBuf, FileIdentity)>),
        Building,
        Unknown(String),
    }

    pub fn probe_cargo_locks(_profile_dir: &Path) -> CargoLockState {
        CargoLockState::Unknown("当前平台尚未支持构建锁探测".to_string())
    }

    pub fn probe_lock(_profile_dir: &Path) -> LockState {
        LockState::Unknown("当前平台尚未支持构建锁探测".to_string())
    }

    pub struct LockGuard;

    impl LockGuard {
        pub fn unlock(self) {}
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum LockError {
        Busy,
        IdentityMismatch(String),
        Missing(String),
        Io(String),
    }

    pub fn acquire_lock(
        _lock_path: &Path,
        _expected: &FileIdentity,
    ) -> Result<LockGuard, LockError> {
        Err(LockError::Io("当前平台尚未支持清理锁".to_string()))
    }

    #[derive(Debug, Clone)]
    pub struct DeleteOutcome {
        pub status: OutcomeStatus,
        pub reason_code: Option<String>,
        pub reason: Option<String>,
        pub freed_bytes: u64,
        pub shared_hardlink_bytes: u64,
        pub files_deleted: u64,
        pub files_remaining: u64,
        pub cancelled: bool,
    }

    pub fn delete_unit(
        _unit_path: &Path,
        _snapshot: &UnitSnapshot,
        _cancel: &dyn Fn() -> bool,
    ) -> DeleteOutcome {
        DeleteOutcome {
            status: OutcomeStatus::Failed,
            reason_code: Some("UNSUPPORTED_PLATFORM".to_string()),
            reason: Some("当前平台尚未支持清理".to_string()),
            freed_bytes: 0,
            shared_hardlink_bytes: 0,
            files_deleted: 0,
            files_remaining: 0,
            cancelled: false,
        }
    }

    pub fn unit_snapshots_match(current: &UnitSnapshot, planned: &UnitSnapshot) -> bool {
        if current.dev != planned.dev
            || current.ino != planned.ino
            || current.dir_mtime_ns != planned.dir_mtime_ns
            || current.files.len() != planned.files.len()
        {
            return false;
        }
        for (a, b) in current.files.iter().zip(planned.files.iter()) {
            if a.name != b.name
                || a.dev != b.dev
                || a.ino != b.ino
                || a.size != b.size
                || a.mtime_ns != b.mtime_ns
                || a.blocks != b.blocks
            {
                return false;
            }
        }
        true
    }

    pub fn unit_file_matches(
        dev: u64,
        ino: u64,
        size: u64,
        mtime_ns_value: i64,
        blocks: u64,
        planned: &UnitFile,
    ) -> bool {
        dev == planned.dev
            && ino == planned.ino
            && size == planned.size
            && mtime_ns_value == planned.mtime_ns
            && blocks == planned.blocks
    }

    pub fn volume_available_bytes(_path: &Path) -> Option<u64> {
        None
    }
}

#[cfg(not(unix))]
pub use stub::*;
