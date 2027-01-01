//! Platform dispatch for generic tree snapshots and deletion.
//!
//! The verified fd-relative implementation is Unix-only. Non-Unix builds get
//! conservative stubs that refuse snapshots/deletion instead of using a
//! weaker deletion path.

#[cfg(unix)]
mod tree_unix;

#[cfg(unix)]
pub use tree_unix::*;

#[cfg(not(unix))]
mod stub {
    use std::collections::BTreeSet;
    use std::path::Path;

    use serde::{Deserialize, Serialize};

    use crate::fs_safety::{DeleteOutcome, FsError};
    use crate::types::OutcomeStatus;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct TreeEntry {
        pub rel_path: String,
        pub kind: String,
        pub dev: u64,
        pub ino: u64,
        pub size: u64,
        pub mtime_ns: i64,
        pub nlink: u64,
        pub blocks: u64,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct TreeSnapshot {
        pub dev: u64,
        pub ino: u64,
        pub dir_mtime_ns: i64,
        pub entries: Vec<TreeEntry>,
        pub allocated_bytes: u64,
        pub reclaimable_bytes: u64,
        pub shared_hardlink_bytes: u64,
        pub logical_bytes: u64,
        pub files: u64,
        pub symlinks: u64,
        pub newest_mtime_ms: i64,
    }

    fn unsupported() -> FsError {
        FsError::new("unsupported_platform", "当前平台尚未支持清理校验")
    }

    pub fn tree_snapshot(_path: &Path) -> Result<TreeSnapshot, FsError> {
        Err(unsupported())
    }

    pub fn tree_snapshot_cancellable(
        _path: &Path,
        _cancel: Option<&dyn Fn() -> bool>,
    ) -> Result<TreeSnapshot, FsError> {
        Err(unsupported())
    }

    pub fn tree_snapshots_match(current: &TreeSnapshot, planned: &TreeSnapshot) -> bool {
        if current.dev != planned.dev
            || current.ino != planned.ino
            || current.dir_mtime_ns != planned.dir_mtime_ns
            || current.entries.len() != planned.entries.len()
        {
            return false;
        }
        current
            .entries
            .iter()
            .zip(planned.entries.iter())
            .all(|(a, b)| {
                a.rel_path == b.rel_path
                    && a.kind == b.kind
                    && a.dev == b.dev
                    && a.ino == b.ino
                    && (a.kind != "file" || (a.size == b.size && a.blocks == b.blocks))
                    && a.mtime_ns == b.mtime_ns
            })
    }

    pub fn delete_selected_entries(
        _root_path: &Path,
        snapshot: &TreeSnapshot,
        _selected: &BTreeSet<String>,
        _cancel: &dyn Fn() -> bool,
    ) -> DeleteOutcome {
        DeleteOutcome {
            status: OutcomeStatus::Failed,
            reason_code: Some("UNSUPPORTED_PLATFORM".to_string()),
            reason: Some("当前平台尚未支持清理".to_string()),
            freed_bytes: 0,
            shared_hardlink_bytes: 0,
            files_deleted: 0,
            files_remaining: snapshot.files + snapshot.symlinks,
            cancelled: false,
        }
    }

    pub fn delete_tree(
        _root_path: &Path,
        snapshot: &TreeSnapshot,
        _cancel: &dyn Fn() -> bool,
    ) -> DeleteOutcome {
        DeleteOutcome {
            status: OutcomeStatus::Failed,
            reason_code: Some("UNSUPPORTED_PLATFORM".to_string()),
            reason: Some("当前平台尚未支持清理".to_string()),
            freed_bytes: 0,
            shared_hardlink_bytes: 0,
            files_deleted: 0,
            files_remaining: snapshot.files + snapshot.symlinks,
            cancelled: false,
        }
    }
}

#[cfg(not(unix))]
pub use stub::*;
