//! Verified file-system safety primitives.
//!
//! Every destructive operation works from file descriptors opened with
//! `O_NOFOLLOW` one component at a time. Path strings are never passed to a
//! recursive remove. A unit is deleted only after its exact content snapshot
//! (directory identity + every file's dev/ino/size/mtime/nlink) matches the
//! plan snapshot and each file re-checks its identity right before `unlinkat`.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FlockOperation, Mode, OFlags, Stat};
use rustix::io::Errno;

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

pub fn normalize_absolute(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return Err("路径必须是绝对路径".to_string());
    }
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::RootDir => out.push("/"),
            Component::CurDir => {}
            Component::ParentDir => return Err("路径不能包含 ..".to_string()),
            Component::Prefix(_) => return Err("不支持的路径前缀".to_string()),
            Component::Normal(os) => {
                if os.as_bytes().contains(&0) {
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

fn is_directory(stat: &Stat) -> bool {
    fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::Directory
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

pub fn stat_to_identity(stat: &Stat) -> FileIdentity {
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

/// Open a directory by walking absolute components from `/`, opening each with
/// `O_NOFOLLOW | O_DIRECTORY`. Any symlink in the chain is rejected.
pub fn open_dir_chain(path: &Path) -> Result<OwnedFd, FsError> {
    let norm = normalize_absolute(path).map_err(|m| FsError::new("invalid_path", m))?;
    let mut parts: Vec<OsString> = Vec::new();
    for comp in norm.components() {
        match comp {
            Component::RootDir => {}
            Component::Normal(os) => {
                validate_cstr(os)?;
                parts.push(os.to_os_string());
            }
            _ => return Err(FsError::new("invalid_path", "路径组件非法")),
        }
    }
    let mut fd = fs::open(
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(map_errno)?;
    for part in parts {
        let next = fs::openat(
            &fd,
            part.as_os_str(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(map_errno)?;
        fd = next;
    }
    Ok(fd)
}

fn open_child_file(parent: &OwnedFd, name: &OsStr, flags: OFlags) -> Result<OwnedFd, FsError> {
    validate_cstr(name)?;
    fs::openat(
        parent,
        name,
        flags | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(map_errno)
}

fn open_child_dir(parent: &OwnedFd, name: &OsStr) -> Result<OwnedFd, FsError> {
    open_child_file(parent, name, OFlags::RDONLY | OFlags::DIRECTORY)
}

/// Compare incremental unit snapshots while tolerating hardlink reference
/// count changes from deleting another selected unit that shares an inode.
/// Identity, file set, size, mtime and blocks must still match exactly.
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

/// Compare one file identity while tolerating nlink changes only.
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

/// Only the exact Cargo 1.95 incremental artifacts verified by T2 are allowed.
/// Any `.bin` name that was not observed on a real build is treated as unknown.
pub fn is_whitelisted_incremental_file(name: &str) -> bool {
    if matches!(
        name,
        "dep-graph.bin" | "query-cache.bin" | "work-products.bin"
    ) {
        return true;
    }
    // Cargo 1.95 emits exactly `metadata.rmeta`; any other `.rmeta` could be a
    // user file with the same extension and is rejected.
    if name == "metadata.rmeta" {
        return true;
    }
    // Incremental object files use an opaque lowercase base36 stem (observed
    // length 26 in Cargo 1.95). Reject short/human-readable names such as
    // `notes.o` or `short.o` so extension-only user files cannot slip in.
    if let Some(stem) = name.strip_suffix(".o") {
        return (8..=64).contains(&stem.len())
            && stem
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    }
    false
}

fn snapshot_from_fd(leaf_fd: &OwnedFd) -> Result<(UnitSnapshot, Stat), FsError> {
    let dir_stat = fs::fstat(leaf_fd).map_err(map_errno)?;
    if !is_directory(&dir_stat) {
        return Err(FsError::new("not_directory", "目标不是目录"));
    }
    let mut dir = Dir::read_from(leaf_fd).map_err(map_errno)?;
    let mut files: Vec<UnitFile> = Vec::new();
    loop {
        match dir.next() {
            None => break,
            Some(Err(err)) => return Err(map_errno(err)),
            Some(Ok(entry)) => {
                let raw = entry.file_name().to_bytes();
                if raw == b"." || raw == b".." {
                    continue;
                }
                let name = std::str::from_utf8(raw)
                    .map_err(|_| FsError::new("invalid_unit", "增量缓存中出现非 UTF-8 文件名"))?;
                if !is_whitelisted_incremental_file(name) {
                    return Err(FsError::new(
                        "invalid_unit",
                        format!("增量缓存中出现非预期文件: {name}"),
                    ));
                }
                let name_os = OsStr::from_bytes(raw);
                validate_cstr(name_os)?;
                let st =
                    fs::statat(leaf_fd, name_os, AtFlags::SYMLINK_NOFOLLOW).map_err(map_errno)?;
                if !is_regular(&st) {
                    return Err(FsError::new(
                        "invalid_unit",
                        format!("增量缓存中出现非普通文件（符号链接/目录等）: {name}"),
                    ));
                }
                if dev_of(&st) != dev_of(&dir_stat) {
                    return Err(FsError::new(
                        "invalid_unit",
                        format!("增量缓存文件位于其他卷: {name}"),
                    ));
                }
                files.push(UnitFile {
                    name: name.to_string(),
                    dev: dev_of(&st),
                    ino: ino_of(&st),
                    size: st.st_size.max(0) as u64,
                    mtime_ns: mtime_ns(&st),
                    nlink: nlink_of(&st),
                    blocks: blocks_of(&st),
                });
            }
        }
    }
    if files.is_empty() {
        return Err(FsError::new("invalid_unit", "空的增量缓存目录"));
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let allocated_bytes = files.iter().map(|f| f.blocks.saturating_mul(512)).sum();
    let logical_bytes = files.iter().map(|f| f.size).sum();
    let newest_mtime_ms = files
        .iter()
        .map(|f| f.mtime_ns.div_euclid(1_000_000))
        .max()
        .unwrap_or(0);
    let snapshot = UnitSnapshot {
        dev: dev_of(&dir_stat),
        ino: ino_of(&dir_stat),
        dir_mtime_ns: mtime_ns(&dir_stat),
        files,
        allocated_bytes,
        logical_bytes,
        newest_mtime_ms,
    };
    Ok((snapshot, dir_stat))
}

fn split_unit_path(unit_path: &Path) -> Result<(PathBuf, OsString), FsError> {
    let norm = normalize_absolute(unit_path).map_err(|m| FsError::new("invalid_path", m))?;
    let leaf = norm
        .file_name()
        .ok_or_else(|| FsError::new("invalid_path", "缺少目录名"))?
        .to_os_string();
    let leaf_str = leaf
        .to_str()
        .ok_or_else(|| FsError::new("invalid_path", "目录名不是 UTF-8"))?;
    if !is_valid_session_name(leaf_str) {
        return Err(FsError::new(
            "invalid_unit",
            "增量单元名称不符合 Cargo 结构",
        ));
    }
    let parent = norm
        .parent()
        .ok_or_else(|| FsError::new("invalid_path", "缺少父目录"))?
        .to_path_buf();
    if let Some(crate_name) = parent.file_name().and_then(|n| n.to_str()) {
        if !is_valid_crate_unit_name(crate_name) {
            return Err(FsError::new(
                "invalid_unit",
                "增量缓存上级目录名不符合 Cargo 结构",
            ));
        }
    } else {
        return Err(FsError::new("invalid_unit", "增量缓存上级目录名不是 UTF-8"));
    }
    Ok((parent, leaf))
}

/// Take an exact, validated snapshot of a Cargo incremental session directory.
pub fn unit_snapshot(unit_path: &Path) -> Result<UnitSnapshot, FsError> {
    let (parent_path, leaf) = split_unit_path(unit_path)?;
    let parent_fd = open_dir_chain(&parent_path)?;
    let leaf_fd = open_child_dir(&parent_fd, &leaf)?;
    let (snapshot, _) = snapshot_from_fd(&leaf_fd)?;
    Ok(snapshot)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockState {
    Idle(FileIdentity),
    Building,
    Unknown(String),
}

/// Cargo lock file names across default and split build-dir layouts.
/// - Default layout (`target/debug`): `.cargo-lock`, `.cargo-build-lock`,
///   `.cargo-artifact-lock` all in the same profile dir.
/// - Cargo 1.98 split layout: build-dir profile has `.cargo-build-lock`;
///   target-dir profile has `.cargo-lock` and `.cargo-artifact-lock`.
pub const CARGO_LOCK_NAMES: [&str; 3] =
    [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

fn is_cargo_lock_name(name: &[u8]) -> bool {
    CARGO_LOCK_NAMES
        .iter()
        .any(|candidate| candidate.as_bytes() == name)
}

/// First regular (non-symlink) Cargo lock file present in `dir`, in priority
/// order. Returns `None` when the directory has no lock file.
pub fn cargo_lock_path(dir: &Path) -> Option<PathBuf> {
    existing_cargo_lock_paths(dir).into_iter().next()
}

/// Every regular (non-symlink) Cargo lock file currently present in `dir`.
pub fn existing_cargo_lock_paths(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for name in CARGO_LOCK_NAMES {
        let path = dir.join(name);
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if meta.file_type().is_file() {
                out.push(path);
            }
        }
    }
    out
}

fn open_lock_fd(lock_path: &Path, write: bool) -> Result<(OwnedFd, FileIdentity), FsError> {
    let norm = normalize_absolute(lock_path).map_err(|m| FsError::new("invalid_path", m))?;
    let name = norm
        .file_name()
        .ok_or_else(|| FsError::new("invalid_path", "缺少锁文件名"))?
        .to_os_string();
    if !is_cargo_lock_name(name.as_bytes()) {
        return Err(FsError::new("invalid_path", "不是 Cargo 构建锁文件"));
    }
    let parent = norm
        .parent()
        .ok_or_else(|| FsError::new("invalid_path", "缺少锁文件父目录"))?;
    let parent_fd = open_dir_chain(parent)?;
    let parent_stat = fs::fstat(&parent_fd).map_err(map_errno)?;
    let flags = if write {
        OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW
    } else {
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW
    };
    let fd = fs::openat(&parent_fd, name.as_os_str(), flags, Mode::empty()).map_err(map_errno)?;
    let st = fs::fstat(&fd).map_err(map_errno)?;
    if !is_regular(&st) {
        return Err(FsError::new("io", "构建锁不是普通文件"));
    }
    if dev_of(&st) != dev_of(&parent_stat) {
        return Err(FsError::new("io", "构建锁位于其他卷"));
    }
    let identity = stat_to_identity(&st);
    debug_assert!(identity.regular);
    Ok((fd, identity))
}

pub fn read_lock_identity(lock_path: &Path) -> Option<FileIdentity> {
    open_lock_fd(lock_path, false).ok().map(|(_, id)| id)
}

fn try_lock_exclusive(fd: &OwnedFd) -> Result<(), Errno> {
    fs::flock(fd, FlockOperation::NonBlockingLockExclusive)
}

fn is_busy(err: Errno) -> bool {
    err == Errno::WOULDBLOCK || err == Errno::AGAIN
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CargoLockState {
    Idle(Vec<(PathBuf, FileIdentity)>),
    Building,
    Unknown(String),
}

/// Non-destructive lock state probe over every Cargo lock file present in
/// `profile_dir`, returning all idle lock identities in stable priority order.
/// Any held lock means `Building`; no lock file at all (or an unreadable one)
/// is `Unknown` — never "idle".
pub fn probe_cargo_locks(profile_dir: &Path) -> CargoLockState {
    match probe_cargo_locks_inner(profile_dir) {
        Ok(state) => state,
        Err(e) => CargoLockState::Unknown(e.message),
    }
}

fn probe_cargo_locks_inner(profile_dir: &Path) -> Result<CargoLockState, FsError> {
    let mut locks: Vec<(PathBuf, FileIdentity)> = Vec::new();
    for name in CARGO_LOCK_NAMES {
        let lock_path = profile_dir.join(name);
        let (fd, identity) = match open_lock_fd(&lock_path, false) {
            Ok(v) => v,
            Err(e) if e.kind == "not_found" || e.kind == "not_directory" => {
                continue;
            }
            Err(e) if e.kind == "symlink" => {
                return Ok(CargoLockState::Unknown(format!(
                    "Cargo 构建锁路径是符号链接（{name}）"
                )));
            }
            Err(e) => return Err(e),
        };
        match try_lock_exclusive(&fd) {
            Ok(()) => {
                let _ = fs::flock(&fd, FlockOperation::Unlock);
            }
            Err(e) if is_busy(e) => return Ok(CargoLockState::Building),
            Err(e) => return Ok(CargoLockState::Unknown(format!("无法检测构建锁: {e}"))),
        }
        locks.push((lock_path, identity));
    }
    if locks.is_empty() {
        Ok(CargoLockState::Unknown(
            "未找到可读取的 Cargo 构建锁".into(),
        ))
    } else {
        Ok(CargoLockState::Idle(locks))
    }
}

/// Compatibility single-identity probe: returns the first idle lock identity
/// (priority `.cargo-lock`, `.cargo-build-lock`, `.cargo-artifact-lock`).
pub fn probe_lock(profile_dir: &Path) -> LockState {
    match probe_cargo_locks(profile_dir) {
        CargoLockState::Idle(locks) => match locks.into_iter().next() {
            Some((_, identity)) => LockState::Idle(identity),
            None => LockState::Unknown("未找到可读取的 Cargo 构建锁".into()),
        },
        CargoLockState::Building => LockState::Building,
        CargoLockState::Unknown(msg) => LockState::Unknown(msg),
    }
}

pub struct LockGuard {
    fd: OwnedFd,
}

impl LockGuard {
    pub fn unlock(self) {
        let _ = fs::flock(&self.fd, FlockOperation::Unlock);
        drop(self.fd);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockError {
    Busy,
    IdentityMismatch(String),
    Missing(String),
    Io(String),
}

/// Open the lock file without following symlinks, verify its `(dev, ino)`
/// identity against the plan snapshot, then acquire `flock(LOCK_EX|LOCK_NB)`.
/// The guard keeps the lock held until dropped/unlocked.
pub fn acquire_lock(lock_path: &Path, expected: &FileIdentity) -> Result<LockGuard, LockError> {
    let (fd, actual) = match open_lock_fd(lock_path, true) {
        Ok(v) => v,
        Err(e) if e.kind == "not_found" || e.kind == "not_directory" || e.kind == "symlink" => {
            return Err(LockError::Missing(e.message));
        }
        Err(e) => return Err(LockError::Io(e.message)),
    };
    if !actual.regular || actual.dev != expected.dev || actual.ino != expected.ino {
        return Err(LockError::IdentityMismatch("构建锁文件已被替换".into()));
    }
    match try_lock_exclusive(&fd) {
        Ok(()) => Ok(LockGuard { fd }),
        Err(e) if is_busy(e) => Err(LockError::Busy),
        Err(e) => Err(LockError::Io(format!("无法获取构建锁: {e}"))),
    }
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

impl DeleteOutcome {
    fn new(status: OutcomeStatus, code: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            status,
            reason_code: Some(code.into()),
            reason: Some(reason.into()),
            freed_bytes: 0,
            shared_hardlink_bytes: 0,
            files_deleted: 0,
            files_remaining: 0,
            cancelled: false,
        }
    }
}

fn count_dir_entries(fd: &OwnedFd) -> Result<usize, FsError> {
    let mut dir = Dir::read_from(fd).map_err(map_errno)?;
    let mut count = 0usize;
    loop {
        match dir.next() {
            None => break,
            Some(Err(e)) => return Err(map_errno(e)),
            Some(Ok(entry)) => {
                let raw = entry.file_name().to_bytes();
                if raw != b"." && raw != b".." {
                    count += 1;
                }
            }
        }
    }
    Ok(count)
}

/// Delete one validated incremental session directory using only fd-relative
/// operations: re-verify the directory identity and exact content snapshot,
/// re-check each file right before `unlinkat`, never follow symlinks, never
/// remove a directory that gained unexpected entries, and never count a
/// multi-link inode as freed space.
pub fn delete_unit(
    unit_path: &Path,
    snapshot: &UnitSnapshot,
    cancel: &dyn Fn() -> bool,
) -> DeleteOutcome {
    if cancel() {
        let mut out = DeleteOutcome::new(OutcomeStatus::Cancelled, "CANCELLED", "已取消");
        out.cancelled = true;
        return out;
    }
    let (parent_path, leaf) = match split_unit_path(unit_path) {
        Ok(v) => v,
        Err(e) => {
            return DeleteOutcome::new(
                OutcomeStatus::Skipped,
                "DIR_CHANGED",
                format!("目标路径结构无效: {}", e.message),
            );
        }
    };
    let parent_fd = match open_dir_chain(&parent_path) {
        Ok(fd) => fd,
        Err(e) => {
            return match e.kind {
                "not_found" | "not_directory" | "symlink" => DeleteOutcome::new(
                    OutcomeStatus::Skipped,
                    "DIR_CHANGED",
                    "目标父目录不存在或已变化",
                ),
                "permission_denied" => DeleteOutcome::new(
                    OutcomeStatus::Blocked,
                    "PERMISSION_DENIED",
                    "没有权限访问目标目录",
                ),
                _ => DeleteOutcome::new(OutcomeStatus::Failed, "FAILED", e.message),
            };
        }
    };
    let parent_stat = match fs::fstat(&parent_fd) {
        Ok(st) => st,
        Err(e) => return DeleteOutcome::new(OutcomeStatus::Failed, "FAILED", e.to_string()),
    };
    if !is_directory(&parent_stat) {
        return DeleteOutcome::new(OutcomeStatus::Skipped, "DIR_CHANGED", "目标父目录类型异常");
    }
    let leaf_fd = match open_child_dir(&parent_fd, &leaf) {
        Ok(fd) => fd,
        Err(e) => {
            return match e.kind {
                "not_found" | "not_directory" | "symlink" => DeleteOutcome::new(
                    OutcomeStatus::Skipped,
                    "DIR_CHANGED",
                    "目标目录不存在或类型已变化",
                ),
                "permission_denied" => DeleteOutcome::new(
                    OutcomeStatus::Blocked,
                    "PERMISSION_DENIED",
                    "没有权限打开目标目录",
                ),
                _ => DeleteOutcome::new(OutcomeStatus::Failed, "FAILED", e.message),
            };
        }
    };
    let dir_stat = match fs::fstat(&leaf_fd) {
        Ok(st) => st,
        Err(e) => return DeleteOutcome::new(OutcomeStatus::Failed, "FAILED", e.to_string()),
    };
    if !is_directory(&dir_stat) {
        return DeleteOutcome::new(OutcomeStatus::Skipped, "DIR_CHANGED", "目标不是目录");
    }
    if dev_of(&dir_stat) != dev_of(&parent_stat) {
        return DeleteOutcome::new(OutcomeStatus::Skipped, "DIR_CHANGED", "目标位于其他卷");
    }
    if dev_of(&dir_stat) != snapshot.dev || ino_of(&dir_stat) != snapshot.ino {
        return DeleteOutcome::new(OutcomeStatus::Skipped, "DIR_CHANGED", "目录身份已变化");
    }
    // Exact content revalidation from the already-open descriptor.
    let (current, _) = match snapshot_from_fd(&leaf_fd) {
        Ok(v) => v,
        Err(e) => {
            return DeleteOutcome::new(
                OutcomeStatus::Skipped,
                "DIR_CHANGED",
                format!("增量缓存内容已变化: {}", e.message),
            );
        }
    };
    if !unit_snapshots_match(&current, snapshot) {
        let mut out = DeleteOutcome::new(
            OutcomeStatus::Skipped,
            "DIR_CHANGED",
            "增量缓存内容与计划快照不一致",
        );
        out.files_remaining = current.files.len() as u64;
        return out;
    }

    let expected_parent_ino = snapshot.ino;
    let mut freed_bytes = 0u64;
    let mut shared_hardlink_bytes = 0u64;
    let mut files_deleted = 0u64;
    let total_files = snapshot.files.len() as u64;

    let leaf_still_original = |parent_fd: &OwnedFd| -> bool {
        match fs::statat(parent_fd, &leaf, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => {
                is_directory(&st)
                    && dev_of(&st) == snapshot.dev
                    && ino_of(&st) == expected_parent_ino
            }
            Err(_) => false,
        }
    };

    for file in &snapshot.files {
        if cancel() {
            let mut out = if files_deleted == 0 {
                let mut o = DeleteOutcome::new(OutcomeStatus::Cancelled, "CANCELLED", "已取消");
                o.cancelled = true;
                o
            } else {
                let mut o = DeleteOutcome::new(
                    OutcomeStatus::PartiallyCompleted,
                    "CANCELLED",
                    "清理被取消，已删除的文件不会恢复",
                );
                o.cancelled = true;
                o
            };
            out.freed_bytes = freed_bytes;
            out.shared_hardlink_bytes = shared_hardlink_bytes;
            out.files_deleted = files_deleted;
            out.files_remaining = total_files - files_deleted;
            return out;
        }
        if !leaf_still_original(&parent_fd) {
            return partial_or_skipped(
                files_deleted,
                total_files,
                freed_bytes,
                shared_hardlink_bytes,
                "DIR_CHANGED",
                "目标目录已被重命名或被替换",
            );
        }
        let name_os = OsStr::new(&file.name);
        let st = match fs::statat(&leaf_fd, name_os, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(Errno::NOENT) => {
                return partial_or_skipped(
                    files_deleted,
                    total_files,
                    freed_bytes,
                    shared_hardlink_bytes,
                    "DIR_CHANGED",
                    "增量缓存文件已消失或发生变化",
                );
            }
            Err(e) => {
                let mapped = map_errno(e);
                if mapped.kind == "permission_denied" {
                    return partial_or_blocked(
                        files_deleted,
                        total_files,
                        freed_bytes,
                        shared_hardlink_bytes,
                    );
                }
                return failed_or_partial(
                    files_deleted,
                    total_files,
                    freed_bytes,
                    shared_hardlink_bytes,
                    "FAILED",
                    format!("无法复核文件: {}", mapped.message),
                );
            }
        };
        let current_matches = is_regular(&st)
            && unit_file_matches(
                dev_of(&st),
                ino_of(&st),
                st.st_size.max(0) as u64,
                mtime_ns(&st),
                blocks_of(&st),
                file,
            );
        if !current_matches {
            return partial_or_skipped(
                files_deleted,
                total_files,
                freed_bytes,
                shared_hardlink_bytes,
                "DIR_CHANGED",
                "增量缓存文件在删除前发生变化，已中止",
            );
        }
        match fs::unlinkat(&leaf_fd, name_os, AtFlags::empty()) {
            Ok(()) => {
                files_deleted += 1;
                // Live nlink at unlink time, not the snapshot value.
                if nlink_of(&st) <= 1 {
                    freed_bytes = freed_bytes.saturating_add(file.blocks.saturating_mul(512));
                } else {
                    shared_hardlink_bytes =
                        shared_hardlink_bytes.saturating_add(file.blocks.saturating_mul(512));
                }
            }
            Err(e) if e == Errno::NOENT => {
                return partial_or_skipped(
                    files_deleted,
                    total_files,
                    freed_bytes,
                    shared_hardlink_bytes,
                    "DIR_CHANGED",
                    "增量缓存文件在删除时消失，已中止",
                );
            }
            Err(e) if e == Errno::ACCESS || e == Errno::PERM => {
                return partial_or_blocked(
                    files_deleted,
                    total_files,
                    freed_bytes,
                    shared_hardlink_bytes,
                );
            }
            Err(e) => {
                return failed_or_partial(
                    files_deleted,
                    total_files,
                    freed_bytes,
                    shared_hardlink_bytes,
                    "FAILED",
                    format!("删除文件失败: {e}"),
                );
            }
        }
    }

    // Do not remove a directory that gained entries while we were deleting.
    match count_dir_entries(&leaf_fd) {
        Ok(0) => {}
        Ok(remaining) => {
            let mut out = DeleteOutcome::new(
                OutcomeStatus::PartiallyCompleted,
                "DIR_CHANGED",
                "删除期间目录中出现新的文件，已保留新文件",
            );
            out.freed_bytes = freed_bytes;
            out.shared_hardlink_bytes = shared_hardlink_bytes;
            out.files_deleted = files_deleted;
            out.files_remaining = remaining as u64;
            return out;
        }
        Err(e) => {
            return failed_or_partial(
                files_deleted,
                total_files,
                freed_bytes,
                shared_hardlink_bytes,
                "FAILED",
                format!("无法核实目录内容: {}", e.message),
            );
        }
    }
    if !leaf_still_original(&parent_fd) {
        return partial_or_skipped(
            files_deleted,
            total_files,
            freed_bytes,
            shared_hardlink_bytes,
            "DIR_CHANGED",
            "目标目录在删除结束前被替换，保留原目录",
        );
    }
    match fs::unlinkat(&parent_fd, &leaf, AtFlags::REMOVEDIR) {
        Ok(()) => {
            let mut out =
                DeleteOutcome::new(OutcomeStatus::Completed, "COMPLETED", "已删除增量缓存");
            out.freed_bytes = freed_bytes;
            out.shared_hardlink_bytes = shared_hardlink_bytes;
            out.files_deleted = files_deleted;
            out.files_remaining = 0;
            out
        }
        Err(Errno::NOTEMPTY) | Err(Errno::EXIST) => {
            let mut out = DeleteOutcome::new(
                OutcomeStatus::PartiallyCompleted,
                "DIR_CHANGED",
                "删除期间目录中出现新的文件，已保留新文件",
            );
            out.freed_bytes = freed_bytes;
            out.shared_hardlink_bytes = shared_hardlink_bytes;
            out.files_deleted = files_deleted;
            out.files_remaining = 1;
            out
        }
        Err(e) if e == Errno::ACCESS || e == Errno::PERM => {
            let mut out = DeleteOutcome::new(
                OutcomeStatus::PartiallyCompleted,
                "PERMISSION_DENIED",
                "没有权限移除增量缓存目录",
            );
            out.freed_bytes = freed_bytes;
            out.shared_hardlink_bytes = shared_hardlink_bytes;
            out.files_deleted = files_deleted;
            out.files_remaining = 1;
            out
        }
        Err(e) => failed_or_partial(
            files_deleted,
            total_files,
            freed_bytes,
            shared_hardlink_bytes,
            "FAILED",
            format!("移除增量缓存目录失败: {e}"),
        ),
    }
}

fn partial_or_skipped(
    files_deleted: u64,
    total_files: u64,
    freed_bytes: u64,
    shared_hardlink_bytes: u64,
    code: &str,
    message: &str,
) -> DeleteOutcome {
    let status = if files_deleted > 0 {
        OutcomeStatus::PartiallyCompleted
    } else {
        OutcomeStatus::Skipped
    };
    let mut out = DeleteOutcome::new(status, code, message);
    out.freed_bytes = freed_bytes;
    out.shared_hardlink_bytes = shared_hardlink_bytes;
    out.files_deleted = files_deleted;
    out.files_remaining = total_files.saturating_sub(files_deleted);
    out
}

fn partial_or_blocked(
    files_deleted: u64,
    total_files: u64,
    freed_bytes: u64,
    shared_hardlink_bytes: u64,
) -> DeleteOutcome {
    let status = if files_deleted > 0 {
        OutcomeStatus::PartiallyCompleted
    } else {
        OutcomeStatus::Blocked
    };
    let mut out = DeleteOutcome::new(status, "PERMISSION_DENIED", "没有权限删除增量缓存文件");
    out.freed_bytes = freed_bytes;
    out.shared_hardlink_bytes = shared_hardlink_bytes;
    out.files_deleted = files_deleted;
    out.files_remaining = total_files.saturating_sub(files_deleted);
    out
}

fn failed_or_partial(
    files_deleted: u64,
    total_files: u64,
    freed_bytes: u64,
    shared_hardlink_bytes: u64,
    code: &str,
    message: impl Into<String>,
) -> DeleteOutcome {
    let status = if files_deleted > 0 {
        OutcomeStatus::PartiallyCompleted
    } else {
        OutcomeStatus::Failed
    };
    let mut out = DeleteOutcome::new(status, code, message);
    out.freed_bytes = freed_bytes;
    out.shared_hardlink_bytes = shared_hardlink_bytes;
    out.files_deleted = files_deleted;
    out.files_remaining = total_files.saturating_sub(files_deleted);
    out
}

pub fn volume_available_bytes(path: &Path) -> Option<u64> {
    let stat = fs::statvfs(path).ok()?;
    Some(stat.f_bavail.saturating_mul(stat.f_frsize))
}
