//! Unix implementation of quarantine/restore/purge file operations.
//!
//! Every path component is opened from `/` with `O_NOFOLLOW | O_DIRECTORY`;
//! symlinks are never followed and the target identity is re-checked through
//! the already-open parent fd immediately before `renameat`/`unlinkat`.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use rustix::fd::OwnedFd;
use rustix::fs::{self, renameat_with, AtFlags, Mode, OFlags, RenameFlags, Stat};
use rustix::io::Errno;

use super::{CapturedMeta, PlanTarget, PurgeResult, QuarantineMove, RestoreMove};
use crate::fs_safety::{normalize_absolute, open_dir_chain, DeleteOutcome, FsError};
use crate::tree::{self, tree_snapshot, tree_snapshots_match, TreeSnapshot};
use crate::types::{FileIdentity, OutcomeStatus};

fn map_errno(err: Errno) -> FsError {
    let kind = match err {
        Errno::NOENT => "not_found",
        Errno::NOTDIR => "not_directory",
        Errno::LOOP => "symlink",
        Errno::ACCESS | Errno::PERM => "permission_denied",
        Errno::EXIST => "already_exists",
        Errno::XDEV => "cross_volume",
        _ => "io",
    };
    FsError::new(kind, err.to_string())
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

fn is_regular(stat: &Stat) -> bool {
    fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::RegularFile
}

fn is_dir(stat: &Stat) -> bool {
    fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::Directory
}

fn is_symlink(stat: &Stat) -> bool {
    fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::Symlink
}

fn kind_of(stat: &Stat) -> &'static str {
    if is_regular(stat) {
        "file"
    } else if is_dir(stat) {
        "dir"
    } else if is_symlink(stat) {
        "symlink"
    } else {
        "other"
    }
}

fn identity_from(stat: &Stat) -> FileIdentity {
    FileIdentity {
        dev: dev_of(stat),
        ino: ino_of(stat),
        ino_hi: 0,
        size: stat.st_size.max(0) as u64,
        mtime_ns: mtime_ns(stat),
        nlink: nlink_of(stat),
        blocks: blocks_of(stat),
        regular: is_regular(stat),
    }
}

fn validate_cstr(part: &OsStr) -> Result<&OsStr, FsError> {
    if part.as_bytes().contains(&0) {
        return Err(FsError::new("invalid_path", "路径包含 NUL"));
    }
    Ok(part)
}

fn open_child_dir(parent: &OwnedFd, name: &OsStr) -> Result<OwnedFd, FsError> {
    validate_cstr(name)?;
    fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(map_errno)
}

fn open_child_file_nofollow(parent: &OwnedFd, name: &OsStr) -> Result<OwnedFd, FsError> {
    validate_cstr(name)?;
    fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(map_errno)
}

fn stat_child(parent: &OwnedFd, name: &OsStr) -> Result<Stat, FsError> {
    validate_cstr(name)?;
    fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(map_errno)
}

fn split_absolute(path: &Path) -> Result<(PathBuf, OsString), FsError> {
    let norm = normalize_absolute(path).map_err(|m| FsError::new("invalid_path", m))?;
    let leaf = norm
        .file_name()
        .ok_or_else(|| FsError::new("invalid_path", "目标路径缺少文件名"))?
        .to_os_string();
    validate_cstr(&leaf)?;
    if leaf == "." || leaf == ".." {
        return Err(FsError::new("invalid_path", "非法文件名"));
    }
    let parent = norm
        .parent()
        .map(|p| p.to_path_buf())
        .ok_or_else(|| FsError::new("invalid_path", "目标路径缺少父目录"))?;
    Ok((parent, leaf))
}

/// Resolve the parent chain by opening it component-wise without following
/// symlinks and return the canonical path plus the parent fd.
fn open_parent_of(path: &Path) -> Result<(PathBuf, OsString, OwnedFd), FsError> {
    let (parent, leaf) = split_absolute(path)?;
    // `open_dir_chain` itself refuses any symlink component, so failures are
    // reported instead of silently following. Callers pass canonical paths.
    let fd = open_dir_chain(&parent)?;
    Ok((parent, leaf, fd))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn stat_abs_nofollow_chain(path: &Path) -> Result<(Stat, PathBuf, OsString, OwnedFd), FsError> {
    let (parent, leaf, fd) = open_parent_of(path)?;
    let st = stat_child(&fd, &leaf)?;
    Ok((st, parent, leaf, fd))
}

/// Capture an exact identity snapshot (and content snapshot for directories)
/// of a regular file or directory. Symlinks and special files are rejected.
pub fn capture_target(path: &Path) -> Result<(PlanTarget, CapturedMeta), FsError> {
    crate::access::record_security_verification(crate::access::ScanConsumer::Verification);
    let norm = normalize_absolute(path).map_err(|m| FsError::new("invalid_path", m))?;
    // Resolve ancestor symlinks once so subsequent fd-chain opens work for
    // roots such as macOS `/var/folders` -> `/private/var/folders` and /tmp.
    let file_name = norm
        .file_name()
        .ok_or_else(|| FsError::new("invalid_path", "目标路径缺少文件名"))?
        .to_os_string();
    let parent = norm
        .parent()
        .ok_or_else(|| FsError::new("invalid_path", "目标路径缺少父目录"))?;
    let canon_parent =
        std::fs::canonicalize(parent).map_err(|e| FsError::new("not_found", e.to_string()))?;
    let canon = canon_parent.join(&file_name);
    if canon.to_str().is_none() {
        return Err(FsError::new(
            "invalid_path",
            "路径包含无法可靠表示的非 UTF-8 字节",
        ));
    }
    let (st, _p, _leaf, _fd) = stat_abs_nofollow_chain(&canon)?;
    match kind_of(&st) {
        "file" => {
            let identity = identity_from(&st);
            let meta = CapturedMeta {
                allocated_bytes: identity.blocks.saturating_mul(512),
                logical_bytes: identity.size,
                files: 1,
                dirs: 0,
            };
            Ok((
                PlanTarget {
                    path: canon.to_string_lossy().into_owned(),
                    kind: "file".to_string(),
                    identity,
                    tree: None,
                },
                meta,
            ))
        }
        "dir" => {
            let tree = tree_snapshot(&canon)?;
            let identity = FileIdentity {
                dev: dev_of(&st),
                ino: ino_of(&st),
                ino_hi: 0,
                size: 0,
                mtime_ns: tree.dir_mtime_ns,
                nlink: nlink_of(&st),
                blocks: 0,
                regular: false,
            };
            let dirs = tree.entries.iter().filter(|e| e.kind == "dir").count() as u64;
            let meta = CapturedMeta {
                allocated_bytes: tree.allocated_bytes,
                logical_bytes: tree.logical_bytes,
                files: tree.files + tree.symlinks,
                dirs,
            };
            Ok((
                PlanTarget {
                    path: canon.to_string_lossy().into_owned(),
                    kind: "dir".to_string(),
                    identity,
                    tree: Some(tree),
                },
                meta,
            ))
        }
        "symlink" => Err(FsError::new(
            "symlink_not_allowed",
            "符号链接不能作为隔离或清理目标",
        )),
        _ => Err(FsError::new(
            "unsupported_kind",
            "仅支持普通文件与目录作为目标",
        )),
    }
}

pub fn stat_target_identity(path: &Path) -> Option<FileIdentity> {
    let norm = normalize_absolute(path).ok()?;
    let parent = norm.parent()?;
    let leaf = norm.file_name()?;
    let canon_parent = std::fs::canonicalize(parent).ok()?;
    let fd = open_dir_chain(&canon_parent).ok()?;
    let st = stat_child(&fd, leaf).ok()?;
    Some(identity_from(&st))
}

pub fn verify_target(target: &PlanTarget) -> Result<(), FsError> {
    crate::access::record_security_verification(crate::access::ScanConsumer::Verification);
    let path = Path::new(&target.path);
    let norm = normalize_absolute(path).map_err(|m| FsError::new("invalid_path", m))?;
    if norm.to_string_lossy() != target.path {
        return Err(FsError::new("changed", "目标路径已变化"));
    }
    let (st, _parent, _leaf, _fd) = stat_abs_nofollow_chain(&norm).map_err(|e| {
        if e.kind == "not_found" {
            FsError::new("changed", "目标不存在或已被移动")
        } else {
            e
        }
    })?;
    if kind_of(&st) != target.kind {
        return Err(FsError::new("changed", "目标类型已变化"));
    }
    if dev_of(&st) != target.identity.dev || ino_of(&st) != target.identity.ino {
        return Err(FsError::new("changed", "目标文件身份已变化"));
    }
    if target.kind == "file" {
        if stat_fields_changed(&st, &target.identity) {
            return Err(FsError::new("changed", "目标内容已变化"));
        }
        return Ok(());
    }
    let planned = target
        .tree
        .as_ref()
        .ok_or_else(|| FsError::new("changed", "目录快照缺失"))?;
    let current = tree_snapshot(&norm).map_err(|e| {
        if e.kind == "not_found" {
            FsError::new("changed", "目标目录不存在或已被移动")
        } else {
            e
        }
    })?;
    if !tree_snapshots_match(&current, planned) {
        return Err(FsError::new("changed", "目标目录内容已变化"));
    }
    Ok(())
}

fn stat_fields_changed(st: &Stat, planned: &FileIdentity) -> bool {
    stat_size(st) != planned.size
        || mtime_ns(st) != planned.mtime_ns
        || blocks_of(st) != planned.blocks
}

fn stat_size(stat: &Stat) -> u64 {
    stat.st_size.max(0) as u64
}

/// Move `embedded` parent dirs under `base_fd` (creating 0700 dirs when
/// missing) with `O_NOFOLLOW`; returns the opened directory fd.
fn open_or_create_subdirs(base_fd: &OwnedFd, parts: &[&str]) -> Result<OwnedFd, FsError> {
    let mut cur = rustix::io::dup(base_fd).map_err(map_errno)?;
    for part in parts {
        if !valid_id(part) {
            return Err(FsError::new("invalid_path", "隔离目录标识非法"));
        }
        let name = OsStr::new(part);
        match open_child_dir(&cur, name) {
            Ok(fd) => cur = fd,
            Err(e) if e.kind == "not_found" => {
                fs::mkdirat(&cur, name, Mode::from_raw_mode(0o700)).map_err(map_errno)?;
                cur = open_child_dir(&cur, name)?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(cur)
}

pub fn quarantine_move(
    original: &Path,
    quarantine_root: &Path,
    plan_id: &str,
    entry_id: &str,
    expected: &PlanTarget,
) -> Result<QuarantineMove, FsError> {
    if !valid_id(plan_id) || !valid_id(entry_id) {
        return Err(FsError::new("invalid_path", "隔离标识非法"));
    }
    let norm = normalize_absolute(original).map_err(|m| FsError::new("invalid_path", m))?;
    // Canonicalize ancestors (target itself is opened with O_NOFOLLOW).
    let parent = norm
        .parent()
        .ok_or_else(|| FsError::new("invalid_path", "目标路径缺少父目录"))?;
    let canon_parent =
        std::fs::canonicalize(parent).map_err(|_| FsError::new("changed", "目标父目录不存在"))?;
    let canon = canon_parent.join(
        norm.file_name()
            .ok_or_else(|| FsError::new("invalid_path", "目标路径缺少文件名"))?,
    );
    if canon.to_str().is_none() || canon.to_string_lossy() != expected.path {
        return Err(FsError::new("changed", "目标路径与计划快照不一致"));
    }
    // Verify identity through the fd we will rename from.
    let source_fd = open_dir_chain(&canon_parent)?;
    let leaf = canon
        .file_name()
        .ok_or_else(|| FsError::new("invalid_path", "缺少文件名"))?
        .to_os_string();
    validate_cstr(&leaf)?;
    let st = stat_child(&source_fd, &leaf).map_err(|e| {
        if e.kind == "not_found" {
            FsError::new("changed", "目标不存在或已被移动")
        } else {
            e
        }
    })?;
    if kind_of(&st) != expected.kind
        || dev_of(&st) != expected.identity.dev
        || ino_of(&st) != expected.identity.ino
    {
        return Err(FsError::new("changed", "目标文件身份已变化"));
    }
    if expected.kind == "file" && stat_fields_changed(&st, &expected.identity) {
        return Err(FsError::new("changed", "目标内容已变化"));
    }
    if expected.kind == "dir" {
        let planned = expected
            .tree
            .as_ref()
            .ok_or_else(|| FsError::new("changed", "目录快照缺失"))?;
        let current =
            tree_snapshot(&canon).map_err(|_| FsError::new("changed", "目标目录不可读取"))?;
        if !tree_snapshots_match(&current, planned) {
            return Err(FsError::new("changed", "目标目录内容已变化"));
        }
    }

    // Quarantine root must exist and live on the same volume.
    let qroot_fd = open_dir_chain(quarantine_root)?;
    let src_parent_stat = fs::fstat(&source_fd).map_err(map_errno)?;
    let qroot_stat = fs::fstat(&qroot_fd).map_err(map_errno)?;
    if dev_of(&src_parent_stat) != dev_of(&qroot_stat) {
        return Err(FsError::new(
            "cross_volume",
            "目标与隔离区不在同一卷，无法安全移动",
        ));
    }
    let qdir_fd = open_or_create_subdirs(&qroot_fd, &[plan_id, entry_id])?;
    match stat_child(&qdir_fd, &leaf) {
        Ok(_) => return Err(FsError::new("already_exists", "隔离区目标已存在")),
        Err(e) if e.kind == "not_found" => {}
        Err(e) => return Err(e),
    }
    renameat_with(&source_fd, &leaf, &qdir_fd, &leaf, RenameFlags::NOREPLACE).map_err(map_errno)?;
    // Verify what actually moved; revert if the entry was swapped in between.
    let moved = stat_child(&qdir_fd, &leaf)?;
    let expected_match = kind_of(&moved) == expected.kind
        && dev_of(&moved) == expected.identity.dev
        && ino_of(&moved) == expected.identity.ino
        && (expected.kind != "file" || !stat_fields_changed(&moved, &expected.identity));
    if !expected_match {
        let restore = renameat_with(&qdir_fd, &leaf, &source_fd, &leaf, RenameFlags::NOREPLACE);
        return Err(FsError::new(
            "changed",
            if restore.is_ok() {
                "目标在移动前被替换，已恢复原状"
            } else {
                "目标在移动前被替换，且无法自动恢复"
            },
        ));
    }
    let qpath = quarantine_root.join(plan_id).join(entry_id).join(&leaf);
    let (alloc, logical, files) = match expected.kind.as_str() {
        "file" => (
            blocks_of(&moved).saturating_mul(512),
            stat_size(&moved),
            1u64,
        ),
        _ => {
            let t = expected.tree.as_ref().expect("dir tree snapshot");
            (t.allocated_bytes, t.logical_bytes, t.files + t.symlinks)
        }
    };
    Ok(QuarantineMove {
        quarantine_path: qpath.to_string_lossy().into_owned(),
        dev: dev_of(&moved),
        ino: ino_of(&moved),
        kind: expected.kind.clone(),
        allocated_bytes: alloc,
        logical_bytes: logical,
        files,
    })
}

fn path_components(path: &Path) -> Vec<OsString> {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p.to_os_string()),
            _ => None,
        })
        .collect()
}

fn lexical_under(path: &Path, root: &Path) -> bool {
    // Exact OsStr component comparison (no lossy conversion, no case folding):
    // a case-sensitive volume must not treat /Users/x/foo as under /Users/x/Foo.
    let p = path_components(path);
    let r = path_components(root);
    r.len() <= p.len() && p[..r.len()] == r[..]
}

/// Open (creating missing components when allowed) the parent directory of
/// `original`. New directories are only created when the parent is lexically
/// under one of `allowed_roots`, and every component is opened `O_NOFOLLOW`.
fn open_or_create_parent(
    original: &Path,
    allow_create: bool,
    allowed_roots: &[PathBuf],
) -> Result<(OwnedFd, OsString, bool), FsError> {
    let (parent, leaf) = split_absolute(original)?;
    match open_dir_chain(&parent) {
        Ok(fd) => return Ok((fd, leaf, false)),
        Err(e) if e.kind == "not_found" => {
            if !allow_create {
                return Err(FsError::new("parent_missing", "原位置的父目录不存在"));
            }
            if !allowed_roots
                .iter()
                .any(|root| lexical_under(&parent, root))
            {
                return Err(FsError::new(
                    "parent_forbidden",
                    "原位置的父目录不在允许创建的范围内",
                ));
            }
        }
        Err(e) => return Err(e),
    }
    // Walk from `/`, create missing components with 0755.
    let parts = path_components(&parent);
    let mut cur = fs::open(
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(map_errno)?;
    let mut created = false;
    for part in &parts {
        validate_cstr(part)?;
        match open_child_dir(&cur, part) {
            Ok(fd) => cur = fd,
            Err(e) if e.kind == "not_found" => {
                fs::mkdirat(&cur, part.as_os_str(), Mode::from_raw_mode(0o755))
                    .map_err(map_errno)?;
                cur = open_child_dir(&cur, part)?;
                created = true;
            }
            Err(e) => return Err(e),
        }
    }
    Ok((cur, leaf, created))
}

pub fn restore_quarantined(
    quarantine_root: &Path,
    quarantine_path: &Path,
    original_path: &Path,
    expected: &PlanTarget,
    allow_create_parent: bool,
    allowed_parent_roots: &[PathBuf],
) -> Result<RestoreMove, FsError> {
    let root = normalize_absolute(quarantine_root).map_err(|m| FsError::new("invalid_path", m))?;
    let qpath = normalize_absolute(quarantine_path).map_err(|m| FsError::new("invalid_path", m))?;
    let rel: Vec<OsString> = qpath
        .strip_prefix(&root)
        .map(path_components)
        .map_err(|_| FsError::new("invalid_path", "隔离路径不在隔离区内"))?;
    if rel.len() < 2 {
        return Err(FsError::new("invalid_path", "隔离路径层级非法"));
    }
    let q_leaf = rel
        .last()
        .cloned()
        .ok_or_else(|| FsError::new("invalid_path", "隔离路径无效"))?;
    validate_cstr(&q_leaf)?;
    let root_fd = open_dir_chain(&root)?;
    let mut qdir_fd = root_fd;
    for part in &rel[..rel.len() - 1] {
        qdir_fd = open_child_dir(&qdir_fd, part).map_err(|e| {
            if e.kind == "not_found" {
                FsError::new("changed", "隔离文件不存在")
            } else {
                e
            }
        })?;
    }
    let qst = stat_child(&qdir_fd, &q_leaf).map_err(|e| {
        if e.kind == "not_found" {
            FsError::new("changed", "隔离文件不存在")
        } else {
            e
        }
    })?;
    if dev_of(&qst) != expected.identity.dev || ino_of(&qst) != expected.identity.ino {
        return Err(FsError::new("changed", "隔离文件身份与记录不一致"));
    }
    if kind_of(&qst) != expected.kind {
        return Err(FsError::new("changed", "隔离文件类型与记录不一致"));
    }

    let original =
        normalize_absolute(original_path).map_err(|m| FsError::new("invalid_path", m))?;
    let (dest_fd, dest_leaf, created) =
        open_or_create_parent(&original, allow_create_parent, allowed_parent_roots)?;
    match stat_child(&dest_fd, &dest_leaf) {
        Ok(_) => return Err(FsError::new("restore_conflict", "原位置已存在文件，未覆盖")),
        Err(e) if e.kind == "not_found" => {}
        Err(e) => return Err(e),
    }
    let q_parent_stat = fs::fstat(&qdir_fd).map_err(map_errno)?;
    let dest_stat = fs::fstat(&dest_fd).map_err(map_errno)?;
    if dev_of(&q_parent_stat) != dev_of(&dest_stat) {
        return Err(FsError::new(
            "cross_volume",
            "原位置所在卷与隔离区不同，拒绝跨卷恢复",
        ));
    }
    renameat_with(
        &qdir_fd,
        &q_leaf,
        &dest_fd,
        &dest_leaf,
        RenameFlags::NOREPLACE,
    )
    .map_err(|e| {
        if e == Errno::EXIST {
            FsError::new("restore_conflict", "原位置已存在文件，未覆盖")
        } else {
            map_errno(e)
        }
    })?;
    let restored = match stat_child(&dest_fd, &dest_leaf) {
        Ok(st) => st,
        Err(_) => {
            // renameat already succeeded; do not attempt rollback on a
            // verification read error. Reconcile resolves `restoring` from
            // the original path's identity.
            return Err(FsError::new(
                "recovery_required",
                "恢复已执行但结果校验失败，请重启对账",
            ));
        }
    };
    if dev_of(&restored) != expected.identity.dev
        || ino_of(&restored) != expected.identity.ino
        || kind_of(&restored) != expected.kind
    {
        let _ = renameat_with(
            &dest_fd,
            &dest_leaf,
            &qdir_fd,
            &q_leaf,
            RenameFlags::NOREPLACE,
        );
        return Err(FsError::new("changed", "恢复后的文件身份不一致"));
    }
    if original.to_str().is_none() {
        return Err(FsError::new(
            "recovery_required",
            "原路径包含非 UTF-8 字节，请人工检查",
        ));
    }
    Ok(RestoreMove {
        original_path: original.to_string_lossy().into_owned(),
        dev: dev_of(&restored),
        ino: ino_of(&restored),
        created_parent: created,
    })
}

/// Detect APFS clone block sharing for a path without following symlinks.
/// Returns `(shares_all_blocks_with_another_file, may_share_partially)`.
/// Unknown/unsupported filesystems report `(false, false)` (no clone claim).
#[cfg(target_os = "macos")]
fn clone_sharing_of(path: &Path) -> (bool, bool) {
    let Some(parent) = path.parent() else {
        return (false, false);
    };
    let Some(name) = path.file_name() else {
        return (false, false);
    };
    let Ok(scan) = crate::inventory::scan_directory_native(parent, None) else {
        return (false, false);
    };
    for entry in &scan.entries {
        if entry.name == name {
            let shares_all = entry.clone_known
                && entry.ext_flags & crate::inventory::EF_SHARES_ALL_BLOCKS != 0
                && entry.clone_ref_count > 1;
            let maybe = entry.clone_known
                && entry.ext_flags & crate::inventory::EF_MAY_SHARE_BLOCKS != 0
                && !shares_all;
            return (shares_all, maybe);
        }
    }
    (false, false)
}

#[cfg(not(target_os = "macos"))]
fn clone_sharing_of(_path: &Path) -> (bool, bool) {
    (false, false)
}

fn outcome_from_delete(delete: DeleteOutcome) -> PurgeResult {
    PurgeResult {
        status: delete.status,
        reason_code: delete.reason_code,
        reason: delete.reason,
        freed_bytes: delete.freed_bytes,
        shared_hardlink_bytes: delete.shared_hardlink_bytes,
        files_deleted: delete.files_deleted,
        files_remaining: delete.files_remaining,
    }
}

pub fn purge_quarantined(
    quarantine_root: &Path,
    quarantine_path: &Path,
    expected_dev: u64,
    expected_ino: u64,
    expected_kind: &str,
    cancel: &dyn Fn() -> bool,
) -> Result<PurgeResult, FsError> {
    let root = normalize_absolute(quarantine_root).map_err(|m| FsError::new("invalid_path", m))?;
    let qpath = normalize_absolute(quarantine_path).map_err(|m| FsError::new("invalid_path", m))?;
    let rel: Vec<OsString> = qpath
        .strip_prefix(&root)
        .map(path_components)
        .map_err(|_| FsError::new("invalid_path", "隔离路径不在隔离区内"))?;
    if rel.len() < 2 {
        return Err(FsError::new("invalid_path", "隔离路径层级非法"));
    }
    let q_leaf = rel
        .last()
        .cloned()
        .ok_or_else(|| FsError::new("invalid_path", "隔离路径无效"))?;
    validate_cstr(&q_leaf)?;
    let root_fd = open_dir_chain(&root)?;
    let mut qdir_fd = root_fd;
    for part in &rel[..rel.len() - 1] {
        qdir_fd = open_child_dir(&qdir_fd, part).map_err(|e| {
            if e.kind == "not_found" {
                FsError::new("changed", "隔离文件不存在")
            } else {
                e
            }
        })?;
    }
    if cancel() {
        return Ok(PurgeResult {
            status: OutcomeStatus::Cancelled,
            reason_code: Some("CANCELLED".to_string()),
            reason: Some("已取消".to_string()),
            freed_bytes: 0,
            shared_hardlink_bytes: 0,
            files_deleted: 0,
            files_remaining: 0,
        });
    }
    let st = stat_child(&qdir_fd, &q_leaf).map_err(|e| {
        if e.kind == "not_found" {
            FsError::new("changed", "隔离文件不存在")
        } else {
            e
        }
    })?;
    if dev_of(&st) != expected_dev || ino_of(&st) != expected_ino {
        return Err(FsError::new("changed", "隔离文件身份与记录不一致"));
    }
    let kind = kind_of(&st);
    if kind != expected_kind {
        return Err(FsError::new("changed", "隔离文件类型与记录不一致"));
    }
    if kind == "file" {
        let nlink = nlink_of(&st);
        let blocks = blocks_of(&st);
        let bytes = blocks.saturating_mul(512);
        let (clone_shared, clone_maybe) = clone_sharing_of(&qpath);
        fs::unlinkat(&qdir_fd, &q_leaf, AtFlags::empty()).map_err(map_errno)?;
        // APFS clone blocks shared with another file are not released by
        // deleting this link, and partially-shared clones cannot be quantified
        // from metadata alone: report 0 freed and count them as shared.
        let freed = if nlink <= 1 && !clone_shared && !clone_maybe {
            bytes
        } else {
            0
        };
        let shared = if nlink > 1 || clone_shared || clone_maybe {
            bytes
        } else {
            0
        };
        return Ok(PurgeResult {
            status: OutcomeStatus::Completed,
            reason_code: Some("COMPLETED".to_string()),
            reason: Some("已彻底删除".to_string()),
            freed_bytes: freed,
            shared_hardlink_bytes: shared,
            files_deleted: 1,
            files_remaining: 0,
        });
    }
    if kind != "dir" {
        return Err(FsError::new("unsupported_kind", "不支持的隔离条目类型"));
    }
    drop(qdir_fd);
    let snap = tree_snapshot(&qpath).map_err(|e| {
        if e.kind == "not_found" {
            FsError::new("changed", "隔离目录不存在")
        } else {
            e
        }
    })?;
    if snap.dev != expected_dev || snap.ino != expected_ino {
        return Err(FsError::new("changed", "隔离目录身份与记录不一致"));
    }
    let before_accounting = crate::accounting::walk_accounting(&qpath, 4, None).0;
    let delete = tree::delete_tree(&qpath, &snap, cancel);
    let mut out = outcome_from_delete(delete);
    if out.status == OutcomeStatus::Completed {
        // Unified accounting already deduplicates hard links and APFS full
        // clones and excludes objects still referenced outside this tree.
        out.freed_bytes = before_accounting.estimated_physical_releasable_bytes;
        out.shared_hardlink_bytes = out
            .shared_hardlink_bytes
            .max(before_accounting.shared_bytes);
    } else {
        out.freed_bytes = out
            .freed_bytes
            .min(before_accounting.estimated_physical_releasable_bytes);
    }
    Ok(out)
}

/// Delete a confirmed regular file whose identity still matches the plan.
pub fn delete_confirmed_file(
    path: &Path,
    expected: &PlanTarget,
    cancel: &dyn Fn() -> bool,
) -> Result<PurgeResult, FsError> {
    if cancel() {
        return Ok(PurgeResult {
            status: OutcomeStatus::Cancelled,
            reason_code: Some("CANCELLED".to_string()),
            reason: Some("已取消".to_string()),
            freed_bytes: 0,
            shared_hardlink_bytes: 0,
            files_deleted: 0,
            files_remaining: 0,
        });
    }
    verify_target(expected)?;
    let norm = normalize_absolute(path).map_err(|m| FsError::new("invalid_path", m))?;
    let (parent, leaf, fd) = open_parent_of(&norm)?;
    let st = stat_child(&fd, &leaf)?;
    if kind_of(&st) != "file"
        || dev_of(&st) != expected.identity.dev
        || ino_of(&st) != expected.identity.ino
    {
        return Err(FsError::new("changed", "目标身份已变化"));
    }
    if stat_fields_changed(&st, &expected.identity) {
        return Err(FsError::new("changed", "目标内容已变化"));
    }
    let nlink = nlink_of(&st);
    let blocks = blocks_of(&st);
    let bytes = blocks.saturating_mul(512);
    let (clone_shared, clone_maybe) = clone_sharing_of(&norm);
    let _ = parent;
    fs::unlinkat(&fd, &leaf, AtFlags::empty()).map_err(map_errno)?;
    let freed = if nlink <= 1 && !clone_shared && !clone_maybe {
        bytes
    } else {
        0
    };
    Ok(PurgeResult {
        status: OutcomeStatus::Completed,
        reason_code: Some("COMPLETED".to_string()),
        reason: Some("已彻底删除".to_string()),
        freed_bytes: freed,
        shared_hardlink_bytes: if nlink > 1 || clone_shared || clone_maybe {
            bytes
        } else {
            0
        },
        files_deleted: 1,
        files_remaining: 0,
    })
}

/// Delete a confirmed directory tree whose identity still matches the plan.
pub fn delete_confirmed_tree(
    path: &Path,
    expected: &PlanTarget,
    cancel: &dyn Fn() -> bool,
) -> Result<PurgeResult, FsError> {
    if cancel() {
        return Ok(PurgeResult {
            status: OutcomeStatus::Cancelled,
            reason_code: Some("CANCELLED".to_string()),
            reason: Some("已取消".to_string()),
            freed_bytes: 0,
            shared_hardlink_bytes: 0,
            files_deleted: 0,
            files_remaining: 0,
        });
    }
    let norm = normalize_absolute(path).map_err(|m| FsError::new("invalid_path", m))?;
    let snap = tree_snapshot(&norm).map_err(|e| {
        if e.kind == "not_found" {
            FsError::new("changed", "目标目录不存在")
        } else {
            e
        }
    })?;
    if snap.dev != expected.identity.dev || snap.ino != expected.identity.ino {
        return Err(FsError::new("changed", "目标目录身份已变化"));
    }
    if let Some(planned) = expected.tree.as_ref() {
        if !tree_snapshots_match(&snap, planned) {
            return Err(FsError::new("changed", "目标目录内容已变化"));
        }
    }
    let before_accounting = crate::accounting::walk_accounting(&norm, 4, None).0;
    let delete = tree::delete_tree(&norm, &snap, cancel);
    let mut out = outcome_from_delete(delete);
    if out.status == OutcomeStatus::Completed {
        out.freed_bytes = before_accounting.estimated_physical_releasable_bytes;
        out.shared_hardlink_bytes = out
            .shared_hardlink_bytes
            .max(before_accounting.shared_bytes);
    } else {
        out.freed_bytes = out
            .freed_bytes
            .min(before_accounting.estimated_physical_releasable_bytes);
    }
    Ok(out)
}

/// Best-effort removal of empty quarantine subdirectories (plan/entry dirs)
/// after restore or purge. Never removes anything non-empty.
pub fn remove_empty_dirs(quarantine_root: &Path, rel_parts: &[&str]) {
    let Ok(root) = normalize_absolute(quarantine_root) else {
        return;
    };
    let Ok(root_fd) = open_dir_chain(&root) else {
        return;
    };
    let mut fds = vec![root_fd];
    for part in rel_parts {
        if !valid_id(part) {
            return;
        }
        match open_child_dir(fds.last().expect("fd"), OsStr::new(part)) {
            Ok(fd) => fds.push(fd),
            Err(_) => return,
        }
    }
    for i in (1..fds.len()).rev() {
        let name = rel_parts[i - 1];
        // Close the child fd before removing it; parent fd stays valid.
        let child = fds.pop();
        drop(child);
        let _ = fs::unlinkat(
            fds.last().expect("parent"),
            OsStr::new(name),
            AtFlags::REMOVEDIR,
        );
    }
}

pub fn volume_identity(path: &Path) -> Option<u64> {
    let st = fs::lstat(path).ok()?;
    Some(dev_of(&st))
}

pub fn global_path_identity(path: &Path) -> Option<(u64, u64)> {
    let st = fs::lstat(path).ok()?;
    Some((dev_of(&st), ino_of(&st)))
}

/// Keep the unused import warning-free on non-macOS Unix: helper used by
/// callers that want to inspect a file handle without following symlinks.
#[allow(dead_code)]
fn open_for_read(parent: &OwnedFd, name: &OsStr) -> Result<OwnedFd, FsError> {
    open_child_file_nofollow(parent, name)
}

#[allow(dead_code)]
fn _tree_type_anchor(_: &TreeSnapshot) {}
