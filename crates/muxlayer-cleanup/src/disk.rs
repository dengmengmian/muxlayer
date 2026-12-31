//! R5-A — read-only disk usage analysis.
//!
//! Walks a user-chosen directory (or volume root) without following symlinks,
//! deduplicates hardlinks by `(dev, ino)`, stops at filesystem mount points and
//! treats application packages (`.app`, `.photoslibrary`, ...) as leaf nodes.
//! Aggregates allocated (`st_blocks * 512`) and logical (`st_size`) bytes per
//! directory node, tracks categories, permission errors and supports
//! cancellation plus subtree refresh. Never modifies the filesystem and never
//! suggests or performs cleanup.

use crate::fsmeta::MetaExt;
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::snapshot::{ScanCounters, ScanCoverage, SnapshotBuilder, SnapshotCollectOptions};
use crate::util::fnv1a_hex;

pub const CATEGORY_COUNT: usize = 12;
pub const CATEGORY_KEYS: &[&str] = &[
    "apps",
    "dev_projects",
    "documents",
    "video",
    "images",
    "audio",
    "archives",
    "installers",
    "caches",
    "logs",
    "other",
    "unknown",
];

const CAT_APPS: usize = 0;
const CAT_DEV: usize = 1;
const CAT_DOCS: usize = 2;
const CAT_VIDEO: usize = 3;
const CAT_IMAGES: usize = 4;
const CAT_AUDIO: usize = 5;
const CAT_ARCHIVES: usize = 6;
const CAT_INSTALLERS: usize = 7;
const CAT_CACHES: usize = 8;
const CAT_LOGS: usize = 9;
const CAT_OTHER: usize = 10;

/// Directory/package/mount-leaf tree nodes kept for navigation. Real macOS
/// whole-disk scans routinely have several hundred thousand directories; the
/// old 250k cap truncated `/`. 1M keeps the tree bounded: millions of files
/// are counters, and package internals aggregate into one leaf node.
const MAX_NODES: usize = 1_000_000;

const PROGRESS_EVERY: u64 = 512;

const DEV_MARKERS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "go.mod",
    "pyproject.toml",
    "requirements.txt",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "CMakeLists.txt",
    "Package.swift",
    ".git",
];

// ---------------------------------------------------------------------------
// Volumes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeInfo {
    pub path: String,
    pub mount_point: String,
    pub device: Option<String>,
    pub fs_type: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
    pub read_only: bool,
    pub local: bool,
    pub network: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct MountRow {
    pub device: String,
    pub mount_point: String,
    pub fs_type: String,
    pub flags: String,
}

/// Cached mount table (TTL 1500 ms). Several UI polls call `volume_info` /
/// `disk_volumes` repeatedly; spawning `/sbin/mount` on each call was a
/// significant hidden cost. A short TTL still observes volume changes.
#[allow(clippy::type_complexity)]
pub(crate) fn cached_mount_table() -> Vec<MountRow> {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<Option<(std::time::Instant, Vec<MountRow>)>>> = OnceLock::new();
    let cell = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cell.lock() {
        if let Some((at, rows)) = guard.as_ref() {
            if at.elapsed().as_millis() < 1500 {
                return rows.clone();
            }
        }
    }
    let parsed: Vec<MountRow> = parse_mount_table()
        .into_iter()
        .map(|(device, mount_point, fs_type, flags)| MountRow {
            device,
            mount_point,
            fs_type,
            flags,
        })
        .collect();
    if let Ok(mut guard) = cell.lock() {
        *guard = Some((std::time::Instant::now(), parsed.clone()));
    }
    parsed
}

fn parse_mount_table() -> Vec<(String, String, String, String)> {
    // (device, mount_point, fs_type, flags)
    let args: Vec<OsString> = vec![];
    let env = vec![
        (
            OsString::from("PATH"),
            OsString::from("/sbin:/usr/sbin:/bin:/usr/bin"),
        ),
        (OsString::from("LC_ALL"), OsString::from("C")),
    ];
    let out = crate::proc::run_command(
        std::ffi::OsStr::new("/sbin/mount"),
        &args,
        None,
        &env,
        std::time::Duration::from_millis(2000),
        512 * 1024,
    );
    if out.spawn_error.is_some() {
        return Vec::new();
    }
    let mut rows = Vec::new();
    for line in out.stdout_lossy().lines() {
        // `device on /mount/point (apfs, local, journaled)`
        let Some((dev, rest)) = line.split_once(" on ") else {
            continue;
        };
        let Some(idx) = rest.rfind(" (") else {
            continue;
        };
        let mount = rest[..idx].trim().to_string();
        let flags_raw = rest[idx + 2..].trim_end_matches(')');
        let mut parts = flags_raw.split(',').map(|s| s.trim().to_string());
        let fs_type = parts.next().unwrap_or_default();
        let flags = parts.collect::<Vec<_>>().join(",");
        rows.push((dev.trim().to_string(), mount, fs_type, flags));
    }
    rows
}

fn is_network_fs(fs_type: &str) -> bool {
    matches!(
        fs_type.to_ascii_lowercase().as_str(),
        "nfs" | "smbfs" | "afpfs" | "cifs" | "webdav" | "9p" | "ftp" | "osxfuse" | "macfuse"
    )
}

#[cfg(unix)]
pub fn volume_info(path: &Path) -> Option<VolumeInfo> {
    let vfs = rustix::fs::statvfs(path).ok()?;
    let frsize = if vfs.f_frsize > 0 {
        vfs.f_frsize
    } else {
        vfs.f_bsize
    };
    let total = vfs.f_blocks.saturating_mul(frsize);
    let free = vfs.f_bfree.saturating_mul(frsize);
    let avail = vfs.f_bavail.saturating_mul(frsize);
    let used = total.saturating_sub(free);
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mounts = cached_mount_table();
    let mut best: Option<(String, String, String, String)> = None;
    for row in &mounts {
        let (dev, mount, fs_type, flags) =
            (&row.device, &row.mount_point, &row.fs_type, &row.flags);
        if canon.starts_with(mount)
            && best
                .as_ref()
                .map(|b| mount.len() > b.1.len())
                .unwrap_or(true)
        {
            best = Some((dev.clone(), mount.clone(), fs_type.clone(), flags.clone()));
        }
    }
    let read_only = vfs.f_flag.contains(rustix::fs::StatVfsMountFlags::RDONLY);
    // On macOS the sealed root `/` is mounted read-only while user and temp
    // directories are firmlinked to the writable Data volume. The mount table
    // only lists `/`, so statvfs is the authoritative signal for writability;
    // when the target is writable but matched `/`, report the backing Data mount.
    if let Some((_, mnt, _, _)) = best.as_ref() {
        if mnt == "/" && !read_only && !canon.starts_with("/System/Volumes/Data") {
            if let Some(data) = mounts
                .iter()
                .find(|row| row.mount_point == "/System/Volumes/Data")
            {
                best = Some((
                    data.device.clone(),
                    data.mount_point.clone(),
                    data.fs_type.clone(),
                    data.flags.clone(),
                ));
            }
        }
    }
    let (device, mount_point, fs_type, _flags) = match best {
        Some((dev, mnt, ft, fl)) => (Some(dev), mnt, ft, fl),
        None => (None, "/".to_string(), "unknown".to_string(), String::new()),
    };
    let network = is_network_fs(&fs_type);
    Some(VolumeInfo {
        path: canon.to_string_lossy().into_owned(),
        mount_point,
        device,
        fs_type,
        total_bytes: total,
        free_bytes: free,
        available_bytes: avail,
        used_bytes: used,
        read_only,
        local: !network,
        network,
    })
}

/// Windows volume capacity/accounting is not implemented yet; callers treat
/// `None` as "volume info unavailable" instead of inventing values.
#[cfg(not(unix))]
pub fn volume_info(_path: &Path) -> Option<VolumeInfo> {
    None
}

/// List the startup volume and mounted local external volumes under
/// `/Volumes` (network volumes are reported but flagged).
pub fn disk_volumes() -> Vec<VolumeInfo> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for path in ["/", "/System/Volumes/Data"] {
        let p = Path::new(path);
        if let Some(v) = volume_info(p) {
            // Report the startup container once, keyed by mount point.
            let inserted = seen.insert(v.device.clone().unwrap_or_else(|| v.mount_point.clone()));
            if path == "/" && inserted {
                out.push(v);
            }
        }
    }
    if let Ok(rd) = fs::read_dir("/Volumes") {
        let mut mounts: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        mounts.sort();
        for m in mounts {
            let name = m
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&m) else {
                continue;
            };
            if !meta.is_dir() {
                continue;
            }
            if let Some(v) = volume_info(&m) {
                if seen.insert(v.device.clone().unwrap_or_else(|| v.mount_point.clone())) {
                    out.push(v);
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Tree model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskNode {
    pub id: usize,
    pub path: String,
    pub name: String,
    pub parent: Option<usize>,
    pub depth: u32,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    /// Allocated bytes of hardlinked files (still counted once in allocated).
    pub hardlinked_bytes: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub symlink_count: u64,
    pub inaccessible_count: u64,
    pub mount_point: bool,
    pub package: bool,
    pub categories: [u64; CATEGORY_COUNT],
    pub children: Vec<usize>,
    /// Nodes replaced by a subtree refresh keep their slot but are unlinked.
    #[serde(default)]
    pub removed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskErrorCounts {
    pub permission_denied: u64,
    pub not_found: u64,
    pub other: u64,
    pub samples: Vec<DiskErrorSample>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskErrorSample {
    pub path: String,
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskProgress {
    pub entries: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub errors: u64,
    pub elapsed_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskScanSnapshot {
    pub scan_id: String,
    pub root: String,
    pub root_id: usize,
    pub nodes: Vec<DiskNode>,
    pub scanned_at_ms: i64,
    pub duration_ms: i64,
    /// completed | cancelled | failed
    pub state: String,
    pub cancelled: bool,
    pub errors: DiskErrorCounts,
    pub total_logical_bytes: u64,
    pub total_allocated_bytes: u64,
    pub total_files: u64,
    pub total_dirs: u64,
    pub total_symlinks: u64,
    pub inaccessible_dirs: u64,
    pub clone_uncertain: bool,
    pub fs_type: String,
    pub read_only_volume: bool,
    pub local_volume: bool,
    pub network_volume: bool,
    pub refreshed_at_ms: Option<i64>,
    pub version: u64,
    #[serde(default)]
    pub coverage: ScanCoverage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskCrumb {
    pub id: usize,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskCategoryBytes {
    pub key: String,
    pub allocated_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskNodeView {
    pub id: usize,
    pub path: String,
    pub name: String,
    pub parent: Option<usize>,
    pub depth: u32,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub hardlinked_bytes: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub symlink_count: u64,
    pub inaccessible_count: u64,
    pub package: bool,
    pub mount_point: bool,
    pub child_count: usize,
    pub categories: Vec<DiskCategoryBytes>,
    pub crumbs: Vec<DiskCrumb>,
    pub is_root: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskChildView {
    pub id: usize,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub share: f64,
    pub package: bool,
    pub mount_point: bool,
    pub inaccessible_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskChildrenView {
    pub node: DiskNodeView,
    pub children: Vec<DiskChildView>,
    pub total: usize,
    pub offset: usize,
    pub limit: usize,
    pub sort: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskOverview {
    pub volume: Option<VolumeInfo>,
    pub volumes: Vec<VolumeInfo>,
    pub home_volume: Option<VolumeInfo>,
    pub snapshot_meta: Option<DiskSnapshotMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskSnapshotMeta {
    pub scan_id: String,
    pub root: String,
    pub scanned_at_ms: i64,
    pub duration_ms: i64,
    pub state: String,
    pub cancelled: bool,
    pub total_logical_bytes: u64,
    pub total_allocated_bytes: u64,
    pub total_files: u64,
    pub total_dirs: u64,
    pub total_symlinks: u64,
    pub inaccessible_dirs: u64,
    pub errors: DiskErrorCounts,
    pub clone_uncertain: bool,
    pub fs_type: String,
    pub read_only_volume: bool,
    pub local_volume: bool,
    pub network_volume: bool,
    pub refreshed_at_ms: Option<i64>,
    pub version: u64,
    #[serde(default)]
    pub coverage: ScanCoverage,
}

impl DiskScanSnapshot {
    pub fn meta(&self) -> DiskSnapshotMeta {
        DiskSnapshotMeta {
            scan_id: self.scan_id.clone(),
            root: self.root.clone(),
            scanned_at_ms: self.scanned_at_ms,
            duration_ms: self.duration_ms,
            state: self.state.clone(),
            cancelled: self.cancelled,
            total_logical_bytes: self.total_logical_bytes,
            total_allocated_bytes: self.total_allocated_bytes,
            total_files: self.total_files,
            total_dirs: self.total_dirs,
            total_symlinks: self.total_symlinks,
            inaccessible_dirs: self.inaccessible_dirs,
            errors: self.errors.clone(),
            clone_uncertain: self.clone_uncertain,
            fs_type: self.fs_type.clone(),
            read_only_volume: self.read_only_volume,
            local_volume: self.local_volume,
            network_volume: self.network_volume,
            refreshed_at_ms: self.refreshed_at_ms,
            version: self.version,
            coverage: self.coverage.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// Classification
// ---------------------------------------------------------------------------

const VIDEO_EXT: &[&str] = &[
    "mp4", "mov", "mkv", "avi", "webm", "m4v", "wmv", "flv", "mpg", "mpeg",
];
const IMAGE_EXT: &[&str] = &[
    "jpg", "jpeg", "png", "heic", "heif", "gif", "tiff", "tif", "bmp", "webp", "raw", "cr2", "nef",
    "arw", "psd", "ai", "sketch", "fig",
];
const AUDIO_EXT: &[&str] = &[
    "mp3", "aac", "m4a", "flac", "wav", "aiff", "aif", "ogg", "opus", "wma",
];
const ARCHIVE_EXT: &[&str] = &[
    "zip", "tar", "gz", "bz2", "xz", "7z", "rar", "tgz", "zst", "lz4", "cab",
];
const INSTALLER_EXT: &[&str] = &["dmg", "pkg", "mpkg", "iso"];
const DOCUMENT_EXT: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "rtf", "pages", "numbers",
    "key", "csv", "epub", "odt", "ods",
];

fn ext_of(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn is_package_name(name: &str) -> bool {
    crate::snapshot::is_package_dir_name(name)
}

/// Category for a file/dir known from the shared inventory (no filesystem
/// stat): derives the same cache/log path context and extension rules as the
/// direct disk walker.
pub fn categorize_derived(
    name: &str,
    parent_path: &Path,
    in_dev_repo: bool,
    package_ext: bool,
) -> usize {
    let mut ctx = PathCtx::None;
    for comp in parent_path.components() {
        if let Some(s) = comp.as_os_str().to_str() {
            ctx = ctx_child(ctx, s);
        }
    }
    categorize_file(name, ctx, in_dev_repo, package_ext)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathCtx {
    None,
    Cache,
    Log,
}

fn ctx_child(ctx: PathCtx, name: &str) -> PathCtx {
    if ctx != PathCtx::None {
        return ctx;
    }
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "caches"
            | "cache"
            | "code cache"
            | "gpucache"
            | "deriveddata"
            | "derived data"
            | "shadercache"
            | "startupcache"
            | "cache2"
    ) {
        return PathCtx::Cache;
    }
    if matches!(
        lower.as_str(),
        "logs" | "log" | "diagnosticreports" | "logarchive"
    ) {
        return PathCtx::Log;
    }
    PathCtx::None
}

fn categorize_file(name: &str, ctx: PathCtx, in_dev_repo: bool, package_ext: bool) -> usize {
    if package_ext {
        let ext = ext_of(name);
        return match ext.as_str() {
            "photoslibrary" | "imovielibrary" | "tvlibrary" => CAT_IMAGES,
            _ => CAT_APPS,
        };
    }
    match ctx {
        PathCtx::Cache => return CAT_CACHES,
        PathCtx::Log => return CAT_LOGS,
        PathCtx::None => {}
    }
    if in_dev_repo {
        return CAT_DEV;
    }
    let ext = ext_of(name);
    if ext == "log" {
        return CAT_LOGS;
    }
    if VIDEO_EXT.contains(&ext.as_str()) {
        return CAT_VIDEO;
    }
    if IMAGE_EXT.contains(&ext.as_str()) {
        return CAT_IMAGES;
    }
    if AUDIO_EXT.contains(&ext.as_str()) {
        return CAT_AUDIO;
    }
    if ARCHIVE_EXT.contains(&ext.as_str()) {
        return CAT_ARCHIVES;
    }
    if INSTALLER_EXT.contains(&ext.as_str()) {
        return CAT_INSTALLERS;
    }
    if DOCUMENT_EXT.contains(&ext.as_str()) {
        return CAT_DOCS;
    }
    if [
        "cargo", "rs", "ts", "tsx", "js", "jsx", "go", "py", "rb", "java", "kt", "swift", "m",
        "mm", "h", "c", "cc", "cpp", "hpp", "lock", "toml", "json", "yaml", "yml", "sh", "zsh",
    ]
    .contains(&ext.as_str())
    {
        return CAT_DEV;
    }
    if ext.is_empty() {
        return CAT_OTHER;
    }
    CAT_OTHER
}

// ---------------------------------------------------------------------------
// Scanner
// ---------------------------------------------------------------------------

struct WalkCtx<'a> {
    cancel: &'a dyn Fn() -> bool,
    cancelled: bool,
    progress: &'a dyn Fn(DiskProgress),
    started: std::time::Instant,
    entries: u64,
    errors: DiskErrorCounts,
    nodes: Vec<DiskNode>,
    seen_inodes: HashSet<(u64, u64)>,
    visited_dirs: HashSet<(u64, u64)>,
    root_dev: u64,
    /// Navigation-tree materialisation cap (perf/memory guard for UI nodes).
    /// Reaching it NEVER stops traversal, stats or snapshot collection.
    tree_node_limit: usize,
    tree_truncated: bool,
    tree_nodes_omitted: u64,
    exclusions: &'a [PathBuf],
    snap: Option<SnapshotBuilder>,
    home: Option<PathBuf>,
    mount_points: HashSet<String>,
    dirs_enumerated: u64,
    files_visited: u64,
    metadata_lookups: u64,
    skipped_special_paths: u64,
    skipped_system_metadata: u64,
    excluded_items: u64,
    cloud_placeholders: u64,
    denied: BTreeMap<String, (u64, Vec<String>)>,
    denied_samples: Vec<String>,
}

impl<'a> WalkCtx<'a> {
    fn is_excluded(&self, path: &Path) -> bool {
        self.exclusions
            .iter()
            .any(|e| path == e || path.starts_with(e))
    }

    fn record_error(&mut self, path: &Path, e: &std::io::Error) {
        let kind = match e.kind() {
            std::io::ErrorKind::PermissionDenied => {
                self.errors.permission_denied += 1;
                "permission_denied"
            }
            std::io::ErrorKind::NotFound => {
                self.errors.not_found += 1;
                "not_found"
            }
            _ => {
                self.errors.other += 1;
                "other"
            }
        };
        let category =
            crate::snapshot::classify_permission_denied(path, self.home.as_deref(), kind)
                .to_string();
        let entry = self.denied.entry(category).or_insert((0, Vec::new()));
        entry.0 += 1;
        if entry.1.len() < 12 {
            entry.1.push(path.to_string_lossy().into_owned());
        }
        if self.denied_samples.len() < 100 {
            self.denied_samples
                .push(path.to_string_lossy().into_owned());
        }
        if self.errors.samples.len() < 50 {
            self.errors.samples.push(DiskErrorSample {
                path: path.to_string_lossy().into_owned(),
                kind: kind.to_string(),
                message: e.to_string(),
            });
        }
    }

    fn tick(&mut self, bytes: u64, dirs: u64) {
        self.entries += 1;
        if self.entries.is_multiple_of(PROGRESS_EVERY) {
            (self.progress)(DiskProgress {
                entries: self.entries,
                dirs,
                bytes,
                errors: self.errors.permission_denied + self.errors.not_found + self.errors.other,
                elapsed_ms: self.started.elapsed().as_millis() as i64,
            });
        }
    }
}

fn new_node(path: &Path, name: String, parent: Option<usize>, depth: u32) -> DiskNode {
    DiskNode {
        id: 0,
        path: path.to_string_lossy().into_owned(),
        name,
        parent,
        depth,
        logical_bytes: 0,
        allocated_bytes: 0,
        hardlinked_bytes: 0,
        file_count: 0,
        dir_count: 0,
        symlink_count: 0,
        inaccessible_count: 0,
        mount_point: false,
        package: false,
        categories: [0u64; CATEGORY_COUNT],
        children: Vec::new(),
        removed: false,
    }
}

fn add_file_to_node(node: &mut DiskNode, alloc: u64, logical: u64, cat: usize, hardlinked: bool) {
    node.allocated_bytes = node.allocated_bytes.saturating_add(alloc);
    node.logical_bytes = node.logical_bytes.saturating_add(logical);
    node.file_count += 1;
    if hardlinked {
        node.hardlinked_bytes = node.hardlinked_bytes.saturating_add(alloc);
    }
    node.categories[cat] = node.categories[cat].saturating_add(alloc);
}

fn merge_child_into_parent(parent: &mut DiskNode, child: &DiskNode) {
    parent.allocated_bytes = parent.allocated_bytes.saturating_add(child.allocated_bytes);
    parent.logical_bytes = parent.logical_bytes.saturating_add(child.logical_bytes);
    parent.hardlinked_bytes = parent
        .hardlinked_bytes
        .saturating_add(child.hardlinked_bytes);
    parent.file_count += child.file_count;
    parent.dir_count += child.dir_count + 1;
    parent.symlink_count += child.symlink_count;
    parent.inaccessible_count += child.inaccessible_count;
    for i in 0..CATEGORY_COUNT {
        parent.categories[i] = parent.categories[i].saturating_add(child.categories[i]);
    }
}

/// Walk a package directory (leaf) accumulating totals without creating
/// child nodes (or snapshot file records: packages are module-skipped).
#[allow(clippy::too_many_arguments)]
fn walk_package(
    ctx: &mut WalkCtx<'_>,
    path: &Path,
    name: &str,
    parent: Option<usize>,
    depth: u32,
    pctx: PathCtx,
    in_dev: bool,
) -> DiskNode {
    let mut node = new_node(path, name.to_string(), parent, depth);
    node.package = true;
    let package_ext = is_package_name(name);
    let cat = categorize_file(name, pctx, in_dev, package_ext);
    let mut stack: Vec<(PathBuf, PathCtx, bool)> = vec![(path.to_path_buf(), pctx, in_dev)];
    while let Some((dir, dctx, ddev)) = stack.pop() {
        if (ctx.cancel)() {
            ctx.cancelled = true;
            break;
        }
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => {
                ctx.dirs_enumerated += 1;
                crate::access::record_directory_enumeration(&dir);
                rd
            }
            Err(e) => {
                ctx.record_error(&dir, &e);
                node.inaccessible_count += 1;
                continue;
            }
        };
        for entry in rd {
            if (ctx.cancel)() {
                ctx.cancelled = true;
                break;
            }
            let Ok(entry) = entry else {
                ctx.errors.other += 1;
                continue;
            };
            let p = entry.path();
            if ctx.is_excluded(&p) {
                ctx.excluded_items += 1;
                continue;
            }
            ctx.metadata_lookups += 1;
            crate::access::record(crate::access::AccessKind::FileMetadata, 1);
            let Ok(meta) = fs::symlink_metadata(&p) else {
                ctx.errors.other += 1;
                continue;
            };
            let ft = meta.file_type();
            let child_name = entry.file_name().to_string_lossy().into_owned();
            if ft.is_symlink() {
                node.symlink_count += 1;
                ctx.tick(0, node.dir_count);
            } else if ft.is_dir() {
                if meta.dev() != ctx.root_dev {
                    node.inaccessible_count += 1;
                    continue;
                }
                node.dir_count += 1;
                stack.push((p, ctx_child(dctx, &child_name), ddev));
                ctx.tick(0, node.dir_count);
            } else if ft.is_file() {
                ctx.files_visited += 1;
                if meta.is_dataless() {
                    ctx.cloud_placeholders += 1;
                }
                let key = (meta.dev(), meta.ino());
                let nlink = meta.nlink();
                let mut hardlinked = false;
                let counted = if nlink > 1 {
                    ctx.seen_inodes.insert(key)
                } else {
                    true
                };
                if nlink > 1 {
                    hardlinked = true;
                }
                if counted {
                    let alloc = meta.blocks().saturating_mul(512);
                    let logical = meta.len();
                    add_file_to_node(&mut node, alloc, logical, cat, hardlinked);
                }
                ctx.tick(0, node.dir_count);
            }
        }
    }
    node
}

/// Result of walking one directory: either skipped (duplicate/visited dir),
/// or a node with its exact aggregate statistics. `id` is `Some` only when the
/// directory was materialised into the navigation tree; detached directories
/// still contribute their full totals to the nearest materialised ancestor
/// and to the shared snapshot / coverage counters.
struct WalkedDir {
    skipped: bool,
    id: Option<usize>,
    agg: DiskNode,
}

impl WalkedDir {
    fn skipped(path: &Path, name: &str, parent: Option<usize>, depth: u32) -> Self {
        Self {
            skipped: true,
            id: None,
            agg: new_node(path, name.to_string(), parent, depth),
        }
    }
}

/// Scan one directory node recursively. Directory entries are read exactly
/// once (dev-marker detection reuses the sorted entries). Mount points are
/// detected from the mount table (same-dev APFS volume groups cannot rely on
/// `st_dev` alone) plus visited `(dev, ino)` protection against firmlink
/// aliases.
///
/// The traversal is always complete: when the navigation-node cap is reached
/// (`tree_node_limit`), directories are walked without materialising DiskNode
/// slots (`id: None`) and their aggregates merge into the parent, so totals,
/// category bytes, shared snapshot records and coverage counters stay exact.
#[allow(clippy::too_many_arguments)]
fn scan_dir_node(
    ctx: &mut WalkCtx<'_>,
    path: &Path,
    name: &str,
    parent: Option<usize>,
    depth: u32,
    pctx: PathCtx,
    in_dev: bool,
    has_dev_marker: bool,
    snap_parent: Option<u32>,
    root_index: u16,
    dir_identity: (u64, u64),
    can_materialize: bool,
) -> WalkedDir {
    if !ctx.visited_dirs.insert(dir_identity) {
        return WalkedDir::skipped(path, name, parent, depth);
    }
    let materialize = can_materialize && ctx.nodes.len() < ctx.tree_node_limit;
    let my_id = if materialize {
        let id = ctx.nodes.len();
        ctx.nodes
            .push(new_node(path, name.to_string(), parent, depth));
        ctx.nodes[id].id = id;
        Some(id)
    } else {
        ctx.tree_truncated = true;
        ctx.tree_nodes_omitted += 1;
        None
    };
    let mut agg = new_node(path, name.to_string(), parent, depth);
    if let Some(id) = my_id {
        agg.id = id;
    }
    let snap_dir = match ctx.snap.as_mut() {
        Some(b) => b.add_dir(path, snap_parent, root_index, 0),
        None => None,
    };
    if snap_dir.is_none() && ctx.snap.is_some() {
        ctx.skipped_special_paths += 1;
    }
    let dctx = ctx_child(pctx, name);
    let rd = match fs::read_dir(path) {
        Ok(rd) => {
            ctx.dirs_enumerated += 1;
            crate::access::record_directory_enumeration(path);
            rd
        }
        Err(e) => {
            ctx.record_error(path, &e);
            agg.inaccessible_count += 1;
            return WalkedDir {
                skipped: false,
                id: my_id,
                agg,
            };
        }
    };
    let mut entries: Vec<(PathBuf, String, fs::Metadata)> = Vec::new();
    for entry in rd {
        if (ctx.cancel)() {
            ctx.cancelled = true;
            break;
        }
        let Ok(entry) = entry else {
            ctx.errors.other += 1;
            continue;
        };
        let p = entry.path();
        let child_name = entry.file_name().to_string_lossy().into_owned();
        ctx.metadata_lookups += 1;
        crate::access::record(crate::access::AccessKind::FileMetadata, 1);
        match fs::symlink_metadata(&p) {
            Ok(meta) => entries.push((p, child_name, meta)),
            Err(e) => ctx.record_error(&p, &e),
        }
    }
    entries.sort_by(|a, b| a.1.cmp(&b.1));
    // Detect development markers from the single listing we already read.
    let dev_marker = has_dev_marker
        || entries
            .iter()
            .any(|(_, n, _)| DEV_MARKERS.iter().any(|m| *m == n));
    if entries.iter().any(|(_, n, m)| n == ".git" && m.is_dir()) {
        if let Some(b) = ctx.snap.as_mut() {
            b.note_dir_has_git(snap_dir);
        }
    }
    for (p, child_name, meta) in entries {
        if (ctx.cancel)() {
            ctx.cancelled = true;
            break;
        }
        if ctx.is_excluded(&p) {
            ctx.excluded_items += 1;
            ctx.tick(0, agg.dir_count);
            continue;
        }
        let ft = meta.file_type();
        if ft.is_symlink() {
            agg.symlink_count += 1;
            ctx.tick(0, agg.dir_count);
            continue;
        }
        if ft.is_dir() {
            if crate::scope::is_system_metadata_dir(&child_name) {
                ctx.skipped_system_metadata += 1;
                ctx.tick(0, agg.dir_count);
                continue;
            }
            let p_str = p.to_string_lossy();
            let pseudo =
                crate::scope::is_pseudo_scan_path(&p) || ctx.mount_points.contains(p_str.as_ref());
            let mount_boundary = meta.dev() != ctx.root_dev || pseudo;
            if mount_boundary {
                // Mount point / pseudo volume / system support: display as a
                // leaf node so users see it exists, but never descend.
                let mount_parent = my_id.filter(|_| ctx.nodes.len() < ctx.tree_node_limit);
                if let Some(parent_id) = mount_parent {
                    let cid = ctx.nodes.len();
                    let mut n = new_node(&p, child_name, Some(parent_id), depth + 1);
                    n.id = cid;
                    n.mount_point = true;
                    ctx.nodes.push(n);
                    agg.children.push(cid);
                } else {
                    ctx.tree_truncated = true;
                    ctx.tree_nodes_omitted += 1;
                }
                ctx.tick(0, agg.dir_count);
                continue;
            }
            let child_in_dev = dev_marker || in_dev;
            if is_package_name(&child_name) {
                let child_ctx = ctx_child(dctx, &child_name);
                let mut pkg = walk_package(
                    ctx,
                    &p,
                    &child_name,
                    my_id,
                    depth + 1,
                    child_ctx,
                    child_in_dev,
                );
                if my_id.is_some() && ctx.nodes.len() < ctx.tree_node_limit {
                    let cid = ctx.nodes.len();
                    pkg.id = cid;
                    let pkg_for_merge = pkg.clone();
                    ctx.nodes.push(pkg);
                    agg.children.push(cid);
                    merge_child_into_parent(&mut agg, &pkg_for_merge);
                } else {
                    ctx.tree_truncated = true;
                    ctx.tree_nodes_omitted += 1;
                    merge_child_into_parent(&mut agg, &pkg);
                }
                ctx.tick(0, agg.dir_count);
                continue;
            }
            let child = scan_dir_node(
                ctx,
                &p,
                &child_name,
                Some(my_id.unwrap_or(parent.unwrap_or(0))).filter(|_| my_id.is_some()),
                depth + 1,
                dctx,
                child_in_dev,
                false,
                snap_dir,
                root_index,
                (meta.dev(), meta.ino()),
                my_id.is_some(),
            );
            if !child.skipped {
                if let Some(cid) = child.id {
                    if my_id.is_some() {
                        agg.children.push(cid);
                    }
                }
                merge_child_into_parent(&mut agg, &child.agg);
            }
            ctx.tick(0, agg.dir_count);
            continue;
        }
        if ft.is_file() {
            ctx.files_visited += 1;
            if meta.is_dataless() {
                ctx.cloud_placeholders += 1;
            }
            if let Some(sd) = snap_dir {
                if p.to_str().is_none() {
                    ctx.skipped_special_paths += 1;
                } else if let Some(b) = ctx.snap.as_mut() {
                    b.add_file(Some(sd), &child_name, &p, &meta);
                }
            }
            let key = (meta.dev(), meta.ino());
            let nlink = meta.nlink();
            let hardlinked = nlink > 1;
            let counted = if hardlinked {
                ctx.seen_inodes.insert(key)
            } else {
                true
            };
            if counted {
                let alloc = meta.blocks().saturating_mul(512);
                let logical = meta.len();
                let cat = categorize_file(&child_name, dctx, dev_marker || in_dev, false);
                add_file_to_node(&mut agg, alloc, logical, cat, hardlinked);
            }
            ctx.tick(meta.blocks().saturating_mul(512), agg.dir_count);
        }
    }
    if let Some(id) = my_id {
        agg.id = id;
        let out = agg.clone();
        ctx.nodes[id] = agg;
        WalkedDir {
            skipped: false,
            id: Some(id),
            agg: out,
        }
    } else {
        WalkedDir {
            skipped: false,
            id: None,
            agg,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DiskScanOptions {
    pub exclusions: Vec<PathBuf>,
    /// Hard cap for materialised directory navigation nodes (default
    /// `MAX_NODES`). Traversal, totals and the shared snapshot continue past
    /// the cap; only UI tree nodes are omitted and disclosed honestly.
    pub tree_node_limit: Option<usize>,
    pub snapshot: Option<SnapshotCollectOptions>,
    pub home: Option<PathBuf>,
    pub scope_kind: String,
    pub scope_label_key: String,
    pub scope_fingerprint: String,
    pub volume_ids: Vec<String>,
    pub roots_display: Vec<String>,
    pub volumes_discovered: u32,
    pub skipped_volumes: Vec<String>,
    pub root_label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DiskScanOutput {
    pub disk: DiskScanSnapshot,
    pub scan_snapshot: Option<crate::snapshot::ScanSnapshot>,
    pub counters: ScanCounters,
}

fn failed_disk_snapshot(
    root: String,
    started_ms: i64,
    duration_ms: i64,
    message: String,
    opts: &DiskScanOptions,
) -> DiskScanSnapshot {
    let mut coverage = ScanCoverage {
        scope_kind: opts.scope_kind.clone(),
        scope_label_key: opts.scope_label_key.clone(),
        scope_fingerprint: opts.scope_fingerprint.clone(),
        roots_scanned: Vec::new(),
        roots_display: opts.roots_display.clone(),
        volume_ids: opts.volume_ids.clone(),
        volumes_discovered: opts.volumes_discovered,
        volumes_scanned: 0,
        skipped_volumes: opts.skipped_volumes.clone(),
        exclusions: opts
            .exclusions
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        complete: false,
        partial_reason: Some("scan_failed".to_string()),
        ..Default::default()
    };
    coverage.mark_partial("scan_failed");
    DiskScanSnapshot {
        scan_id: fnv1a_hex(&["diskscan", &root, &started_ms.to_string()]),
        root,
        root_id: 0,
        nodes: Vec::new(),
        scanned_at_ms: started_ms,
        duration_ms,
        state: "failed".to_string(),
        cancelled: false,
        errors: DiskErrorCounts {
            other: 1,
            samples: vec![DiskErrorSample {
                path: String::new(),
                kind: "not_found".to_string(),
                message,
            }],
            ..Default::default()
        },
        total_logical_bytes: 0,
        total_allocated_bytes: 0,
        total_files: 0,
        total_dirs: 0,
        total_symlinks: 0,
        inaccessible_dirs: 0,
        clone_uncertain: false,
        fs_type: "unknown".to_string(),
        read_only_volume: false,
        local_volume: true,
        network_volume: false,
        refreshed_at_ms: None,
        version: 1,
        coverage,
    }
}

/// Scan a directory (or volume root) read-only with no exclusions/snapshot.
/// Kept as a compatibility wrapper over `scan_disk_scope`.
pub fn scan_disk(
    root: &Path,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DiskProgress),
) -> DiskScanSnapshot {
    scan_disk_scope(
        &[root.to_path_buf()],
        &DiskScanOptions::default(),
        cancel,
        progress,
    )
    .disk
}

/// Scan one or more roots read-only with optional exclusions, coverage
/// reporting and shared snapshot collection (R7).
pub fn scan_disk_scope(
    roots: &[PathBuf],
    opts: &DiskScanOptions,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DiskProgress),
) -> DiskScanOutput {
    let started = std::time::Instant::now();
    let started_ms = crate::util::now_ms();
    if roots.is_empty() {
        let disk = failed_disk_snapshot(
            String::new(),
            started_ms,
            0,
            "没有可扫描的根目录".to_string(),
            opts,
        );
        return DiskScanOutput {
            disk,
            scan_snapshot: None,
            counters: ScanCounters::default(),
        };
    }
    let mut valid: Vec<(PathBuf, fs::Metadata)> = Vec::new();
    for root in roots {
        match fs::canonicalize(root) {
            Ok(c) => match fs::symlink_metadata(&c) {
                Ok(m) => valid.push((c, m)),
                Err(e) => {
                    if roots.len() == 1 {
                        let duration_ms = started.elapsed().as_millis() as i64;
                        let disk = failed_disk_snapshot(
                            c.to_string_lossy().into_owned(),
                            started_ms,
                            duration_ms,
                            e.to_string(),
                            opts,
                        );
                        return DiskScanOutput {
                            disk,
                            scan_snapshot: None,
                            counters: ScanCounters::default(),
                        };
                    }
                }
            },
            Err(e) => {
                if roots.len() == 1 {
                    let duration_ms = started.elapsed().as_millis() as i64;
                    let disk = failed_disk_snapshot(
                        root.to_string_lossy().into_owned(),
                        started_ms,
                        duration_ms,
                        e.to_string(),
                        opts,
                    );
                    return DiskScanOutput {
                        disk,
                        scan_snapshot: None,
                        counters: ScanCounters::default(),
                    };
                }
            }
        }
    }
    if valid.is_empty() {
        let disk = failed_disk_snapshot(
            roots[0].to_string_lossy().into_owned(),
            started_ms,
            0,
            "扫描目录不存在或不可访问".to_string(),
            opts,
        );
        return DiskScanOutput {
            disk,
            scan_snapshot: None,
            counters: ScanCounters::default(),
        };
    }
    let vol = volume_info(&valid[0].0);
    let fs_type = vol
        .as_ref()
        .map(|v| v.fs_type.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let network = vol.as_ref().map(|v| v.network).unwrap_or(false);
    let read_only = vol.as_ref().map(|v| v.read_only).unwrap_or(false);
    let mount_points: HashSet<String> = cached_mount_table()
        .into_iter()
        .filter(|r| r.mount_point != "/")
        .map(|r| r.mount_point)
        .collect();
    let multi = valid.len() > 1;
    let snapshot_id = fnv1a_hex(&[
        "diskscan",
        &valid
            .iter()
            .map(|(p, _)| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("|"),
        &started_ms.to_string(),
    ]);
    let mut ctx = WalkCtx {
        cancel,
        cancelled: false,
        progress,
        started,
        entries: 0,
        errors: DiskErrorCounts::default(),
        nodes: Vec::new(),
        seen_inodes: HashSet::new(),
        visited_dirs: HashSet::new(),
        root_dev: 0,
        tree_node_limit: opts.tree_node_limit.unwrap_or(MAX_NODES).max(1),
        tree_truncated: false,
        tree_nodes_omitted: 0,
        exclusions: &opts.exclusions,
        snap: opts.snapshot.clone().map(SnapshotBuilder::new),
        home: opts.home.clone(),
        mount_points,
        dirs_enumerated: 0,
        files_visited: 0,
        metadata_lookups: 0,
        skipped_special_paths: 0,
        skipped_system_metadata: 0,
        excluded_items: 0,
        cloud_placeholders: 0,
        denied: BTreeMap::new(),
        denied_samples: Vec::new(),
    };
    let mut cancelled = false;
    let mut root_names: Vec<String> = Vec::new();
    if multi {
        let label = opts
            .root_label
            .clone()
            .unwrap_or_else(|| "多目录".to_string());
        let mut root = new_node(Path::new(""), label, None, 0);
        root.id = 0;
        ctx.nodes.push(root);
        for (ri, (canon, meta)) in valid.iter().enumerate() {
            if cancel() {
                cancelled = true;
                break;
            }
            root_names.push(canon.to_string_lossy().into_owned());
            if !meta.is_dir() {
                continue;
            }
            ctx.root_dev = meta.dev();
            let name = canon
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| canon.to_string_lossy().into_owned());
            let walked = scan_dir_node(
                &mut ctx,
                canon,
                &name,
                Some(0),
                1,
                PathCtx::None,
                false,
                false,
                None,
                ri as u16,
                (meta.dev(), meta.ino()),
                true,
            );
            if !walked.skipped {
                if let Some(cid) = walked.id {
                    ctx.nodes[0].children.push(cid);
                }
                merge_child_into_parent(&mut ctx.nodes[0], &walked.agg);
            }
        }
    } else {
        let (canon, meta) = &valid[0];
        root_names.push(canon.to_string_lossy().into_owned());
        ctx.root_dev = meta.dev();
        if meta.is_dir() {
            let root_name = canon
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| canon.to_string_lossy().into_owned());
            let _ = scan_dir_node(
                &mut ctx,
                canon,
                &root_name,
                None,
                0,
                PathCtx::None,
                false,
                false,
                None,
                0,
                (meta.dev(), meta.ino()),
                true,
            );
            cancelled = ctx.cancelled || cancel();
        } else if meta.is_file() {
            ctx.files_visited += 1;
            if meta.is_dataless() {
                ctx.cloud_placeholders += 1;
            }
            let mut node = new_node(canon, canon.to_string_lossy().into_owned(), None, 0);
            node.file_count = 1;
            node.allocated_bytes = meta.blocks().saturating_mul(512);
            node.logical_bytes = meta.len();
            let cat = categorize_file(&node.name, PathCtx::None, false, false);
            node.categories[cat] = node.allocated_bytes;
            ctx.nodes.push(node);
        }
    }
    // Cancellation observed inside a root walk (including the last root of
    // a multi-root scope) must always surface as a cancelled scan; otherwise a
    // partial traversal would be reported as complete.
    if !cancelled && (ctx.cancelled || cancel()) {
        cancelled = true;
    }
    let root_node = ctx
        .nodes
        .first()
        .cloned()
        .unwrap_or_else(|| new_node(Path::new(""), "empty".to_string(), None, 0));
    let duration_ms = started.elapsed().as_millis() as i64;
    let state = if cancelled { "cancelled" } else { "completed" };
    let total_errors = ctx.errors.permission_denied + ctx.errors.not_found + ctx.errors.other;
    (progress)(DiskProgress {
        entries: ctx.entries,
        dirs: root_node.dir_count,
        bytes: root_node.allocated_bytes,
        errors: total_errors,
        elapsed_ms: duration_ms,
    });
    let permission_denied = ctx.errors.permission_denied;
    let skipped_special = ctx.skipped_special_paths;
    let tree_truncated = ctx.tree_truncated;
    let tree_nodes_omitted = ctx.tree_nodes_omitted;
    let tree_nodes_materialized = ctx.nodes.len() as u64;
    let permission_groups: Vec<crate::snapshot::PermissionDeniedGroup> = ctx
        .denied
        .iter()
        .map(
            |(category, (count, samples))| crate::snapshot::PermissionDeniedGroup {
                category: category.clone(),
                count: *count,
                samples: samples.clone(),
            },
        )
        .collect();
    let counters = ScanCounters {
        directories_enumerated: ctx.dirs_enumerated,
        files_enumerated: ctx.files_visited,
        metadata_lookups: ctx.metadata_lookups,
        cache_misses: 1,
        elapsed_ms: duration_ms,
        ..Default::default()
    };
    let excluded_items = ctx.excluded_items;
    let skipped_system_metadata = ctx.skipped_system_metadata;
    let cloud_placeholders = ctx.cloud_placeholders;
    let dirs_enumerated = ctx.dirs_enumerated;
    let files_visited = ctx.files_visited;
    let total_allocated = root_node.allocated_bytes;
    let total_logical = root_node.logical_bytes;
    let mut snap_out = if let Some(mut b) = ctx.snap.take() {
        b.files_visited = files_visited;
        b.cloud_placeholders = cloud_placeholders;
        b.skipped_special_paths = skipped_special;
        b.skipped_system_metadata = skipped_system_metadata;
        b.excluded_items = excluded_items;
        b.denied = ctx.denied.clone();
        b.denied_samples = ctx.denied_samples.clone();
        Some({
            // finish consumes a clone-free owned builder: mutate fields then
            // take ownership by moving out via std::mem::replace.
            let _ = &mut b;
            b.finish(
                snapshot_id.clone(),
                opts.snapshot.as_ref().map(|s| s.generation).unwrap_or(0),
                started_ms,
                duration_ms,
                state,
                root_names.clone(),
                dirs_enumerated,
                files_visited,
                total_allocated,
                total_logical,
                permission_denied,
            )
        })
    } else {
        None
    };
    let unknown = if opts.scope_kind == "entireMac" {
        let used = volume_info(Path::new("/System/Volumes/Data"))
            .or_else(|| volume_info(Path::new("/")))
            .map(|v| v.used_bytes)
            .unwrap_or(0);
        Some(used.saturating_sub(total_allocated))
    } else {
        None
    };
    let snapshot_truncated = snap_out
        .as_ref()
        .map(|s| s.meta.snapshot_record_truncated)
        .unwrap_or(false);
    let partial_reason = if cancelled {
        Some("scan_cancelled".to_string())
    } else if permission_denied > 0 {
        Some("permission_partial".to_string())
    } else if total_errors > 0 {
        Some("io_errors_partial".to_string())
    } else if skipped_special > 0 {
        Some("special_path_skipped".to_string())
    } else {
        None
    };
    let complete = state == "completed" && partial_reason.is_none();
    let coverage = ScanCoverage {
        scope_kind: opts.scope_kind.clone(),
        scope_label_key: opts.scope_label_key.clone(),
        scope_fingerprint: opts.scope_fingerprint.clone(),
        roots_scanned: root_names.clone(),
        roots_display: if opts.roots_display.is_empty() {
            root_names.clone()
        } else {
            opts.roots_display.clone()
        },
        volume_ids: opts.volume_ids.clone(),
        volumes_discovered: opts.volumes_discovered,
        volumes_scanned: opts.volume_ids.len() as u32,
        skipped_volumes: opts.skipped_volumes.clone(),
        exclusions: opts
            .exclusions
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        directories_checked: dirs_enumerated,
        files_checked: files_visited,
        total_allocated_bytes: total_allocated,
        total_logical_bytes: total_logical,
        skipped_items: excluded_items
            + skipped_system_metadata
            + skipped_special
            + permission_denied,
        permission_denied_dirs: permission_denied,
        system_protected_skips: skipped_system_metadata,
        user_excluded_items: excluded_items,
        cloud_placeholders,
        special_path_skips: skipped_special,
        unknown_unattributed_bytes: unknown,
        complete,
        partial_reason: partial_reason.clone(),
        permission_groups,
        snapshot_id: if opts.snapshot.is_some() {
            Some(snapshot_id.clone())
        } else {
            None
        },
        snapshot_min_recorded_bytes: opts
            .snapshot
            .as_ref()
            .map(|s| s.min_record_bytes)
            .unwrap_or(0),
        recorded_files: snap_out
            .as_ref()
            .map(|s| s.meta.recorded_files)
            .unwrap_or(0),
        recorded_allocated_bytes: snap_out
            .as_ref()
            .map(|s| s.meta.recorded_allocated_bytes)
            .unwrap_or(0),
        recorded_logical_bytes: snap_out
            .as_ref()
            .map(|s| s.meta.recorded_logical_bytes)
            .unwrap_or(0),
        totals_basis: "full_scan".to_string(),
        tree_truncated,
        tree_nodes_materialized,
        tree_nodes_omitted,
        snapshot_truncated,
        counters: counters.clone(),
    };
    if let Some(s) = snap_out.as_mut() {
        let snap_reason = s.meta.partial_reason.clone();
        s.meta.complete = complete && !snapshot_truncated;
        s.meta.partial_reason = partial_reason.clone().or(snap_reason);
    }
    let root_display = if multi {
        opts.root_label
            .clone()
            .unwrap_or_else(|| opts.roots_display.join(" · "))
    } else {
        valid[0].0.to_string_lossy().into_owned()
    };
    let mut disk_errors = ctx.errors;
    disk_errors.truncated = snapshot_truncated;
    let disk = DiskScanSnapshot {
        scan_id: snapshot_id,
        root: root_display,
        root_id: 0,
        nodes: ctx.nodes,
        scanned_at_ms: started_ms,
        duration_ms,
        state: state.to_string(),
        cancelled,
        errors: disk_errors,
        total_logical_bytes: root_node.logical_bytes,
        total_allocated_bytes: root_node.allocated_bytes,
        total_files: root_node.file_count,
        total_dirs: root_node.dir_count,
        total_symlinks: root_node.symlink_count,
        inaccessible_dirs: root_node.inaccessible_count,
        clone_uncertain: fs_type.eq_ignore_ascii_case("apfs"),
        fs_type,
        read_only_volume: read_only,
        local_volume: !network,
        network_volume: network,
        refreshed_at_ms: None,
        version: 1,
        coverage,
    };
    DiskScanOutput {
        disk,
        scan_snapshot: snap_out,
        counters,
    }
}

// ---------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------

fn node_categories(node: &DiskNode) -> Vec<DiskCategoryBytes> {
    CATEGORY_KEYS
        .iter()
        .enumerate()
        .map(|(i, key)| DiskCategoryBytes {
            key: (*key).to_string(),
            allocated_bytes: node.categories[i],
        })
        .filter(|c| c.allocated_bytes > 0)
        .collect()
}

pub fn disk_node_view(snapshot: &DiskScanSnapshot, node_id: usize) -> Option<DiskNodeView> {
    let node = snapshot.nodes.get(node_id)?;
    if node.removed {
        return None;
    }
    let mut crumbs = Vec::new();
    let mut cur = Some(node_id);
    let mut guard = 0;
    while let Some(id) = cur {
        guard += 1;
        if guard > 4096 {
            break;
        }
        let n = snapshot.nodes.get(id)?;
        crumbs.push(DiskCrumb {
            id: n.id,
            name: n.name.clone(),
            path: n.path.clone(),
        });
        cur = n.parent;
    }
    crumbs.reverse();
    Some(DiskNodeView {
        id: node.id,
        path: node.path.clone(),
        name: node.name.clone(),
        parent: node.parent,
        depth: node.depth,
        allocated_bytes: node.allocated_bytes,
        logical_bytes: node.logical_bytes,
        hardlinked_bytes: node.hardlinked_bytes,
        file_count: node.file_count,
        dir_count: node.dir_count,
        symlink_count: node.symlink_count,
        inaccessible_count: node.inaccessible_count,
        package: node.package,
        mount_point: node.mount_point,
        child_count: node.children.len(),
        categories: node_categories(node),
        crumbs,
        is_root: node.parent.is_none(),
    })
}

pub fn disk_children(
    snapshot: &DiskScanSnapshot,
    node_id: usize,
    offset: usize,
    limit: usize,
    sort: &str,
) -> Option<DiskChildrenView> {
    let node = snapshot.nodes.get(node_id)?;
    if node.removed {
        return None;
    }
    let node_view = disk_node_view(snapshot, node_id)?;
    let parent_alloc = node.allocated_bytes.max(1);
    let mut kids: Vec<&DiskNode> = node
        .children
        .iter()
        .filter_map(|id| snapshot.nodes.get(*id))
        .filter(|n| !n.removed)
        .collect();
    match sort {
        "name" => kids.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        }),
        "logical" => kids.sort_by(|a, b| {
            b.logical_bytes
                .cmp(&a.logical_bytes)
                .then_with(|| a.name.cmp(&b.name))
        }),
        _ => kids.sort_by(|a, b| {
            b.allocated_bytes
                .cmp(&a.allocated_bytes)
                .then_with(|| a.name.cmp(&b.name))
        }),
    }
    let total = kids.len();
    let limit = limit.clamp(1, 500);
    let children: Vec<DiskChildView> = kids
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|c| DiskChildView {
            id: c.id,
            name: c.name.clone(),
            path: c.path.clone(),
            kind: if c.mount_point {
                "mount_point".to_string()
            } else if c.package {
                "package".to_string()
            } else {
                "dir".to_string()
            },
            allocated_bytes: c.allocated_bytes,
            logical_bytes: c.logical_bytes,
            file_count: c.file_count,
            dir_count: c.dir_count,
            share: c.allocated_bytes as f64 / parent_alloc as f64,
            package: c.package,
            mount_point: c.mount_point,
            inaccessible_count: c.inaccessible_count,
        })
        .collect();
    Some(DiskChildrenView {
        node: node_view,
        children,
        total,
        offset,
        limit,
        sort: sort.to_string(),
    })
}

// ---------------------------------------------------------------------------
// Subtree refresh
// ---------------------------------------------------------------------------

fn collect_descendants(snapshot: &DiskScanSnapshot, id: usize, out: &mut Vec<usize>) {
    if let Some(n) = snapshot.nodes.get(id) {
        for c in &n.children {
            collect_descendants(snapshot, *c, out);
            out.push(*c);
        }
    }
}

fn apply_delta(ancestors: &mut [DiskNode], old: &DiskNode, new: &DiskNode) {
    for a in ancestors.iter_mut() {
        a.allocated_bytes = a
            .allocated_bytes
            .saturating_sub(old.allocated_bytes)
            .saturating_add(new.allocated_bytes);
        a.logical_bytes = a
            .logical_bytes
            .saturating_sub(old.logical_bytes)
            .saturating_add(new.logical_bytes);
        a.hardlinked_bytes = a
            .hardlinked_bytes
            .saturating_sub(old.hardlinked_bytes)
            .saturating_add(new.hardlinked_bytes);
        a.file_count = a
            .file_count
            .saturating_sub(old.file_count)
            .saturating_add(new.file_count);
        // dir_count in a node = sum(child.dir_count + 1); replacing one direct
        // child whose descendant count changed: new.dir_count - old.dir_count.
        a.dir_count = a
            .dir_count
            .saturating_sub(old.dir_count + 1)
            .saturating_add(new.dir_count + 1);
        a.symlink_count = a
            .symlink_count
            .saturating_sub(old.symlink_count)
            .saturating_add(new.symlink_count);
        a.inaccessible_count = a
            .inaccessible_count
            .saturating_sub(old.inaccessible_count)
            .saturating_add(new.inaccessible_count);
        for i in 0..CATEGORY_COUNT {
            a.categories[i] = a.categories[i]
                .saturating_sub(old.categories[i])
                .saturating_add(new.categories[i]);
        }
    }
}

/// Scan a fresh subtree rooted at `path` for refresh. Does not mutate or
/// clone the previous snapshot; memory is bounded by the refreshed subtree.
pub fn scan_refresh_subtree(
    path: &Path,
    exclusions: &[PathBuf],
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DiskProgress),
) -> DiskScanSnapshot {
    let opts = DiskScanOptions {
        exclusions: exclusions.to_vec(),
        ..Default::default()
    };
    scan_disk_scope(&[path.to_path_buf()], &opts, cancel, progress).disk
}

/// Splice a freshly scanned subtree (`scan_refresh_subtree`) into `snapshot`
/// in place. Ancestor totals are adjusted by the measured delta, the old
/// subtree is unlinked, fresh nodes are adopted and removed slots are
/// compacted so repeated refreshes do not grow memory. No full-tree clone is
/// allocated. `fresh` must not be cancelled; cancellation leaves the previous
/// snapshot unchanged.
pub fn splice_refreshed_subtree(
    snapshot: &mut DiskScanSnapshot,
    node_id: usize,
    fresh: DiskScanSnapshot,
) -> Result<usize, String> {
    let Some(target) = snapshot.nodes.get(node_id).cloned() else {
        return Err("节点不存在".to_string());
    };
    if target.removed {
        return Err("节点已失效".to_string());
    }
    if target.mount_point {
        return Err("挂载点不单独刷新".to_string());
    }
    if fresh.cancelled {
        return Err("已取消".to_string());
    }
    if fresh.state != "completed" || fresh.nodes.is_empty() {
        return Err("重新扫描失败".to_string());
    }
    if fresh.root_id >= fresh.nodes.len() {
        return Err("重新扫描失败".to_string());
    }
    let old_root = target;
    let refreshed_was_root = node_id == snapshot.root_id;
    let DiskScanSnapshot {
        nodes: fresh_nodes,
        root_id: fresh_root_id,
        coverage: fresh_cov,
        ..
    } = fresh;
    let mut new_root_id;
    if refreshed_was_root {
        // Refreshing the root replaces the whole navigation tree directly with
        // the freshly scanned nodes (fresh is already owned): no second node
        // array and no O(N) compaction pass.
        let mut fresh_nodes = fresh_nodes;
        fresh_nodes[fresh_root_id].id = fresh_root_id;
        fresh_nodes[fresh_root_id].path = old_root.path.clone();
        fresh_nodes[fresh_root_id].name = old_root.name.clone();
        fresh_nodes[fresh_root_id].depth = old_root.depth;
        fresh_nodes[fresh_root_id].parent = old_root.parent;
        fresh_nodes[fresh_root_id].removed = false;
        new_root_id = fresh_root_id;
        snapshot.nodes = fresh_nodes;
        snapshot.root_id = new_root_id;
    } else {
        let offset = snapshot.nodes.len();
        new_root_id = offset;
        let mut old_ids: Vec<usize> = Vec::new();
        collect_descendants(snapshot, node_id, &mut old_ids);
        old_ids.push(node_id);
        // Splice ancestors' children: replace node_id in parent's children
        // with the new root id.
        if let Some(parent_id) = old_root.parent {
            if let Some(parent) = snapshot.nodes.get_mut(parent_id) {
                if let Some(slot) = parent.children.iter_mut().find(|c| **c == node_id) {
                    *slot = new_root_id;
                }
            }
        }
        // Build ancestors list (parent chain, excluding replaced node).
        let mut ancestor_ids = Vec::new();
        let mut cur = old_root.parent;
        while let Some(id) = cur {
            ancestor_ids.push(id);
            cur = snapshot.nodes.get(id).and_then(|n| n.parent);
        }
        let mut ancestors_mut: Vec<DiskNode> = ancestor_ids
            .iter()
            .filter_map(|id| snapshot.nodes.get(*id).cloned())
            .collect();
        let mut new_root_node = fresh_nodes[fresh_root_id].clone();
        new_root_node.id = new_root_id;
        new_root_node.parent = old_root.parent;
        new_root_node.depth = old_root.depth;
        new_root_node.path = old_root.path.clone();
        new_root_node.name = old_root.name.clone();
        apply_delta(&mut ancestors_mut, &old_root, &new_root_node);
        for (aid, updated) in ancestor_ids.iter().zip(ancestors_mut) {
            if let Some(a) = snapshot.nodes.get_mut(*aid) {
                *a = updated;
            }
        }
        // Mark old subtree removed (tombstones filtered by views); the tree is
        // compacted only when tombstones grow beyond a bounded budget.
        for id in &old_ids {
            if let Some(n) = snapshot.nodes.get_mut(*id) {
                n.removed = true;
                n.children.clear();
                n.parent = None;
            }
        }
        // Append fresh nodes with remapped ids/parents/children.
        for (i, n) in fresh_nodes.iter().enumerate() {
            let mut nn = n.clone();
            nn.id = offset + i;
            if i == fresh_root_id {
                nn.parent = old_root.parent;
                nn.path = old_root.path.clone();
                nn.name = old_root.name.clone();
                nn.depth = old_root.depth;
            } else {
                nn.parent = n.parent.map(|p| offset + p);
                nn.depth = old_root.depth + n.depth;
            }
            nn.children = n.children.iter().map(|c| offset + c).collect();
            nn.removed = false;
            snapshot.nodes.push(nn);
        }
        let live_before = snapshot.coverage.tree_nodes_materialized as usize;
        let live_after = live_before
            .saturating_sub(old_ids.len())
            .saturating_add(fresh_nodes.len());
        let tomb_after = snapshot.nodes.len().saturating_sub(live_after);
        // Adaptive compaction: small trees / high tombstone ratios keep the
        // node array bounded, while a small refresh in a very large tree does
        // not rewrite the whole node array.
        let need_compact = snapshot.nodes.len() <= 4096
            || tomb_after > 50_000
            || tomb_after.saturating_mul(4) > live_after.max(1);
        if need_compact {
            let mut map = vec![usize::MAX; snapshot.nodes.len()];
            let mut next = 0usize;
            for (i, n) in snapshot.nodes.iter().enumerate() {
                if !n.removed {
                    map[i] = next;
                    next += 1;
                }
            }
            let mut live_nodes = Vec::with_capacity(next);
            for n in snapshot.nodes.drain(..) {
                if n.removed {
                    continue;
                }
                let mut n = n;
                let old_id = n.id;
                n.id = map.get(old_id).copied().unwrap_or(usize::MAX);
                n.parent = n
                    .parent
                    .and_then(|p| map.get(p).copied())
                    .filter(|x| *x != usize::MAX);
                n.children = n
                    .children
                    .iter()
                    .filter_map(|c| map.get(*c).copied())
                    .filter(|x| *x != usize::MAX)
                    .collect();
                live_nodes.push(n);
            }
            snapshot.nodes = live_nodes;
            new_root_id = map[new_root_id];
            snapshot.coverage.tree_nodes_materialized = snapshot.nodes.len() as u64;
        } else {
            snapshot.coverage.tree_nodes_materialized = live_after as u64;
        }
    }
    if let Some(updated_root) = snapshot.nodes.get(new_root_id).cloned() {
        snapshot.total_allocated_bytes = snapshot
            .total_allocated_bytes
            .saturating_sub(old_root.allocated_bytes)
            .saturating_add(updated_root.allocated_bytes);
        snapshot.total_logical_bytes = snapshot
            .total_logical_bytes
            .saturating_sub(old_root.logical_bytes)
            .saturating_add(updated_root.logical_bytes);
        snapshot.total_files = snapshot
            .total_files
            .saturating_sub(old_root.file_count)
            .saturating_add(updated_root.file_count);
        snapshot.total_symlinks = snapshot
            .total_symlinks
            .saturating_sub(old_root.symlink_count)
            .saturating_add(updated_root.symlink_count);
        snapshot.inaccessible_dirs = snapshot
            .inaccessible_dirs
            .saturating_sub(old_root.inaccessible_count)
            .saturating_add(updated_root.inaccessible_count);
        if refreshed_was_root {
            snapshot.total_dirs = updated_root.dir_count;
        } else {
            snapshot.total_dirs = snapshot
                .total_dirs
                .saturating_sub(old_root.dir_count)
                .saturating_add(updated_root.dir_count);
        }
    }
    if refreshed_was_root {
        snapshot.coverage.tree_nodes_materialized = snapshot.nodes.len() as u64;
    }
    // Coverage honesty after a partial refresh: exact discounted totals are
    // updated, baseline traversal counts stay on the baseline basis and are
    // disclosed via `totals_basis`. New partial coverage is merged, never
    // hidden.
    snapshot.coverage.total_allocated_bytes = snapshot.total_allocated_bytes;
    snapshot.coverage.total_logical_bytes = snapshot.total_logical_bytes;
    snapshot.coverage.totals_basis = "baseline_after_incremental_refresh".to_string();
    if refreshed_was_root {
        snapshot.coverage.tree_truncated = fresh_cov.tree_truncated;
        snapshot.coverage.tree_nodes_omitted = fresh_cov.tree_nodes_omitted;
    } else {
        snapshot.coverage.tree_truncated |= fresh_cov.tree_truncated;
        snapshot.coverage.tree_nodes_omitted = snapshot
            .coverage
            .tree_nodes_omitted
            .saturating_add(fresh_cov.tree_nodes_omitted);
    }
    if !fresh_cov.complete {
        snapshot.coverage.complete = false;
        if snapshot.coverage.partial_reason.is_none() {
            snapshot.coverage.partial_reason = fresh_cov.partial_reason.clone();
        }
        snapshot.coverage.permission_denied_dirs += fresh_cov.permission_denied_dirs;
        snapshot.coverage.skipped_items += fresh_cov.skipped_items;
        snapshot.coverage.special_path_skips += fresh_cov.special_path_skips;
        snapshot
            .coverage
            .permission_groups
            .extend(fresh_cov.permission_groups.iter().cloned());
    }
    snapshot.refreshed_at_ms = Some(crate::util::now_ms());
    snapshot.version += 1;
    Ok(new_root_id)
}

/// Re-scan the subtree rooted at `node_id` and splice the fresh result into
/// the snapshot. On cancellation the snapshot is left unchanged. Ancestor
/// totals are adjusted by the measured delta.
pub fn refresh_disk_subtree(
    snapshot: &mut DiskScanSnapshot,
    node_id: usize,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DiskProgress),
) -> Result<usize, String> {
    refresh_disk_subtree_with_exclusions(snapshot, node_id, &[], cancel, progress)
}

/// Same as `refresh_disk_subtree` but honors the active scope exclusions
/// (refresh must not resurrect directories the user excluded). Scans the
/// fresh subtree first without cloning the old snapshot.
pub fn refresh_disk_subtree_with_exclusions(
    snapshot: &mut DiskScanSnapshot,
    node_id: usize,
    exclusions: &[PathBuf],
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(DiskProgress),
) -> Result<usize, String> {
    let Some(target) = snapshot.nodes.get(node_id) else {
        return Err("节点不存在".to_string());
    };
    if target.removed {
        return Err("节点已失效".to_string());
    }
    if target.mount_point {
        return Err("挂载点不单独刷新".to_string());
    }
    let target_path = PathBuf::from(&target.path);
    let fresh = scan_refresh_subtree(&target_path, exclusions, cancel, progress);
    splice_refreshed_subtree(snapshot, node_id, fresh)
}

/// Convenience: overview volume data for `path` plus known volumes.
pub fn disk_overview(path: &Path, home: &Path) -> DiskOverview {
    DiskOverview {
        volume: volume_info(path),
        volumes: disk_volumes(),
        home_volume: volume_info(home),
        snapshot_meta: None,
    }
}

/// Unused helper kept public for tests: total bytes in a category.
pub fn node_category_total(node: &DiskNode, key: &str) -> u64 {
    CATEGORY_KEYS
        .iter()
        .position(|k| *k == key)
        .map(|i| node.categories[i])
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_and_category_names() {
        assert!(is_package_name("Foo.app"));
        assert!(is_package_name("Photos.photoslibrary"));
        assert!(!is_package_name("foo.txt"));
        assert_eq!(
            categorize_file("movie.mp4", PathCtx::None, false, false),
            CAT_VIDEO
        );
        assert_eq!(
            categorize_file("song.flac", PathCtx::None, false, false),
            CAT_AUDIO
        );
        assert_eq!(
            categorize_file("lib.rs", PathCtx::None, true, false),
            CAT_DEV
        );
        assert_eq!(
            categorize_file("x.bin", PathCtx::Cache, false, false),
            CAT_CACHES
        );
        assert_eq!(
            categorize_file("x.log", PathCtx::None, false, false),
            CAT_LOGS
        );
        assert_eq!(
            categorize_file("Foo.app", PathCtx::None, false, true),
            CAT_APPS
        );
    }
}
