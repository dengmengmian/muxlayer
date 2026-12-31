//! Generic fd-relative tree snapshots and deletion for ecosystem artifacts.
//!
//! Every candidate is validated with an exact snapshot of relative paths,
//! file types and inode identities. Deletion walks from an open parent fd one
//! component at a time with `O_NOFOLLOW`, re-checks every entry immediately
//! before `unlinkat`, records symlinks but never follows them, and refuses to
//! continue if content changed. Directory removal uses `unlinkat(REMOVEDIR)`
//! only after re-checking the directory inode and emptiness.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, Mode, OFlags, Stat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::fs_safety::{normalize_absolute, DeleteOutcome, FsError};
use crate::types::OutcomeStatus;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeEntry {
    pub rel_path: String,
    /// `file`, `dir` or `symlink`.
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

fn map_errno(err: Errno) -> FsError {
    let kind = match err {
        Errno::NOENT => "not_found",
        Errno::NOTDIR => "not_directory",
        Errno::LOOP => "symlink",
        Errno::ACCESS | Errno::PERM => "permission_denied",
        _ => "io",
    };
    FsError::new(kind, err.to_string())
}

fn is_regular(stat: &Stat) -> bool {
    fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::RegularFile
}

fn is_dir(stat: &Stat) -> bool {
    fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::Directory
}

fn is_symlink(stat: &Stat) -> bool {
    fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::Symlink
}

#[allow(clippy::unnecessary_cast)]
fn mtime_ns(stat: &Stat) -> i64 {
    stat.st_mtime
        .saturating_mul(1_000_000_000)
        .saturating_add(stat.st_mtime_nsec as i64)
}

#[allow(clippy::unnecessary_cast)]
fn dev_of(stat: &Stat) -> u64 {
    stat.st_dev as u64
}

#[allow(clippy::unnecessary_cast)]
fn ino_of(stat: &Stat) -> u64 {
    stat.st_ino as u64
}

#[allow(clippy::unnecessary_cast)]
fn nlink_of(stat: &Stat) -> u64 {
    stat.st_nlink as u64
}

#[allow(clippy::unnecessary_cast)]
fn blocks_of(stat: &Stat) -> u64 {
    stat.st_blocks.max(0) as u64
}

fn stat_fields(rel: &str, kind: &str, stat: &Stat) -> TreeEntry {
    TreeEntry {
        rel_path: rel.to_string(),
        kind: kind.to_string(),
        dev: dev_of(stat),
        ino: ino_of(stat),
        size: stat.st_size.max(0) as u64,
        mtime_ns: mtime_ns(stat),
        nlink: nlink_of(stat),
        blocks: blocks_of(stat),
    }
}

fn open_child(parent: &OwnedFd, name: &OsStr, dir: bool) -> Result<OwnedFd, FsError> {
    if name.as_bytes().contains(&0) {
        return Err(FsError::new("invalid_path", "路径包含 NUL"));
    }
    let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    if dir {
        flags |= OFlags::DIRECTORY;
    }
    fs::openat(parent, name, flags, Mode::empty()).map_err(map_errno)
}

fn snapshot_walk(
    dir_fd: &OwnedFd,
    prefix: &str,
    root_dev: u64,
    out: &mut Vec<TreeEntry>,
    cancel: Option<&dyn Fn() -> bool>,
) -> Result<(), FsError> {
    if let Some(c) = cancel {
        if c() {
            return Err(FsError::new("cancelled", "已取消"));
        }
    }
    let mut dir = Dir::read_from(dir_fd).map_err(map_errno)?;
    let mut entries: Vec<(String, Stat)> = Vec::new();
    loop {
        if let Some(c) = cancel {
            if c() {
                return Err(FsError::new("cancelled", "已取消"));
            }
        }
        match dir.next() {
            None => break,
            Some(Err(e)) => return Err(map_errno(e)),
            Some(Ok(entry)) => {
                let raw = entry.file_name().to_bytes();
                if raw == b"." || raw == b".." {
                    continue;
                }
                let name = std::str::from_utf8(raw)
                    .map_err(|_| FsError::new("invalid_unit", "目录中出现非 UTF-8 文件名"))?
                    .to_string();
                let name_os = OsStr::from_bytes(raw);
                if name_os.as_bytes().contains(&0) {
                    return Err(FsError::new("invalid_path", "路径包含 NUL"));
                }
                let st =
                    fs::statat(dir_fd, name_os, AtFlags::SYMLINK_NOFOLLOW).map_err(map_errno)?;
                if dev_of(&st) != root_dev {
                    return Err(FsError::new("invalid_unit", format!("目录跨卷: {name}")));
                }
                entries.push((name, st));
            }
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, st) in entries {
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if is_dir(&st) {
            out.push(stat_fields(&rel, "dir", &st));
            let child = open_child(dir_fd, OsStr::new(&name), true)?;
            let child_stat = fs::fstat(&child).map_err(map_errno)?;
            if !is_dir(&child_stat)
                || dev_of(&child_stat) != dev_of(&st)
                || ino_of(&child_stat) != ino_of(&st)
            {
                return Err(FsError::new("invalid_unit", "目录身份在读取时变化"));
            }
            snapshot_walk(&child, &rel, root_dev, out, cancel)?;
        } else if is_regular(&st) {
            out.push(stat_fields(&rel, "file", &st));
        } else if is_symlink(&st) {
            out.push(stat_fields(&rel, "symlink", &st));
        } else {
            return Err(FsError::new(
                "invalid_unit",
                format!("目录中出现不支持的文件类型: {rel}"),
            ));
        }
    }
    Ok(())
}

fn snapshot_from_fd(
    leaf_fd: &OwnedFd,
    cancel: Option<&dyn Fn() -> bool>,
) -> Result<TreeSnapshot, FsError> {
    let root_stat = fs::fstat(leaf_fd).map_err(map_errno)?;
    if !is_dir(&root_stat) {
        return Err(FsError::new("not_directory", "目标不是目录"));
    }
    let root_dev = dev_of(&root_stat);
    let mut entries = Vec::new();
    snapshot_walk(leaf_fd, "", root_dev, &mut entries, cancel)?;
    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    let mut allocated = 0u64;
    let mut reclaimable = 0u64;
    let mut shared = 0u64;
    let mut logical = 0u64;
    let mut files = 0u64;
    let mut symlinks = 0u64;
    let mut newest = 0i64;
    for e in &entries {
        let blocks = e.blocks.saturating_mul(512);
        if e.kind == "file" {
            files += 1;
            allocated = allocated.saturating_add(blocks);
            logical = logical.saturating_add(e.size);
            if e.nlink <= 1 {
                reclaimable = reclaimable.saturating_add(blocks);
            } else {
                shared = shared.saturating_add(blocks);
            }
            newest = newest.max(e.mtime_ns.div_euclid(1_000_000));
        } else if e.kind == "symlink" {
            symlinks += 1;
            allocated = allocated.saturating_add(blocks);
        }
    }
    Ok(TreeSnapshot {
        dev: root_dev,
        ino: ino_of(&root_stat),
        dir_mtime_ns: mtime_ns(&root_stat),
        entries,
        allocated_bytes: allocated,
        reclaimable_bytes: reclaimable,
        shared_hardlink_bytes: shared,
        logical_bytes: logical,
        files,
        symlinks,
        newest_mtime_ms: newest,
    })
}

fn split_absolute(path: &Path) -> Result<(PathBuf, OsString), FsError> {
    let norm = normalize_absolute(path).map_err(|m| FsError::new("invalid_path", m))?;
    if norm == Path::new("/") {
        return Err(FsError::new("invalid_path", "不能操作根目录"));
    }
    let leaf = norm
        .file_name()
        .ok_or_else(|| FsError::new("invalid_path", "缺少目录名"))?
        .to_os_string();
    let parent = norm
        .parent()
        .ok_or_else(|| FsError::new("invalid_path", "缺少父目录"))?
        .to_path_buf();
    if norm.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(FsError::new("invalid_path", "路径不能包含 .."));
    }
    Ok((parent, leaf))
}

/// Exact snapshot of an arbitrary directory tree (no symlink following).
pub fn tree_snapshot(path: &Path) -> Result<TreeSnapshot, FsError> {
    tree_snapshot_cancellable(path, None)
}

/// Exact snapshot with an optional cancellation check (checked per directory
/// and per entry so long traversals abort promptly).
pub fn tree_snapshot_cancellable(
    path: &Path,
    cancel: Option<&dyn Fn() -> bool>,
) -> Result<TreeSnapshot, FsError> {
    let (parent_path, leaf) = split_absolute(path)?;
    let parent_fd = crate::fs_safety::open_dir_chain(&parent_path)?;
    let leaf_fd = open_child(&parent_fd, &leaf, true)?;
    snapshot_from_fd(&leaf_fd, cancel)
}

fn count_entries(fd: &OwnedFd) -> Result<usize, FsError> {
    let mut dir = Dir::read_from(fd).map_err(map_errno)?;
    let mut n = 0usize;
    loop {
        match dir.next() {
            None => return Ok(n),
            Some(Err(e)) => return Err(map_errno(e)),
            Some(Ok(entry)) => {
                let raw = entry.file_name().to_bytes();
                if raw != b"." && raw != b".." {
                    n += 1;
                }
            }
        }
    }
}

struct DeleteAccum {
    freed: u64,
    shared: u64,
    files_deleted: u64,
    symlinks_deleted: u64,
}

fn identity_matches_entry(entry: &TreeEntry, st: &Stat) -> bool {
    let kind_ok = match entry.kind.as_str() {
        "file" => is_regular(st),
        "dir" => is_dir(st),
        "symlink" => is_symlink(st),
        _ => false,
    };
    // Reference count (nlink) is intentionally excluded: deleting a sibling
    // hardlink (e.g. an incremental cache file linked into deps/) changes it
    // while the inode, content timestamp and blocks stay identical. Freed-space
    // accounting below reads the live nlink at unlink time instead.
    if !kind_ok
        || dev_of(st) != entry.dev
        || ino_of(st) != entry.ino
        || mtime_ns(st) != entry.mtime_ns
    {
        return false;
    }
    if entry.kind == "file" {
        // File content evidence is exact. Directory/symlink size and block
        // counts are filesystem allocation metadata not persisted by the
        // index; identity + mtime still detect replacement or entry changes.
        st.st_size.max(0) as u64 == entry.size && blocks_of(st) == entry.blocks
    } else {
        true
    }
}

/// Compare snapshots while tolerating hardlink reference-count changes caused
/// by deleting a sibling link in another selected cleanup unit. All identity,
/// type, size, mtime and block-count fields still must match exactly.
pub fn tree_snapshots_match(current: &TreeSnapshot, planned: &TreeSnapshot) -> bool {
    if current.dev != planned.dev
        || current.ino != planned.ino
        || current.dir_mtime_ns != planned.dir_mtime_ns
        || current.entries.len() != planned.entries.len()
    {
        return false;
    }
    for (a, b) in current.entries.iter().zip(planned.entries.iter()) {
        if a.rel_path != b.rel_path
            || a.kind != b.kind
            || a.dev != b.dev
            || a.ino != b.ino
        {
            return false;
        }
        if a.kind == "file" {
            if a.size != b.size || a.mtime_ns != b.mtime_ns || a.blocks != b.blocks {
                return false;
            }
        } else if a.mtime_ns != b.mtime_ns {
            // Directory/symlink size and block counts depend on filesystem
            // allocation and are not stored in the persistent index; identity
            // plus modification time still detects replacement/content change.
            return false;
        }
    }
    true
}

fn remove_children(
    dir_fd: &OwnedFd,
    prefix: &str,
    children: &BTreeMap<String, Vec<&TreeEntry>>,
    cancel: &dyn Fn() -> bool,
    acc: &mut DeleteAccum,
) -> Result<(), DeleteOutcome> {
    let Some(entries) = children.get(prefix) else {
        return Ok(());
    };
    if cancel() {
        return Err(DeleteOutcome {
            status: if acc.files_deleted == 0 && acc.symlinks_deleted == 0 {
                OutcomeStatus::Cancelled
            } else {
                OutcomeStatus::PartiallyCompleted
            },
            reason_code: Some("CANCELLED".to_string()),
            reason: Some("清理已取消".to_string()),
            freed_bytes: acc.freed,
            shared_hardlink_bytes: acc.shared,
            files_deleted: acc.files_deleted + acc.symlinks_deleted,
            files_remaining: 0,
            cancelled: true,
        });
    }
    let expected_len = entries.len();
    let actual = count_entries(dir_fd).map_err(|e| DeleteOutcome {
        status: OutcomeStatus::Failed,
        reason_code: Some("FAILED".to_string()),
        reason: Some(format!("无法读取目录: {}", e.message)),
        freed_bytes: acc.freed,
        shared_hardlink_bytes: acc.shared,
        files_deleted: acc.files_deleted + acc.symlinks_deleted,
        files_remaining: 0,
        cancelled: false,
    })?;
    if actual != expected_len {
        return Err(DeleteOutcome {
            status: if acc.files_deleted + acc.symlinks_deleted == 0 {
                OutcomeStatus::Skipped
            } else {
                OutcomeStatus::PartiallyCompleted
            },
            reason_code: Some("DIR_CHANGED".to_string()),
            reason: Some("目录内容与计划快照不一致".to_string()),
            freed_bytes: acc.freed,
            shared_hardlink_bytes: acc.shared,
            files_deleted: acc.files_deleted + acc.symlinks_deleted,
            files_remaining: actual as u64,
            cancelled: false,
        });
    }
    for entry in entries {
        if cancel() {
            return Err(DeleteOutcome {
                status: OutcomeStatus::PartiallyCompleted,
                reason_code: Some("CANCELLED".to_string()),
                reason: Some("清理被取消，已删除的文件不会恢复".to_string()),
                freed_bytes: acc.freed,
                shared_hardlink_bytes: acc.shared,
                files_deleted: acc.files_deleted + acc.symlinks_deleted,
                files_remaining: 0,
                cancelled: true,
            });
        }
        let rel = &entry.rel_path;
        let (parent_rel, name) = match rel.rsplit_once('/') {
            Some((p, n)) => (p, n),
            None => ("", rel.as_str()),
        };
        if parent_rel != prefix {
            return Err(DeleteOutcome {
                status: OutcomeStatus::Failed,
                reason_code: Some("INTERNAL".to_string()),
                reason: Some("快照层级不一致".to_string()),
                freed_bytes: acc.freed,
                shared_hardlink_bytes: acc.shared,
                files_deleted: acc.files_deleted + acc.symlinks_deleted,
                files_remaining: 0,
                cancelled: false,
            });
        }
        let name_os = OsStr::new(name);
        let st = match fs::statat(dir_fd, name_os, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(e) => {
                return Err(DeleteOutcome {
                    status: OutcomeStatus::PartiallyCompleted,
                    reason_code: Some("DIR_CHANGED".to_string()),
                    reason: Some(format!("对象已消失或无法读取: {e}")),
                    freed_bytes: acc.freed,
                    shared_hardlink_bytes: acc.shared,
                    files_deleted: acc.files_deleted + acc.symlinks_deleted,
                    files_remaining: 0,
                    cancelled: false,
                });
            }
        };
        if !identity_matches_entry(entry, &st) {
            return Err(DeleteOutcome {
                status: OutcomeStatus::PartiallyCompleted,
                reason_code: Some("DIR_CHANGED".to_string()),
                reason: Some("目录内容在删除前发生变化，已中止".to_string()),
                freed_bytes: acc.freed,
                shared_hardlink_bytes: acc.shared,
                files_deleted: acc.files_deleted + acc.symlinks_deleted,
                files_remaining: 0,
                cancelled: false,
            });
        }
        if entry.kind == "dir" {
            let child_fd = open_child(dir_fd, name_os, true).map_err(|e| DeleteOutcome {
                status: OutcomeStatus::Failed,
                reason_code: Some("FAILED".to_string()),
                reason: Some(format!("无法打开子目录 {}: {}", entry.rel_path, e.message)),
                freed_bytes: acc.freed,
                shared_hardlink_bytes: acc.shared,
                files_deleted: acc.files_deleted + acc.symlinks_deleted,
                files_remaining: 0,
                cancelled: false,
            })?;
            let child_stat = fs::fstat(&child_fd).map_err(|e| DeleteOutcome {
                status: OutcomeStatus::Failed,
                reason_code: Some("FAILED".to_string()),
                reason: Some(format!("无法复核子目录 {}: {e}", entry.rel_path)),
                freed_bytes: acc.freed,
                shared_hardlink_bytes: acc.shared,
                files_deleted: acc.files_deleted + acc.symlinks_deleted,
                files_remaining: 0,
                cancelled: false,
            })?;
            if !identity_matches_entry(entry, &child_stat) {
                return Err(DeleteOutcome {
                    status: OutcomeStatus::PartiallyCompleted,
                    reason_code: Some("DIR_CHANGED".to_string()),
                    reason: Some("子目录身份已变化".to_string()),
                    freed_bytes: acc.freed,
                    shared_hardlink_bytes: acc.shared,
                    files_deleted: acc.files_deleted + acc.symlinks_deleted,
                    files_remaining: 0,
                    cancelled: false,
                });
            }
            remove_children(&child_fd, &entry.rel_path, children, cancel, acc)?;
            if count_entries(&child_fd).unwrap_or(1) != 0 {
                return Err(DeleteOutcome {
                    status: OutcomeStatus::PartiallyCompleted,
                    reason_code: Some("DIR_CHANGED".to_string()),
                    reason: Some("删除期间目录中出现新文件".to_string()),
                    freed_bytes: acc.freed,
                    shared_hardlink_bytes: acc.shared,
                    files_deleted: acc.files_deleted + acc.symlinks_deleted,
                    files_remaining: 1,
                    cancelled: false,
                });
            }
            drop(child_fd);
            match fs::statat(dir_fd, name_os, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(now)
                    if is_dir(&now) && dev_of(&now) == entry.dev && ino_of(&now) == entry.ino => {}
                _ => {
                    return Err(DeleteOutcome {
                        status: OutcomeStatus::PartiallyCompleted,
                        reason_code: Some("DIR_CHANGED".to_string()),
                        reason: Some("子目录在移除前被替换".to_string()),
                        freed_bytes: acc.freed,
                        shared_hardlink_bytes: acc.shared,
                        files_deleted: acc.files_deleted + acc.symlinks_deleted,
                        files_remaining: 0,
                        cancelled: false,
                    });
                }
            }
            match fs::unlinkat(dir_fd, name_os, AtFlags::REMOVEDIR) {
                Ok(()) => {}
                Err(Errno::NOTEMPTY) | Err(Errno::EXIST) => {
                    return Err(DeleteOutcome {
                        status: OutcomeStatus::PartiallyCompleted,
                        reason_code: Some("DIR_CHANGED".to_string()),
                        reason: Some("删除期间子目录中出现新文件".to_string()),
                        freed_bytes: acc.freed,
                        shared_hardlink_bytes: acc.shared,
                        files_deleted: acc.files_deleted + acc.symlinks_deleted,
                        files_remaining: 1,
                        cancelled: false,
                    });
                }
                Err(e) if e == Errno::ACCESS || e == Errno::PERM => {
                    return Err(DeleteOutcome {
                        status: OutcomeStatus::PartiallyCompleted,
                        reason_code: Some("PERMISSION_DENIED".to_string()),
                        reason: Some("没有权限移除目录".to_string()),
                        freed_bytes: acc.freed,
                        shared_hardlink_bytes: acc.shared,
                        files_deleted: acc.files_deleted + acc.symlinks_deleted,
                        files_remaining: 1,
                        cancelled: false,
                    });
                }
                Err(e) => {
                    return Err(DeleteOutcome {
                        status: OutcomeStatus::PartiallyCompleted,
                        reason_code: Some("FAILED".to_string()),
                        reason: Some(format!("移除目录失败: {e}")),
                        freed_bytes: acc.freed,
                        shared_hardlink_bytes: acc.shared,
                        files_deleted: acc.files_deleted + acc.symlinks_deleted,
                        files_remaining: 1,
                        cancelled: false,
                    });
                }
            }
        } else {
            match fs::unlinkat(dir_fd, name_os, AtFlags::empty()) {
                Ok(()) => {
                    if entry.kind == "file" {
                        acc.files_deleted += 1;
                        let blocks = entry.blocks.saturating_mul(512);
                        // Use the live reference count: another selected unit
                        // may already have removed its hardlink, or an external
                        // link may have been added after the snapshot.
                        if nlink_of(&st) <= 1 {
                            acc.freed = acc.freed.saturating_add(blocks);
                        } else {
                            acc.shared = acc.shared.saturating_add(blocks);
                        }
                    } else {
                        acc.symlinks_deleted += 1;
                    }
                }
                Err(e) if e == Errno::NOENT => {
                    return Err(DeleteOutcome {
                        status: OutcomeStatus::PartiallyCompleted,
                        reason_code: Some("DIR_CHANGED".to_string()),
                        reason: Some("对象在删除时消失".to_string()),
                        freed_bytes: acc.freed,
                        shared_hardlink_bytes: acc.shared,
                        files_deleted: acc.files_deleted + acc.symlinks_deleted,
                        files_remaining: 0,
                        cancelled: false,
                    });
                }
                Err(e) if e == Errno::ACCESS || e == Errno::PERM => {
                    return Err(DeleteOutcome {
                        status: OutcomeStatus::PartiallyCompleted,
                        reason_code: Some("PERMISSION_DENIED".to_string()),
                        reason: Some("没有权限删除文件".to_string()),
                        freed_bytes: acc.freed,
                        shared_hardlink_bytes: acc.shared,
                        files_deleted: acc.files_deleted + acc.symlinks_deleted,
                        files_remaining: 0,
                        cancelled: false,
                    });
                }
                Err(e) => {
                    return Err(DeleteOutcome {
                        status: OutcomeStatus::PartiallyCompleted,
                        reason_code: Some("FAILED".to_string()),
                        reason: Some(format!("删除文件失败: {e}")),
                        freed_bytes: acc.freed,
                        shared_hardlink_bytes: acc.shared,
                        files_deleted: acc.files_deleted + acc.symlinks_deleted,
                        files_remaining: 0,
                        cancelled: false,
                    });
                }
            }
        }
    }
    Ok(())
}

/// Delete only the selected top-level entries of a root directory while the
/// root's exact snapshot still matches the plan. Every selected top-level
/// directory is removed with its entire planned snapshot subtree; unselected
/// entries (unknown/user files) are left untouched in the root directory.
pub fn delete_selected_entries(
    root_path: &Path,
    snapshot: &TreeSnapshot,
    selected: &BTreeSet<String>,
    cancel: &dyn Fn() -> bool,
) -> DeleteOutcome {
    let selected_files: u64 = snapshot
        .entries
        .iter()
        .filter(|e| {
            let top = e.rel_path.split('/').next().unwrap_or("");
            selected.contains(top) && (e.kind == "file" || e.kind == "symlink")
        })
        .count() as u64;
    let skipped = |code: &str, reason: String, status: OutcomeStatus| DeleteOutcome {
        status,
        reason_code: Some(code.to_string()),
        reason: Some(reason),
        freed_bytes: 0,
        shared_hardlink_bytes: 0,
        files_deleted: 0,
        files_remaining: selected_files,
        cancelled: status == OutcomeStatus::Cancelled,
    };
    if cancel() {
        return skipped("CANCELLED", "已取消".to_string(), OutcomeStatus::Cancelled);
    }
    if selected.is_empty() {
        return skipped(
            "DIR_CHANGED",
            "没有选择任何条目".to_string(),
            OutcomeStatus::Skipped,
        );
    }
    for name in selected {
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return skipped(
                "DIR_CHANGED",
                "计划条目路径非法".to_string(),
                OutcomeStatus::Skipped,
            );
        }
        if !snapshot.entries.iter().any(|e| e.rel_path == *name) {
            return skipped(
                "DIR_CHANGED",
                format!("计划条目不在目标快照中: {name}"),
                OutcomeStatus::Skipped,
            );
        }
    }
    let (parent_path, leaf) = match split_absolute(root_path) {
        Ok(v) => v,
        Err(e) => {
            return skipped(
                "DIR_CHANGED",
                format!("目标路径无效: {}", e.message),
                OutcomeStatus::Skipped,
            )
        }
    };
    let parent_fd = match crate::fs_safety::open_dir_chain(&parent_path) {
        Ok(fd) => fd,
        Err(e) => {
            let blocked = e.kind == "permission_denied";
            return skipped(
                if blocked {
                    "PERMISSION_DENIED"
                } else {
                    "DIR_CHANGED"
                },
                format!("无法打开父目录: {}", e.message),
                if blocked {
                    OutcomeStatus::Blocked
                } else {
                    OutcomeStatus::Skipped
                },
            );
        }
    };
    let leaf_fd = match open_child(&parent_fd, &leaf, true) {
        Ok(fd) => fd,
        Err(e) => {
            let blocked = e.kind == "permission_denied";
            return skipped(
                if blocked {
                    "PERMISSION_DENIED"
                } else {
                    "DIR_CHANGED"
                },
                format!("目标不存在或类型已变化: {}", e.message),
                if blocked {
                    OutcomeStatus::Blocked
                } else {
                    OutcomeStatus::Skipped
                },
            );
        }
    };
    let current = match snapshot_from_fd(&leaf_fd, Some(cancel)) {
        Ok(s) => s,
        Err(e) => {
            if e.kind == "cancelled" {
                return skipped("CANCELLED", "已取消".to_string(), OutcomeStatus::Cancelled);
            }
            return skipped(
                "DIR_CHANGED",
                format!("无法复核目标内容: {}", e.message),
                OutcomeStatus::Skipped,
            );
        }
    };
    if !tree_snapshots_match(&current, snapshot) {
        return skipped(
            "DIR_CHANGED",
            "目标内容与计划快照不一致".to_string(),
            OutcomeStatus::Skipped,
        );
    }

    let mut children: BTreeMap<String, Vec<&TreeEntry>> = BTreeMap::new();
    for entry in &snapshot.entries {
        let parent = entry
            .rel_path
            .rsplit_once('/')
            .map(|(p, _)| p.to_string())
            .unwrap_or_default();
        children.entry(parent).or_default().push(entry);
    }
    let mut acc = DeleteAccum {
        freed: 0,
        shared: 0,
        files_deleted: 0,
        symlinks_deleted: 0,
    };
    let mk = |acc: &DeleteAccum,
              status: OutcomeStatus,
              code: &str,
              reason: String,
              remaining: u64,
              cancelled: bool|
     -> DeleteOutcome {
        DeleteOutcome {
            status,
            reason_code: Some(code.to_string()),
            reason: Some(reason),
            freed_bytes: acc.freed,
            shared_hardlink_bytes: acc.shared,
            files_deleted: acc.files_deleted + acc.symlinks_deleted,
            files_remaining: remaining,
            cancelled,
        }
    };
    fn remaining_of(acc: &DeleteAccum, selected_files: u64) -> u64 {
        selected_files.saturating_sub(acc.files_deleted + acc.symlinks_deleted)
    }
    fn partial_or_skip(acc: &DeleteAccum) -> OutcomeStatus {
        if acc.files_deleted + acc.symlinks_deleted == 0 {
            OutcomeStatus::Skipped
        } else {
            OutcomeStatus::PartiallyCompleted
        }
    }
    let mut top_entries: Vec<&TreeEntry> = snapshot
        .entries
        .iter()
        .filter(|e| !e.rel_path.contains('/') && selected.contains(&e.rel_path))
        .collect();
    top_entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    for entry in top_entries {
        if cancel() {
            let status = if acc.files_deleted + acc.symlinks_deleted == 0 {
                OutcomeStatus::Cancelled
            } else {
                OutcomeStatus::PartiallyCompleted
            };
            return mk(
                &acc,
                status,
                "CANCELLED",
                "清理已取消".to_string(),
                remaining_of(&acc, selected_files),
                true,
            );
        }
        let name_os = OsStr::new(&entry.rel_path);
        let st = match fs::statat(&leaf_fd, name_os, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(e) => {
                return mk(
                    &acc,
                    partial_or_skip(&acc),
                    "DIR_CHANGED",
                    format!("对象已消失或无法读取: {e}"),
                    remaining_of(&acc, selected_files),
                    false,
                )
            }
        };
        if !identity_matches_entry(entry, &st) {
            return mk(
                &acc,
                partial_or_skip(&acc),
                "DIR_CHANGED",
                "对象在删除前发生变化，已中止".to_string(),
                remaining_of(&acc, selected_files),
                false,
            );
        }
        if entry.kind == "dir" {
            let child_fd = match open_child(&leaf_fd, name_os, true) {
                Ok(fd) => fd,
                Err(e) => {
                    return mk(
                        &acc,
                        OutcomeStatus::Failed,
                        "FAILED",
                        format!("无法打开子目录 {}: {}", entry.rel_path, e.message),
                        remaining_of(&acc, selected_files),
                        false,
                    )
                }
            };
            let child_stat = match fs::fstat(&child_fd) {
                Ok(st) => st,
                Err(e) => {
                    return mk(
                        &acc,
                        OutcomeStatus::Failed,
                        "FAILED",
                        format!("无法复核子目录 {}: {e}", entry.rel_path),
                        remaining_of(&acc, selected_files),
                        false,
                    )
                }
            };
            if !identity_matches_entry(entry, &child_stat) {
                return mk(
                    &acc,
                    partial_or_skip(&acc),
                    "DIR_CHANGED",
                    "子目录身份已变化".to_string(),
                    remaining_of(&acc, selected_files),
                    false,
                );
            }
            let expected_children = children.get(&entry.rel_path).map(|v| v.len()).unwrap_or(0);
            if count_entries(&child_fd).unwrap_or(usize::MAX) != expected_children {
                return mk(
                    &acc,
                    partial_or_skip(&acc),
                    "DIR_CHANGED",
                    "子目录内容与计划快照不一致".to_string(),
                    remaining_of(&acc, selected_files),
                    false,
                );
            }
            if let Err(failure) =
                remove_children(&child_fd, &entry.rel_path, &children, cancel, &mut acc)
            {
                let remaining = remaining_of(&acc, selected_files);
                return DeleteOutcome {
                    status: failure.status,
                    reason_code: failure.reason_code,
                    reason: failure.reason,
                    freed_bytes: acc.freed,
                    shared_hardlink_bytes: acc.shared,
                    files_deleted: acc.files_deleted + acc.symlinks_deleted,
                    files_remaining: remaining,
                    cancelled: failure.cancelled,
                };
            }
            if count_entries(&child_fd).unwrap_or(1) != 0 {
                return mk(
                    &acc,
                    partial_or_skip(&acc),
                    "DIR_CHANGED",
                    "删除期间目录中出现新文件".to_string(),
                    remaining_of(&acc, selected_files),
                    false,
                );
            }
            drop(child_fd);
            match fs::statat(&leaf_fd, name_os, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(now)
                    if is_dir(&now) && dev_of(&now) == entry.dev && ino_of(&now) == entry.ino => {}
                _ => {
                    return mk(
                        &acc,
                        partial_or_skip(&acc),
                        "DIR_CHANGED",
                        "子目录在移除前被替换".to_string(),
                        remaining_of(&acc, selected_files),
                        false,
                    )
                }
            }
            match fs::unlinkat(&leaf_fd, name_os, AtFlags::REMOVEDIR) {
                Ok(()) => {}
                Err(Errno::NOTEMPTY) | Err(Errno::EXIST) => {
                    return mk(
                        &acc,
                        partial_or_skip(&acc),
                        "DIR_CHANGED",
                        "删除期间子目录中出现新文件".to_string(),
                        remaining_of(&acc, selected_files),
                        false,
                    )
                }
                Err(e) if e == Errno::ACCESS || e == Errno::PERM => {
                    return mk(
                        &acc,
                        partial_or_skip(&acc),
                        "PERMISSION_DENIED",
                        "没有权限移除目录".to_string(),
                        remaining_of(&acc, selected_files),
                        false,
                    )
                }
                Err(e) => {
                    return mk(
                        &acc,
                        partial_or_skip(&acc),
                        "FAILED",
                        format!("移除目录失败: {e}"),
                        remaining_of(&acc, selected_files),
                        false,
                    )
                }
            }
        } else {
            match fs::unlinkat(&leaf_fd, name_os, AtFlags::empty()) {
                Ok(()) => {
                    if entry.kind == "file" {
                        acc.files_deleted += 1;
                        let blocks = entry.blocks.saturating_mul(512);
                        if nlink_of(&st) <= 1 {
                            acc.freed = acc.freed.saturating_add(blocks);
                        } else {
                            acc.shared = acc.shared.saturating_add(blocks);
                        }
                    } else {
                        acc.symlinks_deleted += 1;
                    }
                }
                Err(e) if e == Errno::NOENT => {
                    return mk(
                        &acc,
                        partial_or_skip(&acc),
                        "DIR_CHANGED",
                        "对象在删除时消失".to_string(),
                        remaining_of(&acc, selected_files),
                        false,
                    )
                }
                Err(e) if e == Errno::ACCESS || e == Errno::PERM => {
                    return mk(
                        &acc,
                        partial_or_skip(&acc),
                        "PERMISSION_DENIED",
                        "没有权限删除文件".to_string(),
                        remaining_of(&acc, selected_files),
                        false,
                    )
                }
                Err(e) => {
                    return mk(
                        &acc,
                        partial_or_skip(&acc),
                        "FAILED",
                        format!("删除文件失败: {e}"),
                        remaining_of(&acc, selected_files),
                        false,
                    )
                }
            }
        }
    }
    let deleted = acc.files_deleted + acc.symlinks_deleted;
    DeleteOutcome {
        status: OutcomeStatus::Completed,
        reason_code: Some("COMPLETED".to_string()),
        reason: Some(format!("已清理 {deleted} 个文件")),
        freed_bytes: acc.freed,
        shared_hardlink_bytes: acc.shared,
        files_deleted: deleted,
        files_remaining: selected_files.saturating_sub(deleted),
        cancelled: false,
    }
}

/// Delete a tree only if its identity and exact snapshot still match.
pub fn delete_tree(
    root_path: &Path,
    snapshot: &TreeSnapshot,
    cancel: &dyn Fn() -> bool,
) -> DeleteOutcome {
    if cancel() {
        return DeleteOutcome {
            status: OutcomeStatus::Cancelled,
            reason_code: Some("CANCELLED".to_string()),
            reason: Some("已取消".to_string()),
            freed_bytes: 0,
            shared_hardlink_bytes: 0,
            files_deleted: 0,
            files_remaining: snapshot.files + snapshot.symlinks,
            cancelled: true,
        };
    }
    let (parent_path, leaf) = match split_absolute(root_path) {
        Ok(v) => v,
        Err(e) => {
            return DeleteOutcome {
                status: OutcomeStatus::Skipped,
                reason_code: Some("DIR_CHANGED".to_string()),
                reason: Some(format!("目标路径无效: {}", e.message)),
                freed_bytes: 0,
                shared_hardlink_bytes: 0,
                files_deleted: 0,
                files_remaining: 0,
                cancelled: false,
            };
        }
    };
    let parent_fd = match crate::fs_safety::open_dir_chain(&parent_path) {
        Ok(fd) => fd,
        Err(e) => {
            let status = if e.kind == "permission_denied" {
                OutcomeStatus::Blocked
            } else {
                OutcomeStatus::Skipped
            };
            return DeleteOutcome {
                status,
                reason_code: Some(if e.kind == "permission_denied" {
                    "PERMISSION_DENIED".to_string()
                } else {
                    "DIR_CHANGED".to_string()
                }),
                reason: Some(format!("无法打开父目录: {}", e.message)),
                freed_bytes: 0,
                shared_hardlink_bytes: 0,
                files_deleted: 0,
                files_remaining: 0,
                cancelled: false,
            };
        }
    };
    let leaf_fd = match open_child(&parent_fd, &leaf, true) {
        Ok(fd) => fd,
        Err(e) => {
            let status = if e.kind == "permission_denied" {
                OutcomeStatus::Blocked
            } else {
                OutcomeStatus::Skipped
            };
            return DeleteOutcome {
                status,
                reason_code: Some(if e.kind == "permission_denied" {
                    "PERMISSION_DENIED".to_string()
                } else {
                    "DIR_CHANGED".to_string()
                }),
                reason: Some(format!("目标不存在或类型已变化: {}", e.message)),
                freed_bytes: 0,
                shared_hardlink_bytes: 0,
                files_deleted: 0,
                files_remaining: 0,
                cancelled: false,
            };
        }
    };
    let current = match snapshot_from_fd(&leaf_fd, Some(cancel)) {
        Ok(s) => s,
        Err(e) => {
            let cancelled = e.kind == "cancelled";
            return DeleteOutcome {
                status: if cancelled {
                    OutcomeStatus::Cancelled
                } else {
                    OutcomeStatus::Skipped
                },
                reason_code: Some(if cancelled {
                    "CANCELLED".to_string()
                } else {
                    "DIR_CHANGED".to_string()
                }),
                reason: Some(if cancelled {
                    "已取消".to_string()
                } else {
                    format!("无法复核目标内容: {}", e.message)
                }),
                freed_bytes: 0,
                shared_hardlink_bytes: 0,
                files_deleted: 0,
                files_remaining: snapshot.files + snapshot.symlinks,
                cancelled,
            };
        }
    };
    if !tree_snapshots_match(&current, snapshot) {
        return DeleteOutcome {
            status: OutcomeStatus::Skipped,
            reason_code: Some("DIR_CHANGED".to_string()),
            reason: Some("目标内容与计划快照不一致".to_string()),
            freed_bytes: 0,
            shared_hardlink_bytes: 0,
            files_deleted: 0,
            files_remaining: current.files + current.symlinks,
            cancelled: false,
        };
    }

    let mut children: BTreeMap<String, Vec<&TreeEntry>> = BTreeMap::new();
    for entry in &snapshot.entries {
        let parent = entry
            .rel_path
            .rsplit_once('/')
            .map(|(p, _)| p.to_string())
            .unwrap_or_default();
        children.entry(parent).or_default().push(entry);
    }
    let mut acc = DeleteAccum {
        freed: 0,
        shared: 0,
        files_deleted: 0,
        symlinks_deleted: 0,
    };
    if let Err(mut failure) = remove_children(&leaf_fd, "", &children, cancel, &mut acc) {
        failure.freed_bytes = acc.freed;
        failure.shared_hardlink_bytes = acc.shared;
        let deleted = acc.files_deleted + acc.symlinks_deleted;
        failure.files_deleted = deleted;
        let total = snapshot.files + snapshot.symlinks;
        failure.files_remaining = total.saturating_sub(deleted);
        return failure;
    }
    if count_entries(&leaf_fd).unwrap_or(1) != 0 {
        return DeleteOutcome {
            status: OutcomeStatus::PartiallyCompleted,
            reason_code: Some("DIR_CHANGED".to_string()),
            reason: Some("删除期间目录中出现新文件，已保留".to_string()),
            freed_bytes: acc.freed,
            shared_hardlink_bytes: acc.shared,
            files_deleted: acc.files_deleted + acc.symlinks_deleted,
            files_remaining: 1,
            cancelled: false,
        };
    }
    drop(leaf_fd);
    // Re-check leaf identity immediately before rmdir via unlinkat.
    match fs::statat(&parent_fd, &leaf, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) if is_dir(&st) && ino_of(&st) == snapshot.ino && dev_of(&st) == snapshot.dev => {}
        _ => {
            return DeleteOutcome {
                status: OutcomeStatus::PartiallyCompleted,
                reason_code: Some("DIR_CHANGED".to_string()),
                reason: Some("目标目录在移除前被替换".to_string()),
                freed_bytes: acc.freed,
                shared_hardlink_bytes: acc.shared,
                files_deleted: acc.files_deleted + acc.symlinks_deleted,
                files_remaining: 0,
                cancelled: false,
            };
        }
    }
    match fs::unlinkat(&parent_fd, &leaf, AtFlags::REMOVEDIR) {
        Ok(()) => DeleteOutcome {
            status: OutcomeStatus::Completed,
            reason_code: Some("COMPLETED".to_string()),
            reason: Some("已清理".to_string()),
            freed_bytes: acc.freed,
            shared_hardlink_bytes: acc.shared,
            files_deleted: acc.files_deleted + acc.symlinks_deleted,
            files_remaining: 0,
            cancelled: false,
        },
        Err(Errno::NOTEMPTY) | Err(Errno::EXIST) => DeleteOutcome {
            status: OutcomeStatus::PartiallyCompleted,
            reason_code: Some("DIR_CHANGED".to_string()),
            reason: Some("删除期间目录中出现新文件，已保留".to_string()),
            freed_bytes: acc.freed,
            shared_hardlink_bytes: acc.shared,
            files_deleted: acc.files_deleted + acc.symlinks_deleted,
            files_remaining: 1,
            cancelled: false,
        },
        Err(e) if e == Errno::ACCESS || e == Errno::PERM => DeleteOutcome {
            status: OutcomeStatus::PartiallyCompleted,
            reason_code: Some("PERMISSION_DENIED".to_string()),
            reason: Some("没有权限移除目录".to_string()),
            freed_bytes: acc.freed,
            shared_hardlink_bytes: acc.shared,
            files_deleted: acc.files_deleted + acc.symlinks_deleted,
            files_remaining: 1,
            cancelled: false,
        },
        Err(e) => DeleteOutcome {
            status: OutcomeStatus::Failed,
            reason_code: Some("FAILED".to_string()),
            reason: Some(format!("移除目录失败: {e}")),
            freed_bytes: acc.freed,
            shared_hardlink_bytes: acc.shared,
            files_deleted: acc.files_deleted + acc.symlinks_deleted,
            files_remaining: 1,
            cancelled: false,
        },
    }
}
