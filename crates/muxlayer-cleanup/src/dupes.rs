//! R5-C — staged duplicate-file detection and last-valid-copy verification.
//!
//! Stages: enumerate regular files (excluding system/library/package/build
//! internals, protected paths, zero-byte and hardlinked files) → group by
//! exact size → quick fingerprint (head/middle/tail samples) → full
//! streaming SHA-256 with identity re-check before/after reading → groups.
//! Nothing is auto-selected; each group always keeps at least one verified
//! copy. Execution-time helpers re-verify the keep copy and each candidate's
//! identity and full hash before any file is moved to quarantine.

use crate::fsmeta::MetaExt;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::large::LargeErrorCounts;
use crate::platform::meta_mtime_ms;
use crate::protection::ProtectionPolicy;
use crate::snapshot::{
    ScanCounters, ScanCoverage, ScanSnapshot, DIR_DUPES_SKIP, DIR_HAS_GIT, FILE_DATALESS,
};
use crate::types::FileIdentity;
use crate::util::{fnv1a_hex, now_ms};

const SKIP_DIR_NAMES: &[&str] = &[
    "node_modules",
    ".git",
    ".svn",
    ".hg",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".pnpm-store",
    ".next",
    ".nuxt",
    ".gradle",
    "DerivedData",
    ".cache",
];

const DATABASE_EXT: &[&str] = &[
    "db",
    "sqlite",
    "sqlite3",
    "sqlite-wal",
    "sqlite-shm",
    "realm",
    "mdb",
    "accdb",
];
const VM_EXT: &[&str] = &[
    "vmdk", "vdi", "vhdx", "qcow2", "hdd", "raw", "vmem", "vmss", "nvram",
];

pub const DEFAULT_DUP_MIN_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupScanOptions {
    pub roots: Vec<String>,
    pub min_size_bytes: u64,
    pub max_size_bytes: Option<u64>,
    pub max_candidates: usize,
    pub max_groups: usize,
}

impl Default for DupScanOptions {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            min_size_bytes: DEFAULT_DUP_MIN_BYTES,
            max_size_bytes: None,
            max_candidates: 500_000,
            max_groups: 2000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupCopy {
    pub path: String,
    pub name: String,
    pub dir: String,
    pub size_bytes: u64,
    pub allocated_bytes: u64,
    pub mtime_ms: i64,
    pub identity: FileIdentity,
    pub warning_tags: Vec<String>,
    /// Other paths (inside the scan) that are hard links to the same file
    /// object. The object is represented once in the group; these aliases are
    /// not independent copies and do not add reclaimable space.
    #[serde(default)]
    pub hardlink_paths: Vec<String>,
    pub selectable: bool,
    pub recommended_keep: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupGroup {
    pub id: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub total_logical_bytes: u64,
    pub total_allocated_bytes: u64,
    pub reclaimable_estimated_bytes: u64,
    pub clone_uncertain: bool,
    pub keep_index: usize,
    pub copies: Vec<DupCopy>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupHardlinkGroup {
    pub id: String,
    pub dev: u64,
    pub ino: u64,
    pub size_bytes: u64,
    pub allocated_bytes: u64,
    pub paths: Vec<String>,
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupErrorCounts {
    pub permission_denied: u64,
    pub not_found: u64,
    pub other: u64,
    pub skipped_dirs: u64,
    pub unconfirmed: u64,
    #[serde(default)]
    pub skipped_special_paths: u64,
    #[serde(default)]
    pub skipped_cloud_placeholders: u64,
    #[serde(default)]
    pub skipped_scan_excluded: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupProgress {
    pub phase: String,
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_hashed: u64,
    pub elapsed_ms: i64,
}

/// Version of the persistent content-fingerprint scheme. Bump this whenever
/// the sampling layout or hash algorithm changes so old cached values can
/// never be reinterpreted under the new semantics.
pub const CONTENT_FINGERPRINT_VERSION: u32 = 2;

/// Persistent content fingerprint for one physical file object. A cache entry
/// is only trusted while the object's volume/identity, logical size, mtime and
/// ctime still match exactly and the algorithm version is current. Path,
/// size and mtime alone are never sufficient (mtime can be restored; ctime and
/// identity catch replacement).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContentFingerprint {
    pub dev: u64,
    #[serde(default)]
    pub ino_hi: u64,
    pub ino: u64,
    pub logical_size: u64,
    pub mtime_ns: i64,
    /// ctime at full nanosecond precision on Unix. Millisecond ctime could
    /// not distinguish modifications inside the same millisecond.
    pub ctime_ns: i64,
    #[serde(default)]
    pub sample_hash: Option<String>,
    #[serde(default)]
    pub full_hash: Option<String>,
    pub algorithm_version: u32,
    #[serde(default)]
    pub observed_revision: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupFingerprintCache {
    #[serde(default)]
    pub entries: HashMap<String, ContentFingerprint>,
    #[serde(default)]
    pub revision: u64,
    /// Keys created or changed since the cache was loaded (not serialised).
    #[serde(skip)]
    pub dirty: std::collections::HashSet<String>,
}

impl DupFingerprintCache {
    pub fn object_key(dev: u64, ino_hi: u64, ino: u64) -> String {
        format!("{dev}:{ino_hi}:{ino}")
    }

    fn candidate_key(c: &Candidate) -> String {
        Self::object_key(c.identity.dev, c.identity.ino_hi, c.identity.ino)
    }

    /// Return the cached fingerprint only if every validity condition holds.
    fn valid_entry(&self, c: &Candidate) -> Option<&ContentFingerprint> {
        let e = self.entries.get(&Self::candidate_key(c))?;
        if e.algorithm_version != CONTENT_FINGERPRINT_VERSION {
            return None;
        }
        if e.dev != c.identity.dev
            || e.ino_hi != c.identity.ino_hi
            || e.ino != c.identity.ino
            || e.logical_size != c.size
            || e.mtime_ns != c.identity.mtime_ns
            || e.ctime_ns != c.ctime_ns
        {
            return None;
        }
        Some(e)
    }

    fn record_sample(&mut self, c: &Candidate, sample: String) -> bool {
        let key = Self::candidate_key(c);
        if let Some(existing) = self.entries.get_mut(&key) {
            let same = existing.algorithm_version == CONTENT_FINGERPRINT_VERSION
                && existing.dev == c.identity.dev
                && existing.ino_hi == c.identity.ino_hi
                && existing.ino == c.identity.ino
                && existing.logical_size == c.size
                && existing.mtime_ns == c.identity.mtime_ns
                && existing.ctime_ns == c.ctime_ns;
            if same {
                if existing.sample_hash.as_deref() == Some(sample.as_str()) {
                    return false;
                }
                existing.sample_hash = Some(sample);
                // A changed sample invalidates any older full hash.
                existing.full_hash = None;
                self.revision = self.revision.saturating_add(1);
                existing.observed_revision = self.revision;
                self.dirty.insert(key);
                return true;
            }
        }
        self.revision = self.revision.saturating_add(1);
        self.entries.insert(
            key.clone(),
            ContentFingerprint {
                dev: c.identity.dev,
                ino_hi: c.identity.ino_hi,
                ino: c.identity.ino,
                logical_size: c.size,
                mtime_ns: c.identity.mtime_ns,
                ctime_ns: c.ctime_ns,
                sample_hash: Some(sample),
                full_hash: None,
                algorithm_version: CONTENT_FINGERPRINT_VERSION,
                observed_revision: self.revision,
            },
        );
        self.dirty.insert(key);
        true
    }

    fn record_full(&mut self, c: &Candidate, sample: Option<&str>, full: String) -> bool {
        let key = Self::candidate_key(c);
        let same = self.entries.get(&key).map(|e| {
            e.algorithm_version == CONTENT_FINGERPRINT_VERSION
                && e.dev == c.identity.dev
                && e.ino_hi == c.identity.ino_hi
                && e.ino == c.identity.ino
                && e.logical_size == c.size
                && e.mtime_ns == c.identity.mtime_ns
                && e.ctime_ns == c.ctime_ns
        });
        if same == Some(true) {
            let existing = self.entries.get_mut(&key).expect("checked");
            let sample_ok = match (sample, existing.sample_hash.as_deref()) {
                (Some(s), Some(old)) => s == old,
                (Some(s), None) => {
                    existing.sample_hash = Some(s.to_string());
                    true
                }
                (None, _) => true,
            };
            if sample_ok && existing.full_hash.as_deref() == Some(full.as_str()) {
                return false;
            }
            if !sample_ok {
                // Metadata matched but sample changed: record the new sample
                // together with the fresh full hash.
                existing.sample_hash = sample.map(|s| s.to_string());
            }
            existing.full_hash = Some(full);
            self.revision = self.revision.saturating_add(1);
            existing.observed_revision = self.revision;
            self.dirty.insert(key);
            return true;
        }
        self.revision = self.revision.saturating_add(1);
        self.entries.insert(
            key.clone(),
            ContentFingerprint {
                dev: c.identity.dev,
                ino_hi: c.identity.ino_hi,
                ino: c.identity.ino,
                logical_size: c.size,
                mtime_ns: c.identity.mtime_ns,
                ctime_ns: c.ctime_ns,
                sample_hash: sample.map(|s| s.to_string()),
                full_hash: Some(full),
                algorithm_version: CONTENT_FINGERPRINT_VERSION,
                observed_revision: self.revision,
            },
        );
        self.dirty.insert(key);
        true
    }

    /// Keep the cache bounded: retain the most recently observed entries.
    pub fn prune(&mut self, max_entries: usize) -> usize {
        if self.entries.len() <= max_entries {
            return 0;
        }
        let mut by_age: Vec<(u64, String)> = self
            .entries
            .iter()
            .map(|(k, e)| (e.observed_revision, k.clone()))
            .collect();
        by_age.sort_unstable();
        let remove = self.entries.len().saturating_sub(max_entries);
        for (_, key) in by_age.into_iter().take(remove) {
            self.entries.remove(&key);
            self.dirty.remove(&key);
        }
        remove
    }
}

/// Per-scan fingerprint cache accounting (observed, never estimated).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DupFingerprintStats {
    pub cache_used: bool,
    pub sample_hits: u64,
    pub sample_misses: u64,
    pub full_hits: u64,
    pub full_misses: u64,
    pub full_hash_reads: u64,
    pub bytes_hashed: u64,
    pub bytes_reused_estimate: u64,
    pub bytes_skipped_compare: u64,
    pub entries_updated: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupScanResult {
    pub scan_id: String,
    pub scanned_at_ms: i64,
    pub duration_ms: i64,
    pub roots: Vec<String>,
    pub min_size_bytes: u64,
    /// completed | cancelled | failed
    pub state: String,
    pub cancelled: bool,
    pub groups: Vec<DupGroup>,
    pub hardlink_groups: Vec<DupHardlinkGroup>,
    pub duplicate_file_count: u32,
    pub reclaimable_estimated_bytes: u64,
    pub candidates_scanned: u64,
    pub unconfirmed_count: u64,
    pub bytes_hashed: u64,
    pub truncated: bool,
    pub max_groups: usize,
    pub errors: DupErrorCounts,
    pub warnings: Vec<String>,
    pub invalid_roots: Vec<String>,
    pub clone_uncertain: bool,
    #[serde(default)]
    pub coverage: Option<ScanCoverage>,
    #[serde(default)]
    pub counters: ScanCounters,
    #[serde(default)]
    pub fingerprint_stats: DupFingerprintStats,
}

#[derive(Debug, Clone)]
struct Candidate {
    path: PathBuf,
    path_str: String,
    name: String,
    dir: String,
    size: u64,
    identity: FileIdentity,
    mtime_ms: i64,
    ctime_ns: i64,
    warning_tags: Vec<String>,
}

fn validate_root(root: &Path, home: Option<&Path>) -> Result<PathBuf, String> {
    if !root.is_absolute() {
        return Err("扫描目录必须是绝对路径".to_string());
    }
    let norm = crate::fs_safety::normalize_absolute(root)?;
    if norm == Path::new("/") {
        return Err("不能扫描整个磁盘根目录，请选择具体目录".to_string());
    }
    // Canonicalize BEFORE the banned-prefix checks so a symlinked root cannot
    // bypass the system / ~/Library exclusions.
    let canon = fs::canonicalize(&norm).map_err(|e| format!("目录不存在或不可访问：{e}"))?;
    let meta = fs::symlink_metadata(&canon).map_err(|e| e.to_string())?;
    if !meta.is_dir() {
        return Err("扫描范围必须是目录".to_string());
    }
    if canon == Path::new("/") {
        return Err("不能扫描整个磁盘根目录，请选择具体目录".to_string());
    }
    for banned in [
        "/System",
        "/Library",
        "/dev",
        "/private/etc",
        "/Applications",
    ] {
        if canon.starts_with(banned) {
            return Err(format!("系统目录不可作为重复文件扫描范围：{banned}"));
        }
    }
    if canon.starts_with("/usr") && !canon.starts_with("/usr/local") {
        return Err("系统目录不可作为重复文件扫描范围：/usr".to_string());
    }
    if let Some(h) = home {
        if canon.starts_with(h.join("Library")) {
            return Err("重复文件扫描不包含 ~/Library 内部（应用数据与浏览器资料）".to_string());
        }
    }
    Ok(canon)
}

fn is_package_dir_name(name: &str) -> bool {
    crate::snapshot::is_package_dir_name(name)
}

fn identity_from_meta(meta: &fs::Metadata) -> FileIdentity {
    let mtime = meta
        .mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.mtime_nsec());
    FileIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
        ino_hi: 0,
        size: meta.len(),
        mtime_ns: mtime,
        nlink: meta.nlink(),
        blocks: meta.blocks(),
        regular: meta.file_type().is_file(),
    }
}

fn tags_for(path: &Path, home: Option<&Path>, in_repo: bool) -> Vec<String> {
    let mut tags = Vec::new();
    if in_repo {
        tags.push("dev_repo".to_string());
    }
    if let Some(h) = home {
        if [
            "Documents",
            "Desktop",
            "Downloads",
            "Pictures",
            "Music",
            "Movies",
        ]
        .iter()
        .any(|d| path.starts_with(h.join(d)))
        {
            tags.push("user_document".to_string());
        }
    }
    tags
}

fn is_skipped_file_name(name: &str, home: Option<&Path>, path: &Path) -> bool {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if DATABASE_EXT.contains(&ext.as_str()) || VM_EXT.contains(&ext.as_str()) {
        return true;
    }
    if name.eq_ignore_ascii_case("docker.raw") {
        return true;
    }
    if let Some(h) = home {
        if path.starts_with(h.join("Library")) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ReadErr {
    Cancelled,
    Changed,
    Unreadable,
}

/// Open a candidate without following symlinks and without blocking on a
/// FIFO, then verify the opened file descriptor itself still matches the
/// expected identity (dev/ino/size/mtime/blocks, regular file).
fn open_verified(path: &Path, expected: &FileIdentity) -> Result<fs::File, ReadErr> {
    #[cfg(unix)]
    let file = {
        use rustix::fs::{openat, Mode, OFlags, CWD};
        let fd = openat(
            CWD,
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| ReadErr::Unreadable)?;
        let file: fs::File = fd.into();
        verify_fd_identity(&file, expected)?;
        file
    };
    #[cfg(not(unix))]
    let file = {
        let meta = fs::symlink_metadata(path).map_err(|_| ReadErr::Changed)?;
        if !meta.file_type().is_file() {
            return Err(ReadErr::Changed);
        }
        let f = fs::File::open(path).map_err(|_| ReadErr::Unreadable)?;
        verify_fd_identity(&f, expected)?;
        f
    };
    Ok(file)
}

fn verify_fd_identity(file: &fs::File, expected: &FileIdentity) -> Result<(), ReadErr> {
    let meta = file.metadata().map_err(|_| ReadErr::Unreadable)?;
    let cur = identity_from_meta(&meta);
    if !cur.regular
        || cur.dev != expected.dev
        || cur.ino != expected.ino
        || cur.size != expected.size
        || cur.mtime_ns != expected.mtime_ns
        || cur.blocks != expected.blocks
    {
        return Err(ReadErr::Changed);
    }
    Ok(())
}

/// Quick fingerprint: head 4 KiB, middle 4 KiB (if > 16 KiB) and tail 4 KiB
/// (if > 8 KiB). Files smaller than 8 KiB are hashed completely.
fn quick_fingerprint_inner(
    path: &Path,
    expected: &FileIdentity,
    cancel: &dyn Fn() -> bool,
) -> Result<String, ReadErr> {
    let mut file = open_verified(path, expected)?;
    let size = expected.size;
    let mut hasher = Sha256::new();
    hasher.update(size.to_le_bytes());
    let mut buf = vec![0u8; 4096];
    crate::access::record_for(crate::access::ScanConsumer::Duplicates, crate::access::AccessKind::ContentSampleRead, 1);
    let read_range = |file: &mut fs::File,
                      off: u64,
                      len: usize,
                      buf: &mut [u8]|
     -> Result<usize, ReadErr> {
        if cancel() {
            return Err(ReadErr::Cancelled);
        }
        file.seek(SeekFrom::Start(off))
            .map_err(|_| ReadErr::Unreadable)?;
        let mut total = 0usize;
        while total < len {
            match file.read(&mut buf[total..len]) {
                Ok(0) => break,
                Ok(n) => {
                    total += n;
                    crate::access::record_for(
                        crate::access::ScanConsumer::Duplicates,
                        crate::access::AccessKind::ContentSampleReadBytes,
                        n as u64,
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(ReadErr::Unreadable),
            }
        }
        Ok(total)
    };
    let head_len = size.min(4096) as usize;
    let n = read_range(&mut file, 0, head_len, &mut buf)?;
    hasher.update(&buf[..n]);
    if size > 8192 {
        let tail_len = 4096usize;
        let n = read_range(&mut file, size - tail_len as u64, tail_len, &mut buf)?;
        hasher.update(&buf[..n]);
    }
    if size > 16384 {
        let mid_off = size / 2 - 2048;
        let n = read_range(&mut file, mid_off, 4096, &mut buf)?;
        hasher.update(&buf[..n]);
    }
    verify_fd_identity(&file, expected)?;
    drop(file);
    if cancel() {
        return Err(ReadErr::Cancelled);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Public quick fingerprint helper for tests/diagnostics (identity re-checked).
pub fn quick_fingerprint(path: &Path) -> Result<String, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.file_type().is_file() {
        return Err("not_regular".to_string());
    }
    let id = identity_from_meta(&meta);
    quick_fingerprint_inner(path, &id, &|| false).map_err(|e| match e {
        ReadErr::Cancelled => "cancelled".to_string(),
        ReadErr::Changed => "changed".to_string(),
        ReadErr::Unreadable => "unreadable".to_string(),
    })
}

fn full_hash_inner(
    path: &Path,
    expected: &FileIdentity,
    cancel: &dyn Fn() -> bool,
    bytes_hashed: &mut u64,
) -> Result<String, ReadErr> {
    let mut file = open_verified(path, expected)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    crate::access::record_for(
        crate::access::ScanConsumer::Duplicates,
        crate::access::AccessKind::ContentHash,
        1,
    );
    loop {
        if cancel() {
            return Err(ReadErr::Cancelled);
        }
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                hasher.update(&buf[..n]);
                *bytes_hashed += n as u64;
                crate::access::record_for(
                    crate::access::ScanConsumer::Duplicates,
                    crate::access::AccessKind::ContentHashBytes,
                    n as u64,
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ReadErr::Unreadable),
        }
    }
    verify_fd_identity(&file, expected)?;
    drop(file);
    if cancel() {
        return Err(ReadErr::Cancelled);
    }
    Ok(hex(&hasher.finalize()))
}

/// Streaming SHA-256 of a whole file with identity verification before and
/// after reading. Returns (sha256 hex, identity).
pub fn hash_file_verified(
    path: &Path,
    cancel: &dyn Fn() -> bool,
) -> Result<(String, FileIdentity), String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "changed".to_string())?;
    if !meta.file_type().is_file() {
        return Err("not_regular".to_string());
    }
    let id = identity_from_meta(&meta);
    let mut bytes = 0u64;
    let hash = full_hash_inner(path, &id, cancel, &mut bytes).map_err(|e| match e {
        ReadErr::Cancelled => "cancelled".to_string(),
        ReadErr::Changed => "changed".to_string(),
        ReadErr::Unreadable => "unreadable".to_string(),
    })?;
    Ok((hash, id))
}

/// Verify one duplicate copy right before quarantine: identity must match the
/// scan snapshot (dev/ino/size/mtime/blocks) and the full SHA-256 must equal
/// the group hash. Returns Err codes: `changed`, `hash_mismatch`, `cancelled`,
/// `unreadable`.
pub fn verify_duplicate_copy(
    path: &Path,
    expected: &FileIdentity,
    expected_sha256: &str,
    cancel: &dyn Fn() -> bool,
) -> Result<(), String> {
    crate::access::record_security_verification(crate::access::ScanConsumer::Verification);
    let meta = fs::symlink_metadata(path).map_err(|_| "changed".to_string())?;
    if !meta.file_type().is_file() {
        return Err("changed".to_string());
    }
    let cur = identity_from_meta(&meta);
    if cur.dev != expected.dev
        || cur.ino != expected.ino
        || cur.size != expected.size
        || cur.mtime_ns != expected.mtime_ns
        || cur.blocks != expected.blocks
    {
        return Err("changed".to_string());
    }
    let mut bytes = 0u64;
    let hash = full_hash_inner(path, expected, cancel, &mut bytes).map_err(|e| match e {
        ReadErr::Cancelled => "cancelled".to_string(),
        ReadErr::Changed => "changed".to_string(),
        ReadErr::Unreadable => "unreadable".to_string(),
    })?;
    if hash != expected_sha256 {
        return Err("hash_mismatch".to_string());
    }
    Ok(())
}

/// Reference to the keep copy of a duplicate group, persisted in plans.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupKeepRef {
    pub path: String,
    pub identity: FileIdentity,
    pub sha256: String,
    pub size_bytes: u64,
}

/// Verify the keep copy still exists unchanged with the expected content.
pub fn verify_duplicate_keep(keep: &DupKeepRef, cancel: &dyn Fn() -> bool) -> Result<(), String> {
    if keep.identity.size != keep.size_bytes {
        return Err("changed".to_string());
    }
    verify_duplicate_copy(Path::new(&keep.path), &keep.identity, &keep.sha256, cancel)
}

type HardlinkMap = HashMap<(u64, u64, u64), Vec<(String, u64, u64)>>;

struct DupAnalyzeInput<'a> {
    candidates: Vec<Candidate>,
    hardlinks: HardlinkMap,
    roots: Vec<String>,
    min_size_bytes: u64,
    max_groups: usize,
    errors: DupErrorCounts,
    warnings: Vec<String>,
    invalid_roots: Vec<String>,
    cancelled: bool,
    truncated: bool,
    unconfirmed: u64,
    counters: ScanCounters,
    coverage: ScanCoverage,
    scan_id_parts: Vec<String>,
    started: std::time::Instant,
    started_ms: i64,
    fingerprints: Option<&'a mut DupFingerprintCache>,
}

fn compare_files_verified(
    rep_path: &Path,
    rep_ident: &FileIdentity,
    other_path: &Path,
    other_ident: &FileIdentity,
    cancel: &dyn Fn() -> bool,
    bytes_read: &mut u64,
) -> Result<bool, ReadErr> {
    let mut a = open_verified(rep_path, rep_ident)?;
    let mut b = open_verified(other_path, other_ident)?;
    crate::access::record_for(
        crate::access::ScanConsumer::Duplicates,
        crate::access::AccessKind::VerificationRead,
        1,
    );
    let mut buf_a = vec![0u8; 1024 * 1024];
    let mut buf_b = vec![0u8; 1024 * 1024];
    loop {
        if cancel() {
            return Err(ReadErr::Cancelled);
        }
        let na = read_full(&mut a, &mut buf_a)?;
        let nb = read_full(&mut b, &mut buf_b)?;
        if na != nb {
            return Ok(false);
        }
        if na == 0 {
            break;
        }
        if buf_a[..na] != buf_b[..nb] {
            return Ok(false);
        }
        *bytes_read += (na + nb) as u64;
        crate::access::record_for(
            crate::access::ScanConsumer::Duplicates,
            crate::access::AccessKind::ContentReadBytes,
            (na + nb) as u64,
        );
    }
    verify_fd_identity(&a, rep_ident)?;
    verify_fd_identity(&b, other_ident)?;
    Ok(true)
}

fn read_full(file: &mut fs::File, buf: &mut [u8]) -> Result<usize, ReadErr> {
    let mut total = 0usize;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => {
                total += n;
                if total == buf.len() {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ReadErr::Unreadable),
        }
    }
    Ok(total)
}

fn analyze_duplicates(
    input: DupAnalyzeInput<'_>,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DupProgress),
) -> DupScanResult {
    let DupAnalyzeInput {
        candidates,
        hardlinks,
        roots,
        min_size_bytes: min_size,
        max_groups: max_groups_opt,
        mut errors,
        mut warnings,
        invalid_roots,
        mut cancelled,
        mut truncated,
        mut unconfirmed,
        mut counters,
        mut coverage,
        scan_id_parts,
        started,
        started_ms,
        mut fingerprints,
    } = input;
    let cache_used = fingerprints.is_some();
    let mut fp_stats = DupFingerprintStats {
        cache_used,
        ..Default::default()
    };
    let mut sample_hashes: Vec<Option<String>> = vec![None; candidates.len()];
    let mut live_full: Vec<bool> = vec![false; candidates.len()];
    let emit = |phase: &str, done: u64, total: u64, bytes: u64| {
        progress(DupProgress {
            phase: phase.to_string(),
            files_done: done,
            files_total: total,
            bytes_hashed: bytes,
            elapsed_ms: started.elapsed().as_millis() as i64,
        });
    };

    // Stage 1: group by exact size.
    let mut by_size: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, c) in candidates.iter().enumerate() {
        by_size.entry(c.size).or_default().push(i);
    }
    let mut size_groups: Vec<Vec<usize>> = by_size.into_values().filter(|v| v.len() >= 2).collect();
    size_groups.sort_by_key(|g| std::cmp::Reverse(g.len()));
    let fp_total: u64 = size_groups.iter().map(|g| g.len() as u64).sum();

    // Stage 2: quick fingerprint within same size.
    let mut fp_groups: HashMap<(u64, String), Vec<usize>> = HashMap::new();
    let mut fp_done = 0u64;
    if !cancelled {
        emit("fingerprinting", 0, fp_total, 0);
        'fp: for group in &size_groups {
            for &idx in group {
                if cancel() {
                    cancelled = true;
                    break 'fp;
                }
                let c = &candidates[idx];
                // A cached sample is reused only when identity, size, mtime,
                // ctime, algorithm version and trusted-change metadata still
                // match the current candidate.
                let cached_sample = fingerprints
                    .as_deref()
                    .and_then(|cache| cache.valid_entry(c))
                    .and_then(|e| e.sample_hash.clone());
                if let Some(sample) = cached_sample {
                    fp_stats.sample_hits += 1;
                    sample_hashes[idx] = Some(sample.clone());
                    fp_groups.entry((c.size, sample)).or_default().push(idx);
                } else {
                    fp_stats.sample_misses += 1;
                    match quick_fingerprint_inner(&c.path, &c.identity, cancel) {
                        Ok(fp) => {
                            fp_stats.entries_updated += 1;
                            if let Some(cache) = fingerprints.as_deref_mut() {
                                let _ = cache.record_sample(c, fp.clone());
                            }
                            sample_hashes[idx] = Some(fp.clone());
                            fp_groups.entry((c.size, fp)).or_default().push(idx);
                        }
                        Err(ReadErr::Cancelled) => {
                            cancelled = true;
                            break 'fp;
                        }
                        Err(ReadErr::Changed) => unconfirmed += 1,
                        Err(ReadErr::Unreadable) => {
                            unconfirmed += 1;
                            errors.other += 1;
                        }
                    }
                }
                fp_done += 1;
                if fp_done.is_multiple_of(32) {
                    emit("fingerprinting", fp_done, fp_total, 0);
                }
            }
        }
        emit("fingerprinting", fp_done, fp_total, 0);
    }

    let mut fp_candidates: Vec<Vec<usize>> =
        fp_groups.into_values().filter(|v| v.len() >= 2).collect();
    fp_candidates.sort_by_key(|g| std::cmp::Reverse(g.len()));
    let hash_total: u64 = fp_candidates.iter().map(|g| g.len() as u64).sum();

    // Stage 3: full SHA-256.
    let mut full_groups: Vec<(u64, String, Vec<usize>)> = Vec::new();
    let mut bytes_hashed = 0u64;
    let mut hash_done = 0u64;
    if !cancelled {
        emit("hashing", 0, hash_total, 0);
        'full: for group in &fp_candidates {
            let mut by_hash: HashMap<String, Vec<usize>> = HashMap::new();
            for &idx in group {
                if cancel() {
                    cancelled = true;
                    break 'full;
                }
                let c = &candidates[idx];
                let sample = sample_hashes[idx].as_deref().unwrap_or_default();
                let cached_full = fingerprints
                    .as_deref()
                    .and_then(|cache| cache.valid_entry(c))
                    .and_then(|e| {
                        if e.sample_hash.as_deref() == Some(sample) {
                            e.full_hash.clone()
                        } else {
                            None
                        }
                    });
                if let Some(hash) = cached_full {
                    fp_stats.full_hits += 1;
                    fp_stats.bytes_reused_estimate = fp_stats
                        .bytes_reused_estimate
                        .saturating_add(c.size);
                    by_hash.entry(hash).or_default().push(idx);
                } else {
                    fp_stats.full_misses += 1;
                    fp_stats.full_hash_reads += 1;
                    match full_hash_inner(&c.path, &c.identity, cancel, &mut bytes_hashed) {
                        Ok(h) => {
                            live_full[idx] = true;
                            fp_stats.entries_updated += 1;
                            if let Some(cache) = fingerprints.as_deref_mut() {
                                let _ = cache.record_full(c, Some(sample), h.clone());
                            }
                            by_hash.entry(h).or_default().push(idx);
                        }
                        Err(ReadErr::Cancelled) => {
                            cancelled = true;
                            break 'full;
                        }
                        Err(ReadErr::Changed) => unconfirmed += 1,
                        Err(ReadErr::Unreadable) => {
                            unconfirmed += 1;
                            errors.other += 1;
                        }
                    }
                }
                hash_done += 1;
                if hash_done.is_multiple_of(4) {
                    emit("hashing", hash_done, hash_total, bytes_hashed);
                }
            }
            for (hash, members) in by_hash {
                if members.len() >= 2 {
                    let size = candidates[members[0]].size;
                    full_groups.push((size, hash, members));
                }
            }
        }
        emit("hashing", hash_done, hash_total, bytes_hashed);
    }

    // Stage 4: final content confirmation. Features (groups fully hashed from
    // live bytes this scan) get a streaming byte-for-byte comparison against
    // one representative copy (bounded 1 MiB buffers, cancel-aware, identity
    // re-checked before/after reading). Groups that reuse at least one
    // persistent full hash skip this extra read: the cached SHA-256 was
    // validated against identity/size/mtime/ctime/algorithm and execution
    // re-verifies full hashes before quarantine.
    let mut compared_bytes = 0u64;
    let mut confirmed_groups: Vec<(u64, String, Vec<usize>)> = Vec::new();
    let mut compare_groups: Vec<(u64, String, Vec<usize>)> = Vec::new();
    for (size, hash, members) in full_groups {
        if cache_used && members.iter().any(|i| !live_full[*i]) {
            fp_stats.bytes_skipped_compare = fp_stats
                .bytes_skipped_compare
                .saturating_add(size.saturating_mul(members.len() as u64));
            confirmed_groups.push((size, hash, members));
        } else {
            compare_groups.push((size, hash, members));
        }
    }
    let compare_total: u64 = compare_groups
        .iter()
        .map(|(_, _, m)| m.len().saturating_sub(1) as u64)
        .sum();
    if !cancelled {
        emit("comparing", 0, compare_total, bytes_hashed);
        let mut done = 0u64;
        'cmp: for (size, hash, members) in compare_groups {
            let rep_idx = members[0];
            let rep = &candidates[rep_idx];
            let mut kept: Vec<usize> = vec![rep_idx];
            for &idx in members.iter().skip(1) {
                if cancel() {
                    cancelled = true;
                    break 'cmp;
                }
                let other = &candidates[idx];
                match compare_files_verified(
                    &rep.path,
                    &rep.identity,
                    &other.path,
                    &other.identity,
                    cancel,
                    &mut compared_bytes,
                ) {
                    Ok(true) => kept.push(idx),
                    Ok(false) => {
                        unconfirmed += 1;
                    }
                    Err(ReadErr::Cancelled) => {
                        cancelled = true;
                        break 'cmp;
                    }
                    Err(ReadErr::Changed) => unconfirmed += 1,
                    Err(ReadErr::Unreadable) => {
                        unconfirmed += 1;
                        errors.other += 1;
                    }
                }
                done += 1;
                if done.is_multiple_of(4) {
                    emit("comparing", done, compare_total, bytes_hashed);
                }
            }
            if kept.len() >= 2 {
                confirmed_groups.push((size, hash, kept));
            }
        }
        emit("comparing", done, compare_total, bytes_hashed);
    }
    let full_groups = confirmed_groups;
    errors.unconfirmed = unconfirmed;
    fp_stats.bytes_hashed = bytes_hashed;

    // Build groups: choose recommended keep = earliest mtime, then path.
    let mut groups: Vec<DupGroup> = Vec::new();
    for (size, hash, members) in &full_groups {
        let mut copies: Vec<DupCopy> = members
            .iter()
            .map(|&idx| {
                let c = &candidates[idx];
                let hardlink_paths = hardlinks
                    .get(&(c.identity.dev, c.identity.ino_hi, c.identity.ino))
                    .map(|paths| {
                        paths
                            .iter()
                            .filter(|(p, _, _)| p != &c.path_str)
                            .map(|(p, _, _)| p.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                DupCopy {
                    path: c.path_str.clone(),
                    name: c.name.clone(),
                    dir: c.dir.clone(),
                    size_bytes: c.size,
                    allocated_bytes: c.identity.blocks.saturating_mul(512),
                    mtime_ms: c.mtime_ms,
                    identity: c.identity.clone(),
                    warning_tags: c.warning_tags.clone(),
                    hardlink_paths,
                    selectable: true,
                    recommended_keep: false,
                }
            })
            .collect();
        copies.sort_by(|a, b| {
            a.mtime_ms
                .cmp(&b.mtime_ms)
                .then_with(|| a.path.cmp(&b.path))
        });
        if let Some(first) = copies.first_mut() {
            first.recommended_keep = true;
        }
        let keep_index = 0usize;
        let total_logical: u64 = copies.iter().map(|c| c.size_bytes).sum();
        let total_allocated: u64 = copies.iter().map(|c| c.allocated_bytes).sum();
        let reclaimable: u64 = copies
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != keep_index)
            // A copy that still has other hard links only frees space when the
            // last link is removed; keep the estimate conservative.
            .filter(|(_, c)| c.identity.nlink <= 1)
            .map(|(_, c)| c.allocated_bytes)
            .sum();
        groups.push(DupGroup {
            id: fnv1a_hex(&["dupgroup", hash, &size.to_string()]),
            sha256: hash.clone(),
            size_bytes: *size,
            total_logical_bytes: total_logical,
            total_allocated_bytes: total_allocated,
            reclaimable_estimated_bytes: reclaimable,
            clone_uncertain: true,
            keep_index,
            copies,
        });
    }
    groups.sort_by(|a, b| {
        b.reclaimable_estimated_bytes
            .cmp(&a.reclaimable_estimated_bytes)
            .then_with(|| a.id.cmp(&b.id))
    });
    let max_groups = max_groups_opt.max(1);
    if groups.len() > max_groups {
        groups.truncate(max_groups);
        truncated = true;
        warnings.push("重复文件分组数量超过上限，结果已截断；请缩小扫描范围".to_string());
    }
    let duplicate_file_count: u32 = groups.iter().map(|g| g.copies.len() as u32).sum();
    let reclaimable_estimated_bytes: u64 =
        groups.iter().map(|g| g.reclaimable_estimated_bytes).sum();

    let mut hardlink_groups: Vec<DupHardlinkGroup> = hardlinks
        .iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .map(|((dev, _hi, ino), paths)| {
            let size = paths[0].1;
            let alloc = paths[0].2;
            DupHardlinkGroup {
                id: fnv1a_hex(&["duphardlink", &dev.to_string(), &ino.to_string()]),
                dev: *dev,
                ino: *ino,
                size_bytes: size,
                allocated_bytes: alloc,
                paths: paths.iter().map(|(p, _, _)| p.clone()).collect(),
                note: "这些路径是同一文件的硬链接，不是重复副本；清理任一路径不会释放空间"
                    .to_string(),
            }
        })
        .collect();
    hardlink_groups.sort_by_key(|b| std::cmp::Reverse(b.allocated_bytes));

    let duration_ms = started.elapsed().as_millis() as i64;
    let state = if roots.is_empty() {
        "failed"
    } else if cancelled {
        "cancelled"
    } else {
        "completed"
    };
    emit("done", 0, 0, bytes_hashed);
    let candidates_scanned = candidates.len() as u64;
    counters.hash_bytes_read = bytes_hashed;
    counters.bytes_read = counters
        .bytes_read
        .saturating_add(bytes_hashed + compared_bytes);
    counters.elapsed_ms = duration_ms;
    let own_partial_reason = if state == "failed" {
        Some("invalid_roots".to_string())
    } else if cancelled {
        Some("scan_cancelled".to_string())
    } else if truncated {
        Some("candidate_or_group_limit_truncated".to_string())
    } else if errors.permission_denied > 0 {
        Some("permission_partial".to_string())
    } else if errors.not_found + errors.other > 0 {
        Some("io_errors_partial".to_string())
    } else if errors.skipped_special_paths > 0 {
        Some("special_path_skipped".to_string())
    } else {
        None
    };
    if counters.snapshot_reused {
        // Snapshot-derived dupes must preserve the source snapshot's partial
        // state, skip/permission counters and scanned totals: reusing a
        // permission-partial disk snapshot must never flip to "complete".
        let own_skipped = errors.skipped_dirs
            + errors.permission_denied
            + errors.skipped_special_paths
            + errors.skipped_scan_excluded;
        let terminal = state == "failed" || cancelled || truncated;
        let final_partial = if terminal {
            own_partial_reason
        } else {
            coverage.partial_reason.clone().or(own_partial_reason)
        };
        let base_complete = coverage.complete;
        coverage.skipped_items = coverage.skipped_items.max(own_skipped);
        coverage.cloud_placeholders = coverage
            .cloud_placeholders
            .max(errors.skipped_cloud_placeholders);
        coverage.complete = state == "completed" && final_partial.is_none() && base_complete;
        coverage.partial_reason = final_partial;
    } else {
        coverage.skipped_items = errors.skipped_dirs
            + errors.permission_denied
            + errors.skipped_special_paths
            + errors.skipped_scan_excluded;
        coverage.permission_denied_dirs = errors.permission_denied;
        coverage.system_protected_skips = errors.skipped_dirs;
        coverage.user_excluded_items = errors.skipped_scan_excluded;
        coverage.cloud_placeholders = errors.skipped_cloud_placeholders;
        coverage.special_path_skips = errors.skipped_special_paths;
        coverage.total_allocated_bytes =
            groups.iter().map(|g| g.total_allocated_bytes).sum::<u64>();
        coverage.total_logical_bytes = groups.iter().map(|g| g.total_logical_bytes).sum::<u64>();
        coverage.complete = state == "completed" && own_partial_reason.is_none();
        coverage.partial_reason = own_partial_reason;
    }
    coverage.counters = counters.clone();
    DupScanResult {
        scan_id: fnv1a_hex(&scan_id_parts.iter().map(|s| s.as_str()).collect::<Vec<_>>()),
        scanned_at_ms: started_ms,
        duration_ms,
        roots,
        min_size_bytes: min_size,
        state: state.to_string(),
        cancelled,
        groups,
        hardlink_groups,
        duplicate_file_count,
        reclaimable_estimated_bytes,
        candidates_scanned,
        unconfirmed_count: unconfirmed,
        bytes_hashed,
        truncated,
        max_groups,
        errors,
        warnings,
        invalid_roots,
        clone_uncertain: true,
        coverage: Some(coverage),
        counters,
        fingerprint_stats: fp_stats,
    }
}

#[allow(clippy::too_many_arguments)]
fn enumerate_candidates(
    roots: &[PathBuf],
    opts: &DupScanOptions,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
    emit: &dyn Fn(&str, u64, u64, u64),
    counters: &mut ScanCounters,
    errors: &mut DupErrorCounts,
    truncated: &mut bool,
    cancelled: &mut bool,
    unconfirmed: &mut u64,
) -> (Vec<Candidate>, HardlinkMap) {
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut hardlinks: HardlinkMap = HashMap::new();
    let min_size = opts.min_size_bytes;
    let max_candidates = opts.max_candidates.max(2);
    let max_size = opts.max_size_bytes.unwrap_or(u64::MAX);
    emit("enumerating", 0, 0, 0);
    'roots: for root in roots {
        let root_dev = fs::symlink_metadata(root).map(|m| m.dev()).unwrap_or(0);
        let mut stack: VecDeque<(PathBuf, bool)> = VecDeque::new();
        stack.push_back((root.clone(), false));
        while let Some((dir, in_repo)) = stack.pop_back() {
            if cancel() {
                *cancelled = true;
                break 'roots;
            }
            // Skip current-user Library entirely for duplicate scanning.
            if let Some(h) = home {
                if dir == h.join("Library") {
                    errors.skipped_dirs += 1;
                    continue;
                }
            }
            let rd = match fs::read_dir(&dir) {
                Ok(rd) => {
                    counters.directories_enumerated += 1;
                    rd
                }
                Err(e) => {
                    match e.kind() {
                        std::io::ErrorKind::PermissionDenied => errors.permission_denied += 1,
                        std::io::ErrorKind::NotFound => errors.not_found += 1,
                        _ => errors.other += 1,
                    }
                    continue;
                }
            };
            let mut entries: Vec<(PathBuf, String, fs::Metadata)> = Vec::new();
            for entry in rd {
                if cancel() {
                    *cancelled = true;
                    break;
                }
                let Ok(entry) = entry else {
                    errors.other += 1;
                    continue;
                };
                let p = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                counters.metadata_lookups += 1;
                match fs::symlink_metadata(&p) {
                    Ok(meta) => entries.push((p, name, meta)),
                    Err(e) => {
                        if e.kind() == std::io::ErrorKind::PermissionDenied {
                            errors.permission_denied += 1;
                        } else {
                            errors.other += 1;
                        }
                    }
                }
            }
            if *cancelled {
                break 'roots;
            }
            let has_git = in_repo || entries.iter().any(|(_, n, m)| n == ".git" && m.is_dir());
            for (path, name, meta) in entries {
                if cancel() {
                    *cancelled = true;
                    break 'roots;
                }
                if policy.is_excluded(&path) {
                    errors.skipped_scan_excluded += 1;
                    continue;
                }
                let ft = meta.file_type();
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    if meta.dev() != root_dev {
                        errors.skipped_dirs += 1;
                        continue;
                    }
                    if crate::scope::is_pseudo_scan_path(&path)
                        || crate::scope::is_system_metadata_dir(&name)
                    {
                        errors.skipped_dirs += 1;
                        continue;
                    }
                    if path.to_str().is_none() {
                        errors.skipped_special_paths += 1;
                        continue;
                    }
                    if name.starts_with('.') {
                        continue;
                    }
                    if SKIP_DIR_NAMES.iter().any(|s| s.eq_ignore_ascii_case(&name)) {
                        errors.skipped_dirs += 1;
                        continue;
                    }
                    if is_package_dir_name(&name) {
                        errors.skipped_dirs += 1;
                        continue;
                    }
                    if let Some(h) = home {
                        if path == h.join("Library")
                            || path == h.join("Library/Mobile Documents")
                            || path == h.join("Library/CloudStorage")
                            || path == h.join(".Trash")
                        {
                            errors.skipped_dirs += 1;
                            continue;
                        }
                    }
                    stack.push_back((path, has_git));
                    continue;
                }
                if !ft.is_file() {
                    continue;
                }
                counters.files_enumerated += 1;
                let size = meta.len();
                if size == 0 || size < min_size || size > max_size {
                    continue;
                }
                if path.to_str().is_none() {
                    errors.skipped_special_paths += 1;
                    continue;
                }
                if meta.is_dataless() {
                    errors.skipped_cloud_placeholders += 1;
                    continue;
                }
                if is_skipped_file_name(&name, home, &path) {
                    continue;
                }
                if policy.is_protected(&path).is_some() || policy.is_excluded(&path) {
                    continue; // never read or list protected/excluded files
                }
                let nlink = meta.nlink();
                if nlink > 1 {
                    let key = (meta.dev(), 0u64, meta.ino());
                    let first_link = !hardlinks.contains_key(&key);
                    hardlinks.entry(key).or_default().push((
                        path.to_string_lossy().into_owned(),
                        size,
                        meta.blocks().saturating_mul(512),
                    ));
                    // One representative per file object participates in content
                    // comparison; extra hard links are aliases, not copies.
                    if !first_link {
                        continue;
                    }
                }
                if candidates.len() >= max_candidates {
                    *truncated = true;
                    break 'roots;
                }
                let identity = identity_from_meta(&meta);
                let path_str = path.to_string_lossy().into_owned();
                let dir = path
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let warning_tags = tags_for(&path, home, has_git);
                candidates.push(Candidate {
                    path,
                    path_str,
                    name,
                    dir,
                    size,
                    identity,
                    mtime_ms: meta_mtime_ms(&meta),
                    ctime_ns: meta.ctime_ns(),
                    warning_tags,
                });
            }
        }
    }
    let _ = unconfirmed;
    (candidates, hardlinks)
}

fn base_coverage(roots: &[PathBuf], counters: &ScanCounters) -> ScanCoverage {
    let displays: Vec<String> = roots
        .iter()
        .map(|r| r.to_string_lossy().into_owned())
        .collect();
    ScanCoverage {
        scope_kind: "directories".to_string(),
        scope_label_key: "cleanup.scope.directories".to_string(),
        roots_scanned: displays.clone(),
        roots_display: displays,
        volumes_scanned: roots.len() as u32,
        counters: counters.clone(),
        ..Default::default()
    }
}

/// Scan roots for duplicate files. Duplicate discovery only — never
/// automatically selects or removes any copy.
pub fn scan_duplicates(
    opts: &DupScanOptions,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DupProgress),
) -> DupScanResult {
    scan_duplicates_with_cache(opts, home, policy, cancel, progress, None)
}

pub fn scan_duplicates_with_cache(
    opts: &DupScanOptions,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DupProgress),
    cache: Option<&mut DupFingerprintCache>,
) -> DupScanResult {
    let started = std::time::Instant::now();
    let started_ms = now_ms();
    let mut invalid_roots: Vec<String> = Vec::new();
    let mut roots: Vec<PathBuf> = Vec::new();
    for r in &opts.roots {
        match validate_root(Path::new(r), home) {
            Ok(p) => {
                if !roots.contains(&p) {
                    roots.push(p);
                }
            }
            Err(msg) => invalid_roots.push(format!("{r}: {msg}")),
        }
    }
    // Drop nested/duplicate roots so a file is never enumerated twice.
    roots.sort_by_key(|p| p.components().count());
    let mut unique_roots: Vec<PathBuf> = Vec::new();
    for r in roots {
        if unique_roots.iter().any(|p| r.starts_with(p)) {
            continue;
        }
        unique_roots.push(r);
    }
    let roots = unique_roots;
    let emit = |phase: &str, done: u64, total: u64, bytes: u64| {
        progress(DupProgress {
            phase: phase.to_string(),
            files_done: done,
            files_total: total,
            bytes_hashed: bytes,
            elapsed_ms: started.elapsed().as_millis() as i64,
        })
    };
    let mut errors = DupErrorCounts::default();
    let warnings: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut cancelled = false;
    let mut unconfirmed = 0u64;
    let mut counters = ScanCounters {
        cache_misses: 1,
        ..Default::default()
    };
    let (candidates, hardlinks) = enumerate_candidates(
        &roots,
        opts,
        home,
        policy,
        cancel,
        &emit,
        &mut counters,
        &mut errors,
        &mut truncated,
        &mut cancelled,
        &mut unconfirmed,
    );
    let coverage = base_coverage(&roots, &counters);
    let root_strings: Vec<String> = roots
        .iter()
        .map(|r| r.to_string_lossy().into_owned())
        .collect();
    analyze_duplicates(
        DupAnalyzeInput {
            candidates,
            hardlinks,
            roots: root_strings.clone(),
            min_size_bytes: opts.min_size_bytes,
            max_groups: opts.max_groups,
            errors,
            warnings,
            invalid_roots,
            cancelled,
            truncated,
            unconfirmed,
            counters,
            coverage,
            scan_id_parts: vec![
                "dupscan".to_string(),
                started_ms.to_string(),
                root_strings.join("|"),
            ],
            started,
            started_ms,
            fingerprints: cache,
        },
        cancel,
        progress,
    )
}

/// Scan resolved scope roots (already validated by `scope::resolve_scope`).
pub fn scan_duplicates_resolved_roots(
    roots: &[String],
    min_size_bytes: u64,
    max_groups: usize,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DupProgress),
) -> DupScanResult {
    scan_duplicates_resolved_roots_with_cache(
        roots,
        min_size_bytes,
        max_groups,
        home,
        policy,
        cancel,
        progress,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn scan_duplicates_resolved_roots_with_cache(
    roots: &[String],
    min_size_bytes: u64,
    max_groups: usize,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DupProgress),
    cache: Option<&mut DupFingerprintCache>,
) -> DupScanResult {
    let started = std::time::Instant::now();
    let started_ms = now_ms();
    let mut valid: Vec<PathBuf> = Vec::new();
    let mut invalid_roots: Vec<String> = Vec::new();
    for raw in roots {
        let p = PathBuf::from(raw);
        if p.to_str().is_none() || !p.is_dir() || crate::scope::is_pseudo_scan_path(&p) {
            invalid_roots.push(format!("{raw}: invalid_or_unreadable"));
            continue;
        }
        let canon = fs::canonicalize(&p).unwrap_or(p);
        if !valid.contains(&canon) {
            valid.push(canon);
        }
    }
    let opts = DupScanOptions {
        roots: roots.to_vec(),
        min_size_bytes,
        max_size_bytes: None,
        max_candidates: 500_000,
        max_groups,
    };
    let emit = |phase: &str, done: u64, total: u64, bytes: u64| {
        progress(DupProgress {
            phase: phase.to_string(),
            files_done: done,
            files_total: total,
            bytes_hashed: bytes,
            elapsed_ms: started.elapsed().as_millis() as i64,
        })
    };
    let mut errors = DupErrorCounts::default();
    let warnings: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut cancelled = false;
    let mut unconfirmed = 0u64;
    let mut counters = ScanCounters {
        cache_misses: 1,
        ..Default::default()
    };
    let (candidates, hardlinks) = enumerate_candidates(
        &valid,
        &opts,
        home,
        policy,
        cancel,
        &emit,
        &mut counters,
        &mut errors,
        &mut truncated,
        &mut cancelled,
        &mut unconfirmed,
    );
    let coverage = base_coverage(&valid, &counters);
    let root_strings: Vec<String> = roots.to_vec();
    analyze_duplicates(
        DupAnalyzeInput {
            candidates,
            hardlinks,
            roots: root_strings.clone(),
            min_size_bytes,
            max_groups,
            errors,
            warnings,
            invalid_roots,
            cancelled,
            truncated,
            unconfirmed,
            counters,
            coverage,
            scan_id_parts: vec![
                "dupscan".to_string(),
                started_ms.to_string(),
                root_strings.join("|"),
            ],
            started,
            started_ms,
            fingerprints: cache,
        },
        cancel,
        progress,
    )
}

/// Derive duplicate candidates from the shared disk snapshot (no directory
/// enumeration / no lstat). Content fingerprint/hash/byte-comparison still
/// runs on the candidates; cloud placeholders are never opened.
pub fn scan_duplicates_from_snapshot(
    snap: &ScanSnapshot,
    opts: &DupScanOptions,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DupProgress),
) -> DupScanResult {
    scan_duplicates_from_snapshot_with_cache(snap, opts, home, policy, cancel, progress, None)
}

#[allow(clippy::too_many_arguments)]
pub fn scan_duplicates_from_snapshot_with_cache(
    snap: &ScanSnapshot,
    opts: &DupScanOptions,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DupProgress),
    cache: Option<&mut DupFingerprintCache>,
) -> DupScanResult {
    let started = std::time::Instant::now();
    let started_ms = now_ms();
    let mut errors = DupErrorCounts::default();
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut hardlinks: HardlinkMap = HashMap::new();
    let mut truncated = false;
    let mut cancelled = false;
    let min_size = opts.min_size_bytes;
    let max_size = opts.max_size_bytes.unwrap_or(u64::MAX);
    let max_candidates = opts.max_candidates.max(2);
    let mut dir_ok = vec![false; snap.dirs.len()];
    let mut dir_git = vec![false; snap.dirs.len()];
    for (i, d) in snap.dirs.iter().enumerate() {
        dir_ok[i] = !d.removed && (d.flags & DIR_DUPES_SKIP == 0);
        dir_git[i] = d.flags & DIR_HAS_GIT != 0;
    }
    let emit = |phase: &str, done: u64, total: u64, bytes: u64| {
        progress(DupProgress {
            phase: phase.to_string(),
            files_done: done,
            files_total: total,
            bytes_hashed: bytes,
            elapsed_ms: started.elapsed().as_millis() as i64,
        })
    };
    emit("enumerating", 0, 0, 0);
    'files: for sf in &snap.files {
        if cancel() {
            cancelled = true;
            break;
        }
        if !dir_ok.get(sf.dir as usize).copied().unwrap_or(false) {
            continue;
        }
        if sf.size == 0 || sf.size < min_size || sf.size > max_size {
            continue;
        }
        let Some(path) = snap.file_path(sf) else {
            continue;
        };
        if is_skipped_file_name(&sf.name, home, &path) {
            continue;
        }
        if sf.flags & FILE_DATALESS != 0 {
            errors.skipped_cloud_placeholders += 1;
            continue;
        }
        if policy.is_protected(&path).is_some() || policy.is_excluded(&path) {
            continue;
        }
        if sf.nlink > 1 {
            let key = (sf.dev, sf.ino_hi, sf.ino);
            let first_link = !hardlinks.contains_key(&key);
            hardlinks.entry(key).or_default().push((
                path.to_string_lossy().into_owned(),
                sf.size,
                sf.allocated,
            ));
            if !first_link {
                continue;
            }
        }
        if candidates.len() >= max_candidates {
            truncated = true;
            break 'files;
        }
        let identity = FileIdentity {
            dev: sf.dev,
            ino: sf.ino,
            ino_hi: sf.ino_hi,
            size: sf.size,
            mtime_ns: (sf.mtime_ms / 1000)
                .saturating_mul(1_000_000_000)
                .saturating_add(sf.mtime_nsec),
            nlink: sf.nlink as u64,
            blocks: sf.allocated / 512,
            regular: true,
        };
        let path_str = path.to_string_lossy().into_owned();
        let dir = path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let in_repo = dir_git.get(sf.dir as usize).copied().unwrap_or(false);
        let warning_tags = tags_for(&path, home, in_repo);
        candidates.push(Candidate {
            path,
            path_str,
            name: sf.name.clone(),
            dir,
            size: sf.size,
            identity,
            mtime_ms: sf.mtime_ms,
            ctime_ns: sf
                .ctime_ms
                .saturating_mul(1_000_000)
                .saturating_add(sf.ctime_nsec),
            warning_tags,
        });
    }
    let counters = ScanCounters {
        directories_enumerated: 0,
        files_enumerated: 0,
        metadata_lookups: 0,
        cache_hits: 1,
        cache_misses: 0,
        snapshot_reused: true,
        snapshot_reuse_reason: Some("exact_snapshot_match".to_string()),
        ..Default::default()
    };
    let mut coverage = snap.coverage_from_meta();
    coverage.scope_kind = snap.meta.scope_kind.clone();
    coverage.scope_label_key = snap.meta.scope_label_key.clone();
    coverage.snapshot_id = Some(snap.meta.snapshot_id.clone());
    coverage.snapshot_min_recorded_bytes = snap.meta.min_recorded_size_bytes;
    coverage.counters = counters.clone();
    let root_strings: Vec<String> = opts.roots.clone();
    analyze_duplicates(
        DupAnalyzeInput {
            candidates,
            hardlinks,
            roots: root_strings.clone(),
            min_size_bytes: min_size,
            max_groups: opts.max_groups,
            errors,
            warnings: Vec::new(),
            invalid_roots: Vec::new(),
            cancelled,
            truncated,
            unconfirmed: 0,
            counters,
            coverage,
            scan_id_parts: vec![
                "dupscan".to_string(),
                snap.meta.snapshot_id.clone(),
                started_ms.to_string(),
            ],
            started,
            started_ms,
            fingerprints: cache,
        },
        cancel,
        progress,
    )
}

/// Unused import guard (keeps the shared error type referenced for API
/// compatibility if large-file error counts are aliased in views).
pub type DupErrorAlias = LargeErrorCounts;
/// Cheap keep-copy presence check (identity only, no re-hash). Used after each
/// copy is moved so a group stops immediately if the keep copy disappears.
pub fn verify_duplicate_keep_present(keep: &DupKeepRef) -> Result<(), String> {
    let meta = fs::symlink_metadata(&keep.path).map_err(|_| "changed".to_string())?;
    if !meta.file_type().is_file() {
        return Err("changed".to_string());
    }
    let cur = identity_from_meta(&meta);
    if cur.dev != keep.identity.dev
        || cur.ino != keep.identity.ino
        || cur.size != keep.identity.size
        || cur.mtime_ns != keep.identity.mtime_ns
        || cur.blocks != keep.identity.blocks
    {
        return Err("changed".to_string());
    }
    Ok(())
}
