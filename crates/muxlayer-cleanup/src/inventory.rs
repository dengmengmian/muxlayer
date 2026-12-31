//! Unified read-only file inventory engine.
//!
//! One traversal produces entries that derive accounting, project sizing and
//! (in later stages) persistent indexing. macOS uses `getattrlistbulk(2)` with
//! a bounded worker pool; other platforms fall back to a real `read_dir` +
//! `lstat` implementation (never placeholder metadata).

use std::collections::VecDeque;
use std::ffi::OsStr;
#[cfg(target_os = "macos")]
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use crate::fsmeta::MetaExt;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    Other,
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

#[derive(Debug, Clone, Copy)]
pub struct InventoryEntry<'a> {
    pub name: &'a OsStr,
    pub kind: EntryKind,
    pub dev: u64,
    pub ino: u64,
    pub nlink: u64,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub mtime_ns: Option<i64>,
    /// Platform file flags (macOS st_flags / attrlist ATTR_CMN_FLAGS).
    pub flags: u32,
    pub dataless: bool,
}

impl InventoryEntry<'_> {
    pub fn is_cloud_placeholder(&self) -> bool {
        self.dataless || (self.flags & 0x4000_0000 != 0)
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
    pub skip: Option<&'a (dyn Fn(&Path) -> bool + Send + Sync)>,
    pub cancel: Option<&'a (dyn Fn() -> bool + Send + Sync)>,
    /// On macOS, prevent dataless (cloud placeholder) materialization process-wide.
    pub disable_dataless_materialization: bool,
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
        }
    }
}

/// Serial options for callers whose skip/cancel closures are not `Sync`.
pub struct SerialInventoryOptions<'a> {
    pub root: &'a Path,
    pub same_device: bool,
    pub skip: Option<&'a dyn Fn(&Path) -> bool>,
    pub cancel: Option<&'a dyn Fn() -> bool>,
    pub disable_dataless_materialization: bool,
    /// Optional progress counter incremented in batches of 256 entries.
    pub entries_counter: Option<&'a AtomicU64>,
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
    pub used_bulk: bool,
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
        self.used_bulk |= o.used_bulk;
        self.cancelled |= o.cancelled;
    }
}

pub struct InventoryWalk<S: InventorySink> {
    pub sink: S,
    pub stats: InventoryStats,
}

#[derive(Clone, Copy)]
struct RawEntry {
    kind: EntryKind,
    dev: u64,
    ino: u64,
    nlink: u64,
    logical_bytes: u64,
    allocated_bytes: u64,
    mtime_ns: Option<i64>,
    flags: u32,
    dataless: bool,
}

struct Hooks<'a, F: ?Sized, C: ?Sized> {
    same_device: bool,
    skip: Option<&'a F>,
    cancel: Option<&'a C>,
    disable_dataless: bool,
    entries_counter: Option<&'a AtomicU64>,
}

impl<F: ?Sized, C: Fn() -> bool + ?Sized> Hooks<'_, F, C> {
    fn cancelled(&self) -> bool {
        self.cancel.map(|f| f()).unwrap_or(false)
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

fn raw_from_meta(meta: &fs::Metadata) -> RawEntry {
    let ft = meta.file_type();
    let flags = meta.flags();
    if ft.is_symlink() {
        return RawEntry {
            kind: EntryKind::Symlink,
            dev: meta.dev(),
            ino: meta.ino(),
            nlink: meta.nlink(),
            logical_bytes: 0,
            allocated_bytes: 0,
            mtime_ns: Some(
                meta.mtime()
                    .saturating_mul(1_000_000_000)
                    .saturating_add(meta.mtime_nsec()),
            ),
            flags,
            dataless: false,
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
    let allocated = if kind == EntryKind::File {
        meta.blocks().saturating_mul(512)
    } else {
        0
    };
    RawEntry {
        kind,
        dev: meta.dev(),
        ino: meta.ino(),
        nlink: meta.nlink(),
        logical_bytes: if kind == EntryKind::File { meta.len() } else { 0 },
        allocated_bytes: allocated,
        mtime_ns,
        flags,
        dataless: flags & 0x4000_0000 != 0,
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
) where F: Fn(&Path) -> bool, C: Fn() -> bool {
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
        kind: raw.kind,
        dev: raw.dev,
        ino: raw.ino,
        nlink: raw.nlink,
        logical_bytes: raw.logical_bytes,
        allocated_bytes: raw.allocated_bytes,
        mtime_ns: raw.mtime_ns,
        flags: raw.flags,
        dataless: raw.dataless,
    };
    sink.record(parent, &entry);
    stats.entries += 1;
    if let Some(counter) = hooks.entries_counter {
        if stats.entries % 256 == 0 {
            counter.fetch_add(256, Ordering::Relaxed);
        }
    }
    match raw.kind {
        EntryKind::File => stats.files += 1,
        EntryKind::Dir => {
            stats.dirs += 1;
            children.push(parent.join(name));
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
) where F: Fn(&Path) -> bool, C: Fn() -> bool {
    stats.dirs_enumerated += 1;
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
) where F: Fn(&Path) -> bool, C: Fn() -> bool {
    let mut local_entries: Vec<(OsString, RawEntry)> = Vec::new();
    let mut local_errors: Vec<(PathBuf, InventoryErrorKind, String)> = Vec::new();
    let mut bulk_calls = 0u64;
    let cancel_closure = || hooks.cancelled();
    let result = macos::enumerate_bulk(
        parent,
        buf,
        Some(&cancel_closure),
        &mut local_entries,
        &mut local_errors,
        &mut bulk_calls,
    );
    match result {
        Ok(()) => {
            stats.dirs_enumerated += 1;
            stats.bulk_calls += bulk_calls;
            stats.used_bulk = true;
            for (path, kind, msg) in local_errors {
                stats.errors += 1;
                sink.record_error(&path, kind, &msg);
            }
            for (name, raw) in local_entries {
                handle_raw(parent, &name, raw, root_dev, hooks, sink, stats, children);
            }
        }
        Err(_errno) => {
            // Unsupported bulk attributes / open failure: exact read_dir+lstat
            // fallback (still real metadata, never synthetic values).
            enumerate_std_dir(parent, root_dev, hooks, sink, stats, children);
        }
    }
}

#[cfg(not(target_os = "macos"))]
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

fn process_dir<S: InventorySink, F: ?Sized, C: ?Sized>(
    dir: &Path,
    root_dev: u64,
    hooks: &Hooks<'_, F, C>,
    buf: &mut AlignedBuf,
    sink: &mut S,
    stats: &mut InventoryStats,
) -> Vec<PathBuf> where F: Fn(&Path) -> bool, C: Fn() -> bool {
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

fn walk_serial_inner<S: InventorySink, F: ?Sized, C: ?Sized>(
    root: &Path,
    hooks: &Hooks<'_, F, C>,
) -> InventoryWalk<S>
where
    F: Fn(&Path) -> bool,
    C: Fn() -> bool,
{
    walk_serial_inner_with_sink(root, hooks, S::default())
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
        let children = process_dir(&dir, root_dev, hooks, &mut buf, &mut state.sink, &mut state.stats);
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

/// Walk a directory tree serially with non-Sync closures.
pub fn walk_inventory_serial<S: InventorySink>(
    opts: &SerialInventoryOptions<'_>,
) -> InventoryWalk<S> {
    let hooks: Hooks<'_, dyn Fn(&Path) -> bool, dyn Fn() -> bool> = Hooks {
        same_device: opts.same_device,
        skip: opts.skip,
        cancel: opts.cancel,
        disable_dataless: opts.disable_dataless_materialization,
        entries_counter: opts.entries_counter,
    };
    walk_serial_inner(opts.root, &hooks)
}

/// Serial walk with a caller-provided sink (for sinks that carry per-root
/// configuration and cannot be constructed via `Default`).
pub fn walk_inventory_serial_with_sink<S: InventorySink>(
    opts: &SerialInventoryOptions<'_>,
    sink: S,
) -> InventoryWalk<S> {
    let hooks: Hooks<'_, dyn Fn(&Path) -> bool, dyn Fn() -> bool> = Hooks {
        same_device: opts.same_device,
        skip: opts.skip,
        cancel: opts.cancel,
        disable_dataless: opts.disable_dataless_materialization,
        entries_counter: opts.entries_counter,
    };
    walk_serial_inner_with_sink(opts.root, &hooks, sink)
}

/// Walk a directory tree with bounded parallel workers.
pub fn walk_inventory<S: InventorySink>(opts: &InventoryOptions<'_>) -> InventoryWalk<S> {
    let hooks = Hooks::<dyn Fn(&Path) -> bool + Send + Sync, dyn Fn() -> bool + Send + Sync> {
        same_device: opts.same_device,
        skip: opts.skip,
        cancel: opts.cancel,
        disable_dataless: opts.disable_dataless_materialization,
        entries_counter: None,
    };
    let workers = opts.concurrency.clamp(1, 8);
    if workers == 1 {
        return walk_serial_inner(opts.root, &hooks);
    }
    let root_dev = match root_meta_and_dev(opts.root) {
        Ok(dev) => dev,
        Err((kind, msg)) => {
            let mut sink = S::default();
            let mut stats = InventoryStats::default();
            stats.errors = 1;
            sink.record_error(opts.root, kind, &msg);
            return InventoryWalk { sink, stats };
        }
    };
    let shared = Arc::new(Shared {
        queue: Mutex::new(QueueState {
            dirs: VecDeque::from([opts.root.to_path_buf()]),
            active: 1,
        }),
        cv: Condvar::new(),
        cancelled: AtomicBool::new(false),
    });
    let mut states: Vec<WorkerState<S>> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..workers {
            let shared = Arc::clone(&shared);
            let hooks_ref = &hooks;
            handles.push(scope.spawn(move || {
                let mut state = WorkerState::<S> {
                    sink: S::default(),
                    stats: InventoryStats::default(),
                };
                let mut buf = AlignedBuf::default();
                loop {
                    if opts.cancel.map(|f| f()).unwrap_or(false) {
                        if !shared.cancelled.swap(true, Ordering::SeqCst) {
                            shared.cv.notify_all();
                        }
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
                        hooks_ref,
                        &mut buf,
                        &mut state.sink,
                        &mut state.stats,
                    );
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
    if shared.cancelled.load(Ordering::SeqCst) {
        for s in &mut states {
            s.stats.cancelled = true;
        }
    }
    let mut iter = states.into_iter();
    let mut first = iter.next().unwrap_or(WorkerState::<S> {
        sink: S::default(),
        stats: InventoryStats::default(),
    });
    for other in iter {
        first.sink.merge(other.sink);
        first.stats.merge(&other.stats);
    }
    InventoryWalk {
        sink: first.sink,
        stats: first.stats,
    }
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
        assert!(serial.stats.used_bulk, "macOS inventory must use getattrlistbulk");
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
        };
        let cancelled = walk_inventory_serial::<CountSink>(&opts_cancel);
        assert!(cancelled.stats.cancelled);
        assert_eq!(cancelled.sink.files, 0);
    }
}
