//! Unified read-only file inventory engine.
//!
//! One traversal produces entries that derive accounting, project sizing and
//! the persistent index. macOS uses `getattrlistbulk(2)` with a bounded
//! worker pool; Windows uses `GetFileInformationByHandleEx` (implemented in
//! `inventory::windows`); other platforms fall back to a real `read_dir` +
//! `lstat` implementation (never placeholder metadata).

use std::collections::VecDeque;
use std::ffi::OsStr;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use crate::fsmeta::MetaExt;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos;

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn macos_test_clonefile(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    macos::clonefile_test(src, dst)
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    Other,
}

impl EntryKind {
    pub fn as_u8(self) -> u8 {
        match self {
            EntryKind::File => 0,
            EntryKind::Dir => 1,
            EntryKind::Symlink => 2,
            EntryKind::Other => 3,
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(EntryKind::File),
            1 => Some(EntryKind::Dir),
            2 => Some(EntryKind::Symlink),
            3 => Some(EntryKind::Other),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventoryErrorKind {
    PermissionDenied,
    NotFound,
    Other,
}

impl InventoryErrorKind {
    pub fn label(self) -> &'static str {
        match self {
            InventoryErrorKind::PermissionDenied => "permission_denied",
            InventoryErrorKind::NotFound => "not_found",
            InventoryErrorKind::Other => "other",
        }
    }
}

/// macOS APFS extended flags returned by `ATTR_CMNEXT_EXT_FLAGS`.
pub const EF_MAY_SHARE_BLOCKS: u64 = 0x1;
pub const EF_IS_SPARSE: u64 = 0x10;
pub const EF_SHARES_ALL_BLOCKS: u64 = 0x40;

#[derive(Debug, Clone, Copy)]
pub struct InventoryEntry<'a> {
    pub name: &'a OsStr,
    pub kind: EntryKind,
    pub dev: u64,
    pub ino: u64,
    /// High 64 bits for platforms with 128-bit file ids (Windows ReFS).
    /// Always 0 on Unix/macOS.
    pub ino_hi: u64,
    /// False when the platform could not provide a stable file identity
    /// (`ino` must not be interpreted as a real object id in that case).
    pub identity_known: bool,
    pub nlink: u64,
    /// False when the platform did not report a link count (Windows bulk
    /// directory enumeration); never fabricate `nlink = 1`.
    pub nlink_known: bool,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    /// False when allocation size is unknown; `allocated_bytes == 0` is only
    /// a real zero when this is true.
    pub allocated_known: bool,
    pub mtime_ns: Option<i64>,
    /// Metadata change time (macOS `st_ctime` / NTFS ChangeTime).
    pub ctime_ns: Option<i64>,
    /// Platform file flags (macOS st_flags / attrlist ATTR_CMN_FLAGS).
    pub flags: u32,
    pub dataless: bool,
    /// APFS clone identifier (0 when the platform/filesystem did not report it).
    pub clone_id: u64,
    pub clone_known: bool,
    /// APFS full-clone reference count (1 = not cloned).
    pub clone_ref_count: u32,
    /// macOS extended flags (`EF_*`); 0 when not reported.
    pub ext_flags: u64,
}

impl InventoryEntry<'_> {
    pub fn is_cloud_placeholder(&self) -> bool {
        self.dataless || (self.flags & 0x4000_0000 != 0)
    }

    pub fn is_sparse(&self) -> bool {
        self.ext_flags & EF_IS_SPARSE != 0
    }

    /// True when another file is known to share all of this file's blocks
    /// (APFS full clone). `EstimatedReclaimableBytes` must not treat such a
    /// file as independently reclaimable.
    pub fn is_full_clone_shared(&self) -> bool {
        self.clone_known && self.ext_flags & EF_SHARES_ALL_BLOCKS != 0 && self.clone_ref_count > 1
    }

    /// True when the filesystem reports that blocks *may* be shared, but the
    /// exact shared range is not exposed (partial clone / copy-on-write).
    pub fn is_maybe_shared(&self) -> bool {
        self.clone_known
            && self.ext_flags & EF_MAY_SHARE_BLOCKS != 0
            && !self.is_full_clone_shared()
    }
}

/// Per-worker sink. Implementations accumulate locally and are merged once at
/// the end, avoiding per-entry locking.
pub trait InventorySink: Default + Send + Sized {
    fn record(&mut self, parent: &Path, entry: &InventoryEntry<'_>);
    fn record_error(&mut self, path: &Path, kind: InventoryErrorKind, message: &str);
    fn merge(&mut self, other: Self);
}

pub struct InventoryOptions<'a> {
    pub root: &'a Path,
    pub concurrency: usize,
    pub same_device: bool,
    pub skip: Option<&'a (dyn Fn(&Path) -> bool + Sync)>,
    pub cancel: Option<&'a (dyn Fn() -> bool + Sync)>,
    /// On macOS, prevent dataless (cloud placeholder) materialization process-wide.
    pub disable_dataless_materialization: bool,
    /// Optional progress counter incremented in batches of 256 entries.
    pub entries_counter: Option<&'a AtomicU64>,
    /// Diagnostic consumer tag for access metrics.
    pub consumer: crate::access::ScanConsumer,
}

impl<'a> InventoryOptions<'a> {
    pub fn simple(root: &'a Path) -> Self {
        Self {
            root,
            concurrency: 1,
            same_device: true,
            skip: None,
            cancel: None,
            disable_dataless_materialization: true,
            entries_counter: None,
            consumer: crate::access::ScanConsumer::Inventory,
        }
    }
}

/// Serial options for callers whose skip/cancel closures are not `Sync`.
/// Prefer `InventoryOptions` (bounded parallel, Sync closures) for production
/// paths; `SerialInventoryOptions` remains for legacy non-Sync callers.
pub struct SerialInventoryOptions<'a> {
    pub root: &'a Path,
    pub same_device: bool,
    pub skip: Option<&'a dyn Fn(&Path) -> bool>,
    pub cancel: Option<&'a dyn Fn() -> bool>,
    pub disable_dataless_materialization: bool,
    /// Optional progress counter incremented in batches of 256 entries.
    pub entries_counter: Option<&'a AtomicU64>,
    /// Diagnostic consumer tag for access metrics.
    pub consumer: crate::access::ScanConsumer,
}

impl<'a> SerialInventoryOptions<'a> {
    pub fn simple(root: &'a Path) -> Self {
        Self {
            root,
            same_device: true,
            skip: None,
            cancel: None,
            disable_dataless_materialization: true,
            entries_counter: None,
            consumer: crate::access::ScanConsumer::Inventory,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InventoryStats {
    pub dirs_enumerated: u64,
    pub entries: u64,
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub other: u64,
    pub errors: u64,
    pub bulk_calls: u64,
    pub metadata_calls: u64,
    /// Entries where the bulk record lacked a required attribute and a precise
    /// `lstat` backfill was performed.
    pub metadata_backfills: u64,
    /// Directories that fell back to the std enumerator (unsupported FS/open).
    pub bulk_fallback_dirs: u64,
    /// Alias directory entries (firmlinks/bind mounts) recorded but not
    /// descended a second time.
    pub duplicate_dirs_skipped: u64,
    pub used_bulk: bool,
    /// True when the bulk call also returned APFS clone attributes.
    pub clone_attrs: bool,
    pub cancelled: bool,
}

impl InventoryStats {
    fn merge(&mut self, o: &InventoryStats) {
        self.dirs_enumerated += o.dirs_enumerated;
        self.entries += o.entries;
        self.files += o.files;
        self.dirs += o.dirs;
        self.symlinks += o.symlinks;
        self.other += o.other;
        self.errors += o.errors;
        self.bulk_calls += o.bulk_calls;
        self.metadata_calls += o.metadata_calls;
        self.metadata_backfills += o.metadata_backfills;
        self.bulk_fallback_dirs += o.bulk_fallback_dirs;
        self.duplicate_dirs_skipped += o.duplicate_dirs_skipped;
        self.used_bulk |= o.used_bulk;
        self.clone_attrs |= o.clone_attrs;
        self.cancelled |= o.cancelled;
    }
}

pub struct InventoryWalk<S: InventorySink> {
    pub sink: S,
    pub stats: InventoryStats,
}

#[derive(Clone, Copy, Default)]
struct RawEntry {
    kind: Option<EntryKind>,
    dev: u64,
    ino: u64,
    ino_hi: u64,
    identity_known: bool,
    nlink: u64,
    nlink_known: bool,
    logical_bytes: u64,
    allocated_bytes: u64,
    allocated_known: bool,
    mtime_ns: Option<i64>,
    ctime_ns: Option<i64>,
    flags: u32,
    dataless: bool,
    clone_id: u64,
    clone_known: bool,
    clone_ref_count: u32,
    ext_flags: u64,
}

struct Hooks<'a, F: ?Sized, C: ?Sized> {
    consumer: crate::access::ScanConsumer,
    same_device: bool,
    skip: Option<&'a F>,
    cancel: Option<&'a C>,
    cancel_flag: Option<&'a AtomicBool>,
    disable_dataless: bool,
    entries_counter: Option<&'a AtomicU64>,
    /// Directory identities already queued/visited in this walk. Aliases
    /// (firmlinks / bind mounts) are still recorded as directory entries but
    /// never descended twice, preventing duplicate file accounting.
    dir_seen: Option<&'a Mutex<std::collections::HashSet<(u64, u64, u64)>>>,
}

impl<F: ?Sized, C: Fn() -> bool + ?Sized> Hooks<'_, F, C> {
    fn cancelled(&self) -> bool {
        self.cancel.map(|f| f()).unwrap_or(false)
            || self
                .cancel_flag
                .map(|f| f.load(Ordering::SeqCst))
                .unwrap_or(false)
    }
}

struct WorkerState<S: InventorySink> {
    sink: S,
    stats: InventoryStats,
}

struct Shared {
    queue: Mutex<QueueState>,
    cv: Condvar,
    cancelled: AtomicBool,
}

#[derive(Default)]
struct QueueState {
    dirs: VecDeque<PathBuf>,
    active: usize,
}

#[cfg(target_os = "macos")]
#[repr(align(8))]
struct AlignedBuf([u8; 256 * 1024]);

#[cfg(target_os = "macos")]
impl Default for AlignedBuf {
    fn default() -> Self {
        Self([0u8; 256 * 1024])
    }
}

#[cfg(not(target_os = "macos"))]
#[derive(Default)]
struct AlignedBuf;

fn map_io_error(err: &std::io::Error) -> InventoryErrorKind {
    match err.kind() {
        std::io::ErrorKind::PermissionDenied => InventoryErrorKind::PermissionDenied,
        std::io::ErrorKind::NotFound => InventoryErrorKind::NotFound,
        _ => InventoryErrorKind::Other,
    }
}

#[cfg(unix)]
fn ctime_ns_of(meta: &fs::Metadata) -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    meta.ctime()
        .checked_mul(1_000_000_000)
        .and_then(|v| v.checked_add(meta.ctime_nsec()))
}

#[cfg(not(unix))]
fn ctime_ns_of(_meta: &fs::Metadata) -> Option<i64> {
    None
}

fn raw_from_meta(meta: &fs::Metadata) -> RawEntry {
    let ft = meta.file_type();
    let flags = meta.flags();
    let ctime_ns = ctime_ns_of(meta);
    if ft.is_symlink() {
        return RawEntry {
            kind: Some(EntryKind::Symlink),
            dev: meta.dev(),
            ino: meta.ino(),
            ino_hi: 0,
            identity_known: meta.ino() != 0,
            nlink: meta.nlink(),
            #[cfg(unix)]
            nlink_known: true,
            #[cfg(not(unix))]
            nlink_known: false,
            logical_bytes: 0,
            allocated_bytes: 0,
            allocated_known: true,
            mtime_ns: meta
                .mtime()
                .checked_mul(1_000_000_000)
                .and_then(|v| v.checked_add(meta.mtime_nsec())),
            ctime_ns,
            flags,
            dataless: false,
            clone_id: 0,
            clone_known: false,
            clone_ref_count: 0,
            ext_flags: 0,
        };
    }
    let kind = if ft.is_dir() {
        EntryKind::Dir
    } else if ft.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };
    let mtime_ns = meta
        .mtime()
        .checked_mul(1_000_000_000)
        .and_then(|v| v.checked_add(meta.mtime_nsec()));
    // On Unix `st_blocks` is authoritative (0 is a real value for sparse
    // files). Non-Unix `std::fs::Metadata` has no allocation/identity API, so
    // those entries are marked unknown until the native Windows enumerator
    // supplies real values.
    #[cfg(unix)]
    let (allocated_known, identity_known) = (true, meta.ino() != 0);
    #[cfg(not(unix))]
    let (allocated_known, identity_known) = (false, false);
    let allocated = if kind == EntryKind::File {
        meta.blocks().saturating_mul(512)
    } else {
        0
    };
    RawEntry {
        kind: Some(kind),
        dev: meta.dev(),
        ino: meta.ino(),
        ino_hi: 0,
        identity_known,
        nlink: meta.nlink(),
        #[cfg(unix)]
        nlink_known: true,
        #[cfg(not(unix))]
        nlink_known: false,
        logical_bytes: if kind == EntryKind::File { meta.len() } else { 0 },
        allocated_bytes: allocated,
        allocated_known,
        mtime_ns,
        ctime_ns,
        flags,
        dataless: flags & 0x4000_0000 != 0,
        clone_id: 0,
        clone_known: false,
        clone_ref_count: 0,
        ext_flags: 0,
    }
}

fn handle_raw<S: InventorySink, F: ?Sized, C: ?Sized>(
    parent: &Path,
    name: &OsStr,
    raw: RawEntry,
    root_dev: u64,
    hooks: &Hooks<'_, F, C>,
    sink: &mut S,
    stats: &mut InventoryStats,
    children: &mut Vec<PathBuf>,
) where
    F: Fn(&Path) -> bool,
    C: Fn() -> bool,
{
    let kind = raw.kind.unwrap_or(EntryKind::Other);
    crate::access::record_for(hooks.consumer, crate::access::AccessKind::FileMetadata, 1);
    if let Some(skip) = hooks.skip {
        if skip(&parent.join(name)) {
            return;
        }
    }
    if hooks.same_device && raw.dev != root_dev {
        return;
    }
    let entry = InventoryEntry {
        name,
        kind,
        dev: raw.dev,
        ino: raw.ino,
        ino_hi: raw.ino_hi,
        identity_known: raw.identity_known,
        nlink: raw.nlink,
        nlink_known: raw.nlink_known,
        logical_bytes: raw.logical_bytes,
        allocated_bytes: raw.allocated_bytes,
        allocated_known: raw.allocated_known,
        mtime_ns: raw.mtime_ns,
        ctime_ns: raw.ctime_ns,
        flags: raw.flags,
        dataless: raw.dataless,
        clone_id: raw.clone_id,
        clone_known: raw.clone_known,
        clone_ref_count: raw.clone_ref_count,
        ext_flags: raw.ext_flags,
    };
    sink.record(parent, &entry);
    stats.entries += 1;
    if let Some(counter) = hooks.entries_counter {
        if stats.entries % 256 == 0 {
            counter.fetch_add(256, Ordering::Relaxed);
        }
    }
    match kind {
        EntryKind::File => stats.files += 1,
        EntryKind::Dir => {
            stats.dirs += 1;
            let descend = match hooks.dir_seen {
                Some(seen) if raw.identity_known => seen
                    .lock()
                    .map(|mut set| set.insert((raw.dev, raw.ino_hi, raw.ino)))
                    .unwrap_or(true),
                _ => true,
            };
            if descend {
                children.push(parent.join(name));
            } else {
                stats.duplicate_dirs_skipped += 1;
            }
        }
        EntryKind::Symlink => stats.symlinks += 1,
        EntryKind::Other => stats.other += 1,
    }
}

fn enumerate_std_dir<S: InventorySink, F: ?Sized, C: ?Sized>(
    parent: &Path,
    root_dev: u64,
    hooks: &Hooks<'_, F, C>,
    sink: &mut S,
    stats: &mut InventoryStats,
    children: &mut Vec<PathBuf>,
) where
    F: Fn(&Path) -> bool,
    C: Fn() -> bool,
{
    stats.dirs_enumerated += 1;
    crate::access::record_directory_enumeration_for(hooks.consumer, parent);
    let rd = match fs::read_dir(parent) {
        Ok(rd) => rd,
        Err(e) => {
            stats.errors += 1;
            sink.record_error(parent, map_io_error(&e), &e.to_string());
            return;
        }
    };
    for entry in rd {
        if hooks.cancelled() {
            stats.cancelled = true;
            return;
        }
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                stats.errors += 1;
                sink.record_error(parent, map_io_error(&e), &e.to_string());
                continue;
            }
        };
        let path = entry.path();
        stats.metadata_calls += 1;
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                stats.errors += 1;
                sink.record_error(&path, map_io_error(&e), &e.to_string());
                continue;
            }
        };
        let raw = raw_from_meta(&meta);
        let name = entry.file_name();
        handle_raw(parent, &name, raw, root_dev, hooks, sink, stats, children);
    }
}

#[cfg(target_os = "macos")]
fn enumerate_dir<S: InventorySink, F: ?Sized, C: ?Sized>(
    parent: &Path,
    root_dev: u64,
    hooks: &Hooks<'_, F, C>,
    buf: &mut AlignedBuf,
    sink: &mut S,
    stats: &mut InventoryStats,
    children: &mut Vec<PathBuf>,
) where
    F: Fn(&Path) -> bool,
    C: Fn() -> bool,
{
    let mut batch: Vec<(OsString, RawEntry)> = Vec::new();
    let mut local_errors: Vec<(PathBuf, InventoryErrorKind, String)> = Vec::new();
    let mut bulk_calls = 0u64;
    let mut clone_attrs = false;
    let cancel_closure = || hooks.cancelled();
    let result = macos::enumerate_bulk(
        parent,
        buf,
        Some(&cancel_closure),
        &mut batch,
        &mut local_errors,
        &mut bulk_calls,
        &mut clone_attrs,
    );
    match result {
        Ok(()) => {
            stats.dirs_enumerated += 1;
            crate::access::record_directory_enumeration_for(hooks.consumer, parent);
            crate::access::record_for(
                hooks.consumer,
                crate::access::AccessKind::NativeBulkEnumeration,
                1,
            );
            stats.bulk_calls += bulk_calls;
            stats.used_bulk = true;
            stats.clone_attrs |= clone_attrs;
            if hooks.cancelled() {
                stats.cancelled = true;
            }
            for (path, kind, msg) in local_errors {
                stats.errors += 1;
                sink.record_error(&path, kind, &msg);
            }
            for (name, mut raw) in batch {
                if raw.kind.is_none() || raw.kind == Some(EntryKind::File) && !raw.complete() {
                    // Missing attribute in the bulk record: precise lstat backfill
                    // for this entry only (never an unconditional per-file stat).
                    stats.metadata_calls += 1;
                    stats.metadata_backfills += 1;
                    crate::access::record_for(
                        hooks.consumer,
                        crate::access::AccessKind::MetadataFallback,
                        1,
                    );
                    match fs::symlink_metadata(parent.join(&name)) {
                        Ok(meta) => {
                            let mut exact = raw_from_meta(&meta);
                            if exact.allocated_bytes == 0 && !exact.allocated_known {
                                // Preserve what we know from bulk when lstat cannot help.
                                if raw.allocated_known {
                                    exact.allocated_bytes = raw.allocated_bytes;
                                    exact.allocated_known = true;
                                }
                            }
                            // Keep clone metadata from bulk (lstat cannot expose it).
                            if raw.clone_known {
                                exact.clone_id = raw.clone_id;
                                exact.clone_ref_count = raw.clone_ref_count;
                                exact.ext_flags = raw.ext_flags;
                                exact.clone_known = true;
                            }
                            raw = exact;
                        }
                        Err(e) => {
                            stats.errors += 1;
                            sink.record_error(
                                &parent.join(&name),
                                map_io_error(&e),
                                &e.to_string(),
                            );
                            continue;
                        }
                    }
                }
                handle_raw(parent, &name, raw, root_dev, hooks, sink, stats, children);
            }
        }
        Err(_errno) => {
            stats.bulk_fallback_dirs += 1;
            // Unsupported bulk attributes / open failure: exact read_dir+lstat
            // fallback (still real metadata, never synthetic values).
            enumerate_std_dir(parent, root_dev, hooks, sink, stats, children);
        }
    }
}

#[cfg(target_os = "macos")]
impl RawEntry {
    fn complete(&self) -> bool {
        self.kind.is_some()
            && self.mtime_ns.is_some()
            && self.ctime_ns.is_some()
            && self.identity_known
            && self.allocated_known
    }
}

#[cfg(target_os = "windows")]
fn enumerate_dir<S: InventorySink, F: ?Sized, C: ?Sized>(
    parent: &Path,
    root_dev: u64,
    hooks: &Hooks<'_, F, C>,
    _buf: &mut AlignedBuf,
    sink: &mut S,
    stats: &mut InventoryStats,
    children: &mut Vec<PathBuf>,
) where
    F: Fn(&Path) -> bool,
    C: Fn() -> bool,
{
    let mut out: Vec<(OsString, RawEntry)> = Vec::new();
    let mut errors: Vec<(PathBuf, InventoryErrorKind, String)> = Vec::new();
    let mut metadata_calls = 0u64;
    let mut used_extd = true;
    let result = windows::enumerate_bulk_dispatch(
        parent,
        &|| hooks.cancelled(),
        &mut out,
        &mut errors,
        &mut metadata_calls,
        &mut used_extd,
    );
    match result {
        Ok(()) => {
            stats.dirs_enumerated += 1;
            crate::access::record_directory_enumeration_for(hooks.consumer, parent);
            crate::access::record_for(
                hooks.consumer,
                crate::access::AccessKind::NativeBulkEnumeration,
                1,
            );
            stats.used_bulk = true;
            stats.metadata_calls += metadata_calls;
            if hooks.cancelled() {
                stats.cancelled = true;
            }
            for (path, kind, msg) in errors {
                stats.errors += 1;
                sink.record_error(&path, kind, &msg);
            }
            for (name, raw) in out {
                handle_raw(parent, &name, raw, root_dev, hooks, sink, stats, children);
            }
        }
        Err(_) => {
            stats.bulk_fallback_dirs += 1;
            enumerate_std_dir(parent, root_dev, hooks, sink, stats, children);
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn enumerate_dir<S: InventorySink, F: ?Sized, C: ?Sized>(
    parent: &Path,
    root_dev: u64,
    hooks: &Hooks<'_, F, C>,
    _buf: &mut AlignedBuf,
    sink: &mut S,
    stats: &mut InventoryStats,
    children: &mut Vec<PathBuf>,
) where
    F: Fn(&Path) -> bool,
    C: Fn() -> bool,
{
    enumerate_std_dir(parent, root_dev, hooks, sink, stats, children);
}

/// Portable link-count lookup. On Unix it reads `st_nlink`; on Windows it
/// queries `FileStandardInfo` on demand (never fabricated as 1).
pub fn file_link_count(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        windows::file_link_count(path)
    }
    #[cfg(unix)]
    {
        use crate::fsmeta::MetaExt;
        fs::symlink_metadata(path).ok().map(|m| m.nlink())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

fn process_dir<S: InventorySink, F: ?Sized, C: ?Sized>(
    dir: &Path,
    root_dev: u64,
    hooks: &Hooks<'_, F, C>,
    buf: &mut AlignedBuf,
    sink: &mut S,
    stats: &mut InventoryStats,
) -> Vec<PathBuf>
where
    F: Fn(&Path) -> bool,
    C: Fn() -> bool,
{
    let mut children = Vec::new();
    if hooks.cancelled() {
        stats.cancelled = true;
        return children;
    }
    #[cfg(target_os = "macos")]
    if hooks.disable_dataless {
        macos::disable_dataless_materialization();
    }
    enumerate_dir(dir, root_dev, hooks, buf, sink, stats, &mut children);
    children
}

fn root_meta_and_dev(root: &Path) -> Result<u64, (InventoryErrorKind, String)> {
    let meta = fs::symlink_metadata(root).map_err(|e| (map_io_error(&e), e.to_string()))?;
    if !meta.file_type().is_dir() {
        return Err((InventoryErrorKind::Other, "扫描根不是目录".to_string()));
    }
    Ok(meta.dev())
}

fn walk_serial_inner_with_sink<S: InventorySink, F: ?Sized, C: ?Sized>(
    root: &Path,
    hooks: &Hooks<'_, F, C>,
    sink: S,
) -> InventoryWalk<S>
where
    F: Fn(&Path) -> bool,
    C: Fn() -> bool,
{
    let mut state = WorkerState::<S> {
        sink,
        stats: InventoryStats::default(),
    };
    let root_dev = match root_meta_and_dev(root) {
        Ok(dev) => dev,
        Err((kind, msg)) => {
            state.stats.errors = 1;
            state.sink.record_error(root, kind, &msg);
            return InventoryWalk {
                sink: state.sink,
                stats: state.stats,
            };
        }
    };
    let mut buf = AlignedBuf::default();
    let mut queue: VecDeque<PathBuf> = VecDeque::new();
    queue.push_back(root.to_path_buf());
    while let Some(dir) = queue.pop_front() {
        if hooks.cancelled() {
            state.stats.cancelled = true;
            break;
        }
        let children = process_dir(
            &dir,
            root_dev,
            hooks,
            &mut buf,
            &mut state.sink,
            &mut state.stats,
        );
        if state.stats.cancelled {
            break;
        }
        queue.extend(children);
    }
    InventoryWalk {
        sink: state.sink,
        stats: state.stats,
    }
}

/// Owned snapshot of one directory's direct entries produced by the native
/// enumerator (used by incremental index updates and tests).
#[derive(Debug, Clone)]
pub struct DirScanEntry {
    pub name: OsString,
    pub kind: EntryKind,
    pub dev: u64,
    pub ino: u64,
    pub ino_hi: u64,
    pub identity_known: bool,
    pub nlink: u64,
    pub nlink_known: bool,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub allocated_known: bool,
    pub mtime_ns: Option<i64>,
    pub ctime_ns: Option<i64>,
    pub flags: u32,
    pub dataless: bool,
    pub clone_id: u64,
    pub clone_known: bool,
    pub clone_ref_count: u32,
    pub ext_flags: u64,
}

#[derive(Debug, Clone)]
pub struct DirScanError {
    pub path: PathBuf,
    pub kind: InventoryErrorKind,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct DirScan {
    pub entries: Vec<DirScanEntry>,
    pub errors: Vec<DirScanError>,
    pub stats: InventoryStats,
}

#[derive(Default)]
struct DirCollectSink {
    entries: Vec<DirScanEntry>,
    errors: Vec<DirScanError>,
}

impl InventorySink for DirCollectSink {
    fn record(&mut self, _parent: &Path, entry: &InventoryEntry<'_>) {
        self.entries.push(DirScanEntry {
            name: entry.name.to_os_string(),
            kind: entry.kind,
            dev: entry.dev,
            ino: entry.ino,
            ino_hi: entry.ino_hi,
            identity_known: entry.identity_known,
            nlink: entry.nlink,
            nlink_known: entry.nlink_known,
            logical_bytes: entry.logical_bytes,
            allocated_bytes: entry.allocated_bytes,
            allocated_known: entry.allocated_known,
            mtime_ns: entry.mtime_ns,
            ctime_ns: entry.ctime_ns,
            flags: entry.flags,
            dataless: entry.dataless,
            clone_id: entry.clone_id,
            clone_known: entry.clone_known,
            clone_ref_count: entry.clone_ref_count,
            ext_flags: entry.ext_flags,
        });
    }

    fn record_error(&mut self, path: &Path, kind: InventoryErrorKind, message: &str) {
        self.errors.push(DirScanError {
            path: path.to_path_buf(),
            kind,
            message: message.to_string(),
        });
    }

    fn merge(&mut self, mut other: Self) {
        self.entries.append(&mut other.entries);
        self.errors.append(&mut other.errors);
    }
}

/// Enumerate a single directory through the platform-native path (macOS
/// `getattrlistbulk`, Windows `GetFileInformationByHandleEx`) with the exact
/// `read_dir`+`lstat` fallback. Used by incremental refresh and verification.
pub fn scan_directory_native(
    dir: &Path,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<DirScan, (InventoryErrorKind, String)> {
    let meta = fs::symlink_metadata(dir).map_err(|e| (map_io_error(&e), e.to_string()))?;
    if !meta.file_type().is_dir() {
        return Err((InventoryErrorKind::Other, "目标不是目录".to_string()));
    }
    let hooks: Hooks<'_, dyn Fn(&Path) -> bool + Sync, dyn Fn() -> bool + Sync> = Hooks {
        consumer: crate::access::current_consumer(),
        same_device: false,
        skip: None,
        cancel,
        cancel_flag: None,
        disable_dataless: true,
        entries_counter: None,
        dir_seen: None,
    };
    let mut buf = AlignedBuf::default();
    let mut sink = DirCollectSink::default();
    let mut stats = InventoryStats::default();
    let _children = process_dir(dir, 0, &hooks, &mut buf, &mut sink, &mut stats);
    Ok(DirScan {
        entries: sink.entries,
        errors: sink.errors,
        stats,
    })
}

/// Walk a directory tree serially with non-Sync closures.
pub fn walk_inventory_serial<S: InventorySink>(
    opts: &SerialInventoryOptions<'_>,
) -> InventoryWalk<S> {
    let dir_seen = Mutex::new(std::collections::HashSet::new());
    let hooks: Hooks<'_, dyn Fn(&Path) -> bool, dyn Fn() -> bool> = Hooks {
        consumer: opts.consumer,
        same_device: opts.same_device,
        skip: opts.skip,
        cancel: opts.cancel,
        cancel_flag: None,
        disable_dataless: opts.disable_dataless_materialization,
        entries_counter: opts.entries_counter,
        dir_seen: Some(&dir_seen),
    };
    walk_serial_inner_with_sink(opts.root, &hooks, S::default())
}

/// Serial walk with a caller-provided sink (for sinks that carry per-root
/// configuration and cannot be constructed via `Default`).
pub fn walk_inventory_serial_with_sink<S: InventorySink>(
    opts: &SerialInventoryOptions<'_>,
    sink: S,
) -> InventoryWalk<S> {
    let dir_seen = Mutex::new(std::collections::HashSet::new());
    let hooks: Hooks<'_, dyn Fn(&Path) -> bool, dyn Fn() -> bool> = Hooks {
        consumer: opts.consumer,
        same_device: opts.same_device,
        skip: opts.skip,
        cancel: opts.cancel,
        cancel_flag: None,
        disable_dataless: opts.disable_dataless_materialization,
        entries_counter: opts.entries_counter,
        dir_seen: Some(&dir_seen),
    };
    walk_serial_inner_with_sink(opts.root, &hooks, sink)
}

fn run_parallel<S, F: ?Sized, C: ?Sized, M>(
    root: &Path,
    hooks: &Hooks<'_, F, C>,
    workers: usize,
    make_sink: M,
) -> InventoryWalk<S>
where
    S: InventorySink,
    F: Fn(&Path) -> bool + Sync,
    C: Fn() -> bool + Sync,
    M: Fn() -> S + Sync,
{
    let workers = workers.clamp(1, 8);
    if workers == 1 {
        return walk_serial_inner_with_sink(root, hooks, make_sink());
    }
    let root_dev = match root_meta_and_dev(root) {
        Ok(dev) => dev,
        Err((kind, msg)) => {
            let mut sink = make_sink();
            let mut stats = InventoryStats::default();
            stats.errors = 1;
            sink.record_error(root, kind, &msg);
            return InventoryWalk { sink, stats };
        }
    };
    let shared = Arc::new(Shared {
        queue: Mutex::new(QueueState {
            dirs: VecDeque::from([root.to_path_buf()]),
            active: 1,
        }),
        cv: Condvar::new(),
        cancelled: AtomicBool::new(false),
    });
    let states: Vec<WorkerState<S>> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..workers {
            let shared = Arc::clone(&shared);
            let make_sink_ref = &make_sink;
            handles.push(scope.spawn(move || {
                let mut state = WorkerState::<S> {
                    sink: make_sink_ref(),
                    stats: InventoryStats::default(),
                };
                let mut buf = AlignedBuf::default();
                loop {
                    if hooks.cancelled() {
                        shared
                            .cancelled
                            .store(true, Ordering::SeqCst);
                        shared.cv.notify_all();
                    }
                    if shared.cancelled.load(Ordering::SeqCst) {
                        break;
                    }
                    let dir = {
                        let mut guard = shared.queue.lock().unwrap();
                        loop {
                            if shared.cancelled.load(Ordering::SeqCst) {
                                break None;
                            }
                            if let Some(d) = guard.dirs.pop_front() {
                                break Some(d);
                            }
                            if guard.active == 0 {
                                break None;
                            }
                            guard = shared.cv.wait(guard).unwrap();
                        }
                    };
                    let Some(dir) = dir else {
                        break;
                    };
                    let children = process_dir(
                        &dir,
                        root_dev,
                        hooks,
                        &mut buf,
                        &mut state.sink,
                        &mut state.stats,
                    );
                    if hooks.cancelled() {
                        shared.cancelled.store(true, Ordering::SeqCst);
                    }
                    let mut guard = shared.queue.lock().unwrap();
                    guard.active += children.len();
                    guard.active = guard.active.saturating_sub(1);
                    for c in children {
                        guard.dirs.push_back(c);
                    }
                    let done = guard.dirs.is_empty() && guard.active == 0;
                    drop(guard);
                    if done {
                        shared.cv.notify_all();
                    } else {
                        shared.cv.notify_one();
                    }
                }
                state
            }));
        }
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let cancelled = shared.cancelled.load(Ordering::SeqCst);
    let mut iter = states.into_iter();
    let mut first = iter.next().unwrap_or_else(|| WorkerState::<S> {
        sink: make_sink(),
        stats: InventoryStats::default(),
    });
    for other in iter {
        first.sink.merge(other.sink);
        first.stats.merge(&other.stats);
    }
    if cancelled {
        first.stats.cancelled = true;
    }
    InventoryWalk {
        sink: first.sink,
        stats: first.stats,
    }
}

/// Walk with bounded parallel workers while polling a non-`Sync` cancel
/// callback on the calling thread. Workers observe an atomic flag; the poller
/// wakes workers waiting on the queue. This keeps cancellation fully effective
/// without downgrading callers to a serial walk.
pub fn walk_inventory_polled<S, M>(
    root: &Path,
    concurrency: usize,
    same_device: bool,
    skip: Option<&(dyn Fn(&Path) -> bool + Sync)>,
    cancel: Option<&dyn Fn() -> bool>,
    make_sink: M,
) -> InventoryWalk<S>
where
    S: InventorySink,
    M: Fn() -> S + Sync,
{
    let Some(cancel) = cancel else {
        let opts = InventoryOptions {
            root,
            concurrency,
            same_device,
            skip,
            cancel: None,
            disable_dataless_materialization: true,
            entries_counter: None,
            consumer: crate::access::current_consumer(),
        };
        return walk_inventory_with_sink(&opts, make_sink);
    };
    let workers = concurrency.clamp(1, 8);
    let polled_consumer = crate::access::current_consumer();
    if workers == 1 {
        let dir_seen = Mutex::new(std::collections::HashSet::new());
        let hooks: Hooks<'_, dyn Fn(&Path) -> bool + Sync, dyn Fn() -> bool> = Hooks {
            consumer: polled_consumer,
            same_device,
            skip,
            cancel: Some(&|| cancel()),
            cancel_flag: None,
            disable_dataless: true,
            entries_counter: None,
            dir_seen: Some(&dir_seen),
        };
        return walk_serial_inner_with_sink(root, &hooks, make_sink());
    }
    let root_dev = match root_meta_and_dev(root) {
        Ok(dev) => dev,
        Err((kind, msg)) => {
            let mut sink = make_sink();
            let mut stats = InventoryStats::default();
            stats.errors = 1;
            sink.record_error(root, kind, &msg);
            return InventoryWalk { sink, stats };
        }
    };
    let shared = Arc::new(Shared {
        queue: Mutex::new(QueueState {
            dirs: VecDeque::from([root.to_path_buf()]),
            active: 1,
        }),
        cv: Condvar::new(),
        cancelled: AtomicBool::new(false),
    });
    let shared_outer = Arc::clone(&shared);
    let polled_dir_seen = Mutex::new(std::collections::HashSet::new());
    let polled = std::thread::scope(|scope| {
        let shared_inner = Arc::clone(&shared_outer);
        let make_ref = &make_sink;
        let dir_seen_ref = &polled_dir_seen;
        let handle = scope.spawn(move || {
            let cancelled_flag: &AtomicBool = &shared_inner.cancelled;
            let hooks: Hooks<
                '_,
                dyn Fn(&Path) -> bool + Sync,
                dyn Fn() -> bool + Sync,
            > = Hooks {
                consumer: polled_consumer,
                same_device,
                skip,
                cancel: None,
                cancel_flag: Some(cancelled_flag),
                disable_dataless: true,
                entries_counter: None,
                dir_seen: Some(dir_seen_ref),
            };
            std::thread::scope(|s| {
                let mut handles = Vec::new();
                for _ in 0..workers {
                    let shared = Arc::clone(&shared_inner);
                    let hooks_ref = &hooks;
                    handles.push(s.spawn(move || {
                        let mut state = WorkerState::<S> {
                            sink: make_ref(),
                            stats: InventoryStats::default(),
                        };
                        let mut buf = AlignedBuf::default();
                        loop {
                            if shared.cancelled.load(Ordering::SeqCst) {
                                break;
                            }
                            let dir = {
                                let mut guard = shared.queue.lock().unwrap();
                                loop {
                                    if shared.cancelled.load(Ordering::SeqCst) {
                                        break None;
                                    }
                                    if let Some(d) = guard.dirs.pop_front() {
                                        break Some(d);
                                    }
                                    if guard.active == 0 {
                                        break None;
                                    }
                                    guard = shared.cv.wait(guard).unwrap();
                                }
                            };
                            let Some(dir) = dir else {
                                break;
                            };
                            let children = process_dir(
                                &dir,
                                root_dev,
                                hooks_ref,
                                &mut buf,
                                &mut state.sink,
                                &mut state.stats,
                            );
                            if shared.cancelled.load(Ordering::SeqCst) {
                                break;
                            }
                            let mut guard = shared.queue.lock().unwrap();
                            guard.active += children.len();
                            guard.active = guard.active.saturating_sub(1);
                            for c in children {
                                guard.dirs.push_back(c);
                            }
                            let done = guard.dirs.is_empty() && guard.active == 0;
                            drop(guard);
                            if done {
                                shared.cv.notify_all();
                            } else {
                                shared.cv.notify_one();
                            }
                        }
                        state
                    }));
                }
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap())
                    .collect::<Vec<_>>()
            })
        });
        while !handle.is_finished() {
            if cancel() {
                shared_outer.cancelled.store(true, Ordering::SeqCst);
                shared_outer.cv.notify_all();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let states = handle.join().unwrap();
        let cancelled = shared_outer.cancelled.load(Ordering::SeqCst);
        let mut iter = states.into_iter();
        let mut first = iter.next().unwrap_or_else(|| WorkerState::<S> {
            sink: make_sink(),
            stats: InventoryStats::default(),
        });
        for other in iter {
            first.sink.merge(other.sink);
            first.stats.merge(&other.stats);
        }
        if cancelled {
            first.stats.cancelled = true;
        }
        InventoryWalk {
            sink: first.sink,
            stats: first.stats,
        }
    });
    polled
}

/// Walk a directory tree with bounded parallel workers.
pub fn walk_inventory<S: InventorySink>(opts: &InventoryOptions<'_>) -> InventoryWalk<S> {
    let dir_seen = Mutex::new(std::collections::HashSet::new());
    let hooks = Hooks::<dyn Fn(&Path) -> bool + Sync, dyn Fn() -> bool + Sync> {
        consumer: opts.consumer,
        same_device: opts.same_device,
        skip: opts.skip,
        cancel: opts.cancel,
        cancel_flag: None,
        disable_dataless: opts.disable_dataless_materialization,
        entries_counter: opts.entries_counter,
        dir_seen: Some(&dir_seen),
    };
    run_parallel(opts.root, &hooks, opts.concurrency, S::default)
}

/// Bounded parallel walk with a per-worker sink factory. Used by production
/// project sizing so a cancellable scan still uses the native parallel path.
pub fn walk_inventory_with_sink<S, M>(
    opts: &InventoryOptions<'_>,
    make_sink: M,
) -> InventoryWalk<S>
where
    S: InventorySink,
    M: Fn() -> S + Sync,
{
    let dir_seen = Mutex::new(std::collections::HashSet::new());
    let hooks = Hooks::<dyn Fn(&Path) -> bool + Sync, dyn Fn() -> bool + Sync> {
        consumer: opts.consumer,
        same_device: opts.same_device,
        skip: opts.skip,
        cancel: opts.cancel,
        cancel_flag: None,
        disable_dataless: opts.disable_dataless_materialization,
        entries_counter: opts.entries_counter,
        dir_seen: Some(&dir_seen),
    };
    run_parallel(opts.root, &hooks, opts.concurrency, make_sink)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use tempfile::TempDir;

    #[derive(Default)]
    struct CountSink {
        files: u64,
        logical: u64,
        allocated: u64,
        symlinks: u64,
        dirs: u64,
        names: Vec<String>,
    }

    impl InventorySink for CountSink {
        fn record(&mut self, _parent: &Path, entry: &InventoryEntry<'_>) {
            match entry.kind {
                EntryKind::File => {
                    self.files += 1;
                    self.logical = self.logical.saturating_add(entry.logical_bytes);
                    self.allocated = self.allocated.saturating_add(entry.allocated_bytes);
                }
                EntryKind::Symlink => self.symlinks += 1,
                EntryKind::Dir => self.dirs += 1,
                EntryKind::Other => {}
            }
            self.names.push(entry.name.to_string_lossy().into_owned());
        }

        fn record_error(&mut self, _path: &Path, _kind: InventoryErrorKind, _message: &str) {}

        fn merge(&mut self, other: Self) {
            self.files += other.files;
            self.logical += other.logical;
            self.allocated += other.allocated;
            self.symlinks += other.symlinks;
            self.dirs += other.dirs;
            self.names.extend(other.names);
        }
    }

    #[test]
    fn inventory_serial_parallel_and_bulk_agree_on_fixture() {
        let tmp = TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/one.bin"), vec![1u8; 8192]).unwrap();
        fs::write(root.join("a/b/中文 文件.bin"), vec![2u8; 4096]).unwrap();
        fs::hard_link(root.join("a/one.bin"), root.join("a/hard.bin")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("a/one.bin"), root.join("a/link")).unwrap();

        let serial_opts = SerialInventoryOptions::simple(&root);
        let serial = walk_inventory_serial::<CountSink>(&serial_opts);
        let counter = AtomicU64::new(0);
        let par_opts = InventoryOptions {
            root: &root,
            concurrency: 4,
            same_device: true,
            skip: None,
            cancel: None,
            disable_dataless_materialization: true,
            entries_counter: None,
            consumer: crate::access::ScanConsumer::Inventory,
        };
        let _ = &counter;
        let parallel = walk_inventory::<CountSink>(&par_opts);
        assert_eq!(serial.sink.files, 3);
        assert_eq!(serial.sink.symlinks, 1);
        assert_eq!(serial.sink.logical, 8192 + 4096 + 8192);
        assert_eq!(parallel.sink.files, serial.sink.files);
        assert_eq!(parallel.sink.logical, serial.sink.logical);
        assert_eq!(parallel.sink.allocated, serial.sink.allocated);
        assert_eq!(parallel.sink.symlinks, serial.sink.symlinks);
        assert_eq!(parallel.sink.dirs, serial.sink.dirs);
        #[cfg(target_os = "macos")]
        {
            assert!(serial.stats.used_bulk, "macOS inventory must use getattrlistbulk");
            assert_eq!(
                serial.stats.metadata_backfills, 0,
                "complete bulk records must not trigger per-entry lstat backfills"
            );
        }
    }

    #[test]
    fn inventory_skip_and_cancel_work() {
        let tmp = TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        fs::create_dir_all(root.join("keep")).unwrap();
        fs::create_dir_all(root.join("skipme")).unwrap();
        fs::write(root.join("keep/a.bin"), vec![1u8; 1024]).unwrap();
        fs::write(root.join("skipme/b.bin"), vec![1u8; 2048]).unwrap();
        let skip = |p: &Path| p.ends_with("skipme");
        let opts = SerialInventoryOptions {
            root: &root,
            same_device: true,
            skip: Some(&skip),
            cancel: None,
            disable_dataless_materialization: true,
            entries_counter: None,
            consumer: crate::access::ScanConsumer::Inventory,
        };
        let walk = walk_inventory_serial::<CountSink>(&opts);
        assert_eq!(walk.sink.files, 1);
        assert_eq!(walk.sink.logical, 1024);
        let cancel = || true;
        let opts_cancel = SerialInventoryOptions {
            root: &root,
            same_device: true,
            skip: None,
            cancel: Some(&cancel),
            disable_dataless_materialization: true,
            entries_counter: None,
            consumer: crate::access::ScanConsumer::Inventory,
        };
        let cancelled = walk_inventory_serial::<CountSink>(&opts_cancel);
        assert!(cancelled.stats.cancelled);
        assert_eq!(cancelled.sink.files, 0);
    }

    #[test]
    fn parallel_walk_respects_cancellation() {
        let tmp = TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        for d in 0..20 {
            let dir = root.join(format!("d{d}"));
            fs::create_dir_all(&dir).unwrap();
            for f in 0..20 {
                fs::write(dir.join(format!("f{f}.bin")), vec![1u8; 256]).unwrap();
            }
        }
        let cancel = AtomicBool::new(true);
        let cancel_fn = || cancel.load(Ordering::SeqCst);
        let opts = InventoryOptions {
            root: &root,
            concurrency: 4,
            same_device: true,
            skip: None,
            cancel: Some(&cancel_fn),
            disable_dataless_materialization: true,
            entries_counter: None,
            consumer: crate::access::ScanConsumer::Inventory,
        };
        let walk = walk_inventory::<CountSink>(&opts);
        assert!(walk.stats.cancelled);
        assert_eq!(walk.sink.files, 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn bulk_detects_apfs_clone_metadata() {
        use super::macos::clonefile_test as clonefile;

        #[derive(Default)]
        struct CloneSink {
            records: Vec<(u64, bool, u32, u64, bool)>,
        }
        impl InventorySink for CloneSink {
            fn record(&mut self, _parent: &Path, entry: &InventoryEntry<'_>) {
                if entry.kind == EntryKind::File {
                    self.records.push((
                        entry.clone_id,
                        entry.clone_known,
                        entry.clone_ref_count,
                        entry.ext_flags,
                        entry.is_full_clone_shared(),
                    ));
                }
            }
            fn record_error(&mut self, _p: &Path, _k: InventoryErrorKind, _m: &str) {}
            fn merge(&mut self, mut other: Self) {
                self.records.append(&mut other.records);
            }
        }

        let tmp = TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let src = root.join("src.bin");
        fs::write(&src, vec![7u8; 1024 * 1024]).unwrap();
        let dst = root.join("dst.bin");
        if clonefile(&src, &dst).is_err() {
            // Filesystem without clone support: nothing to verify.
            return;
        }
        let opts = InventoryOptions {
            root: &root,
            concurrency: 2,
            same_device: true,
            skip: None,
            cancel: None,
            disable_dataless_materialization: true,
            entries_counter: None,
            consumer: crate::access::ScanConsumer::Inventory,
        };
        let walk = walk_inventory::<CloneSink>(&opts);
        assert!(!walk.stats.cancelled);
        assert!(walk.stats.clone_attrs, "APFS volume must expose clone attrs");
        assert_eq!(walk.sink.records.len(), 2);
        let ids: Vec<u64> = walk.sink.records.iter().map(|r| r.0).collect();
        assert!(ids[0] != 0 && ids[0] == ids[1], "clone pair shares clone id");
        assert!(walk
            .sink
            .records
            .iter()
            .all(|r| r.1 && r.2 == 2 && r.4 && r.3 & super::EF_SHARES_ALL_BLOCKS != 0));
    }
}
