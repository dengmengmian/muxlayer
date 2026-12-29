//! Shared file-operation primitives for reversible cleanup modules.
//!
//! R3–R6 (applications, smart cleanup, large files, duplicates, leftovers)
//! never delete user-visible files directly: they move them into the MuxLayer
//! quarantine (same-volume `renameat` from fd-opened, `O_NOFOLLOW` directory
//! chains) and delete only when the user explicitly purges the quarantine.
//!
//! The core captures an exact identity snapshot at plan time, re-verifies it
//! immediately before the filesystem operation, and refuses cross-volume
//! moves/restores instead of assuming `rename` works across volumes.

#[cfg(not(unix))]
use std::path::{Path, PathBuf};

#[cfg(unix)]
mod fileops_unix;

#[cfg(unix)]
pub use fileops_unix::*;

use serde::{Deserialize, Serialize};

use crate::types::{FileIdentity, OutcomeStatus};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanTarget {
    /// Normalized absolute path at plan time.
    pub path: String,
    /// `file` or `dir` (symlinks are never accepted as targets).
    pub kind: String,
    pub identity: FileIdentity,
    /// Exact content snapshot for directories (re-verified before moving).
    #[serde(default)]
    pub tree: Option<crate::tree::TreeSnapshot>,
}

impl PlanTarget {
    pub fn dev(&self) -> u64 {
        self.identity.dev
    }
    pub fn ino(&self) -> u64 {
        self.identity.ino
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturedMeta {
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub dirs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuarantineMove {
    pub quarantine_path: String,
    pub dev: u64,
    pub ino: u64,
    pub kind: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreMove {
    pub original_path: String,
    pub dev: u64,
    pub ino: u64,
    pub created_parent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeResult {
    pub status: OutcomeStatus,
    pub reason_code: Option<String>,
    pub reason: Option<String>,
    pub freed_bytes: u64,
    pub shared_hardlink_bytes: u64,
    pub files_deleted: u64,
    pub files_remaining: u64,
}

#[cfg(not(unix))]
mod stub {
    use super::*;
    use crate::fs_safety::FsError;
    use crate::tree::TreeSnapshot;

    fn unsupported() -> FsError {
        FsError::new("unsupported_platform", "当前平台尚未支持文件隔离操作")
    }

    pub fn capture_target(_path: &Path) -> Result<(PlanTarget, CapturedMeta), FsError> {
        Err(unsupported())
    }

    pub fn verify_target(_target: &PlanTarget) -> Result<(), FsError> {
        Err(unsupported())
    }

    pub fn stat_target_identity(_path: &Path) -> Option<FileIdentity> {
        None
    }

    pub fn quarantine_move(
        _original: &Path,
        _quarantine_root: &Path,
        _plan_id: &str,
        _entry_id: &str,
        _expected: &PlanTarget,
    ) -> Result<QuarantineMove, FsError> {
        Err(unsupported())
    }

    pub fn restore_quarantined(
        _quarantine_root: &Path,
        _quarantine_path: &Path,
        _original_path: &Path,
        _expected: &PlanTarget,
        _allow_create_parent: bool,
        _allowed_parent_roots: &[PathBuf],
    ) -> Result<RestoreMove, FsError> {
        Err(unsupported())
    }

    pub fn purge_quarantined(
        _quarantine_root: &Path,
        _quarantine_path: &Path,
        _expected_dev: u64,
        _expected_ino: u64,
        _expected_kind: &str,
        _cancel: &dyn Fn() -> bool,
    ) -> Result<PurgeResult, FsError> {
        Err(unsupported())
    }

    pub fn remove_empty_dirs(_quarantine_root: &Path, _rel_parts: &[&str]) {}

    pub fn delete_confirmed_file(
        _path: &Path,
        _expected: &PlanTarget,
        _cancel: &dyn Fn() -> bool,
    ) -> Result<PurgeResult, FsError> {
        Err(unsupported())
    }

    pub fn delete_confirmed_tree(
        _path: &Path,
        _expected: &PlanTarget,
        _cancel: &dyn Fn() -> bool,
    ) -> Result<PurgeResult, FsError> {
        Err(unsupported())
    }

    pub fn volume_identity(_path: &Path) -> Option<u64> {
        None
    }

    pub fn global_path_identity(_path: &Path) -> Option<(u64, u64)> {
        None
    }

    pub fn _unused(_: &TreeSnapshot) {}
}

#[cfg(not(unix))]
pub use stub::*;
