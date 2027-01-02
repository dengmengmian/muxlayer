//! R5-B — large-file discovery and protection metadata.
//!
//! Large files are **not** garbage: nothing is auto-selected. Scanning reads
//! metadata only (never file contents), does not follow symlinks, does not
//! cross filesystems, skips build/package/internal directories, and marks
//! risky categories (databases, VM disks, cloud placeholders, application
//! data, user-protected paths) as non-selectable. User documents/dev-repo
//! files are selectable but carry prominent warning tags.

use crate::fsmeta::MetaExt;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::platform::meta_mtime_ms;
use crate::protection::ProtectionPolicy;
use crate::snapshot::{
    ScanCounters, ScanCoverage, ScanSnapshot, DIR_HAS_GIT, DIR_LARGE_SKIP, FILE_DATALESS,
};
use crate::util::{fnv1a_hex, now_ms};

pub const MAX_LARGE_CANDIDATES: usize = 50_000;
pub const MAX_LARGE_LIMIT: usize = 5_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeScanOptions {
    pub roots: Vec<String>,
    pub min_size_bytes: u64,
    pub max_size_bytes: Option<u64>,
    pub limit: usize,
    pub include_protected: bool,
}

impl Default for LargeScanOptions {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            min_size_bytes: 500 * 1024 * 1024,
            max_size_bytes: None,
            limit: 2000,
            include_protected: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeFile {
    pub id: String,
    pub path: String,
    pub name: String,
    pub dir: String,
    pub root: String,
    pub size_bytes: u64,
    pub logical_bytes: u64,
    pub mtime_ms: i64,
    pub file_type: String,
    pub extension: String,
    pub protected: bool,
    pub protected_reasons: Vec<String>,
    pub warning_tags: Vec<String>,
    pub selectable: bool,
    pub dev: u64,
    pub ino: u64,
    #[serde(default)]
    pub ino_hi: u64,
    pub nlink: u64,
    pub blocks: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeProgress {
    pub scanned_files: u64,
    pub matched: u64,
    pub elapsed_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeErrorCounts {
    pub permission_denied: u64,
    pub not_found: u64,
    pub other: u64,
    pub skipped_mounts: u64,
    pub skipped_dirs: u64,
    #[serde(default)]
    pub skipped_special_paths: u64,
    #[serde(default)]
    pub skipped_cloud_placeholders: u64,
    #[serde(default)]
    pub hardlink_aliases: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeScanResult {
    pub scan_id: String,
    pub scanned_at_ms: i64,
    pub duration_ms: i64,
    pub roots: Vec<String>,
    pub min_size_bytes: u64,
    /// completed | cancelled | failed
    pub state: String,
    pub cancelled: bool,
    pub files: Vec<LargeFile>,
    pub total_found: u32,
    pub truncated: bool,
    pub scanned_files: u64,
    pub errors: LargeErrorCounts,
    pub warnings: Vec<String>,
    pub invalid_roots: Vec<String>,
    #[serde(default)]
    pub coverage: Option<ScanCoverage>,
    #[serde(default)]
    pub counters: ScanCounters,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeQuery {
    #[serde(default)]
    pub min_size_bytes: Option<u64>,
    #[serde(default)]
    pub max_size_bytes: Option<u64>,
    #[serde(default)]
    pub modified_after_ms: Option<i64>,
    #[serde(default)]
    pub modified_before_ms: Option<i64>,
    #[serde(default)]
    pub type_filter: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    /// size_desc (default) | size_asc | mtime_desc | mtime_asc | name
    #[serde(default)]
    pub sort: Option<String>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeQueryResult {
    pub items: Vec<LargeFile>,
    pub total: usize,
    pub offset: usize,
    pub limit: usize,
    pub sort: String,
    pub selectable_total_bytes: u64,
    pub all_total_bytes: u64,
}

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
const VIDEO_EXT: &[&str] = &[
    "mp4", "mov", "mkv", "avi", "webm", "m4v", "wmv", "flv", "mpg", "mpeg",
];
const IMAGE_EXT: &[&str] = &[
    "jpg", "jpeg", "png", "heic", "heif", "gif", "tiff", "tif", "bmp", "webp", "raw", "cr2", "nef",
    "arw", "psd",
];
const AUDIO_EXT: &[&str] = &[
    "mp3", "aac", "m4a", "flac", "wav", "aiff", "aif", "ogg", "opus",
];
const ARCHIVE_EXT: &[&str] = &["zip", "tar", "gz", "bz2", "xz", "7z", "rar", "tgz", "zst"];
const INSTALLER_EXT: &[&str] = &["dmg", "pkg", "mpkg", "iso"];
const DOCUMENT_EXT: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "rtf", "pages", "numbers",
    "key", "csv", "epub",
];

fn ext_lower(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn type_key(ext: &str) -> &'static str {
    if VIDEO_EXT.contains(&ext) {
        "video"
    } else if IMAGE_EXT.contains(&ext) {
        "images"
    } else if AUDIO_EXT.contains(&ext) {
        "audio"
    } else if ARCHIVE_EXT.contains(&ext) {
        "archives"
    } else if INSTALLER_EXT.contains(&ext) {
        "installers"
    } else if DATABASE_EXT.contains(&ext) {
        "databases"
    } else if VM_EXT.contains(&ext) {
        "disk_images"
    } else if DOCUMENT_EXT.contains(&ext) {
        "documents"
    } else if matches!(
        ext,
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "go"
            | "py"
            | "rb"
            | "java"
            | "kt"
            | "swift"
            | "c"
            | "cc"
            | "cpp"
            | "h"
            | "hpp"
            | "json"
            | "lock"
            | "toml"
            | "yaml"
            | "yml"
    ) {
        "dev"
    } else {
        "other"
    }
}

fn is_package_dir_name(name: &str) -> bool {
    crate::snapshot::is_package_dir_name(name)
}

fn validate_root(root: &Path) -> Result<PathBuf, String> {
    if !root.is_absolute() {
        return Err("扫描目录必须是绝对路径".to_string());
    }
    let norm = crate::fs_safety::normalize_absolute(root)?;
    if norm == Path::new("/") {
        return Err("不能扫描整个磁盘根目录，请选择具体目录".to_string());
    }
    // Canonicalize before checking the banned-system prefixes so symlinked
    // aliases cannot point the scan into a system directory.
    let canon = fs::canonicalize(&norm).map_err(|e| format!("目录不存在或不可访问：{e}"))?;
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
            return Err(format!("系统目录不可作为大文件扫描范围：{banned}"));
        }
    }
    if canon.starts_with("/usr") && !canon.starts_with("/usr/local") {
        return Err("系统目录不可作为大文件扫描范围：/usr".to_string());
    }
    let meta = fs::symlink_metadata(&canon).map_err(|e| e.to_string())?;
    if !meta.is_dir() {
        return Err("扫描范围必须是目录".to_string());
    }
    Ok(canon)
}

struct FileClass {
    protected: bool,
    protected_reasons: Vec<String>,
    warning_tags: Vec<String>,
}

fn classify_large(
    path: &Path,
    name: &str,
    home: Option<&Path>,
    in_repo: bool,
    policy: &ProtectionPolicy,
    dataless: bool,
) -> FileClass {
    let mut protected_reasons: Vec<String> = Vec::new();
    let mut warning_tags: Vec<String> = Vec::new();
    let ext = ext_lower(name);
    let lower = name.to_ascii_lowercase();
    if let Some(reason) = policy.is_protected(path) {
        protected_reasons.push(format!("受保护：{reason}"));
    } else if let Some(reason) = policy.user_protection_reason(path) {
        protected_reasons.push(format!("用户保护：{reason}"));
    }
    if DATABASE_EXT.contains(&ext.as_str()) {
        protected_reasons.push("数据库文件".to_string());
    }
    if VM_EXT.contains(&ext.as_str()) || lower == "docker.raw" {
        protected_reasons.push("虚拟机/磁盘镜像".to_string());
    }
    if let Some(h) = home {
        let in_home_lib = path.starts_with(h.join("Library"));
        let in_cloud = path.starts_with(h.join("Library/Mobile Documents"))
            || path.starts_with(h.join("Library/CloudStorage"))
            || path.starts_with(h.join("Library/Group Containers"));
        if in_cloud {
            protected_reasons.push("云端占位/同步目录".to_string());
        } else if in_home_lib {
            protected_reasons.push("应用数据目录".to_string());
        }
        let in_user_dirs = [
            "Documents",
            "Desktop",
            "Downloads",
            "Pictures",
            "Music",
            "Movies",
        ]
        .iter()
        .any(|d| path.starts_with(h.join(d)));
        if in_user_dirs {
            warning_tags.push("user_document".to_string());
        }
    }
    if in_repo {
        warning_tags.push("dev_repo".to_string());
    }
    if INSTALLER_EXT.contains(&ext.as_str()) {
        warning_tags.push("installer".to_string());
    }
    if dataless {
        protected_reasons.push("云端占位文件（未下载）".to_string());
    }
    let mut seen = std::collections::HashSet::new();
    protected_reasons.retain(|r| seen.insert(r.clone()));
    FileClass {
        protected: !protected_reasons.is_empty(),
        protected_reasons,
        warning_tags,
    }
}

/// Build one large-file entry from index metadata using the exact same
/// classification/protection rules as `scan_large_from_snapshot`. Used by the
/// object-level incremental update path.
#[allow(clippy::too_many_arguments)]
pub fn large_file_from_object_metadata(
    path: &str,
    name: &str,
    logical_bytes: u64,
    allocated_bytes: u64,
    mtime_ms: i64,
    dev: u64,
    ino: u64,
    ino_hi: u64,
    nlink: u64,
    in_repo: bool,
    root: &str,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    dataless: bool,
) -> LargeFile {
    let p = Path::new(path);
    let class = classify_large(p, name, home, in_repo, policy, dataless);
    let dir = p
        .parent()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = ext_lower(name);
    let ftype = type_key(&ext);
    LargeFile {
        id: fnv1a_hex(&["large", path]),
        path: path.to_string(),
        name: name.to_string(),
        dir,
        root: root.to_string(),
        size_bytes: allocated_bytes,
        logical_bytes,
        mtime_ms,
        file_type: ftype.to_string(),
        extension: ext,
        selectable: !class.protected && !dataless,
        protected: class.protected || dataless,
        protected_reasons: class.protected_reasons,
        warning_tags: class.warning_tags,
        dev,
        ino,
        ino_hi,
        nlink,
        blocks: allocated_bytes / 512,
    }
}

/// Scan configured roots for large regular files (metadata only). Caller
/// passes a policy; user-excluded paths are skipped, user-protected paths are
/// listed as protected (non-selectable) so users understand why.
pub fn scan_large_files(
    opts: &LargeScanOptions,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(LargeProgress),
) -> LargeScanResult {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut invalid_roots: Vec<String> = Vec::new();
    for r in &opts.roots {
        match validate_root(Path::new(r)) {
            Ok(p) => {
                if !roots.contains(&p) {
                    roots.push(p);
                }
            }
            Err(msg) => invalid_roots.push(format!("{r}: {msg}")),
        }
    }
    scan_large_inner(opts, &roots, invalid_roots, home, policy, cancel, progress)
}

/// Scan resolved scope roots (already validated by `scope::resolve_scope`,
/// e.g. Entire Mac root `/`). No legacy root-prefix ban is applied; module
/// policy still protects system/database/VM/cloud content from selection.
pub fn scan_large_resolved_roots(
    roots: &[String],
    min_size_bytes: u64,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(LargeProgress),
) -> LargeScanResult {
    let opts = LargeScanOptions {
        roots: roots.to_vec(),
        min_size_bytes,
        max_size_bytes: None,
        limit: 2000,
        include_protected: true,
    };
    let parsed: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
    let mut invalid = Vec::new();
    for (raw, p) in roots.iter().zip(parsed.iter()) {
        if p.to_str().is_none() {
            invalid.push(format!("{raw}: non_utf8"));
        }
    }
    let valid: Vec<PathBuf> = parsed
        .into_iter()
        .filter(|p| p.to_str().is_some() && p.is_dir())
        .collect();
    scan_large_inner(&opts, &valid, invalid, home, policy, cancel, progress)
}

fn scan_large_inner(
    opts: &LargeScanOptions,
    roots: &[PathBuf],
    invalid_roots: Vec<String>,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(LargeProgress),
) -> LargeScanResult {
    let started = std::time::Instant::now();
    let started_ms = now_ms();
    let mut errors = LargeErrorCounts::default();
    let mut warnings: Vec<String> = Vec::new();
    let mut files: Vec<LargeFile> = Vec::new();
    let mut scanned_files = 0u64;
    let mut total_found = 0u32;
    let mut truncated = false;
    let mut cancelled = false;
    let mut dirs_enumerated = 0u64;
    let mut metadata_lookups = 0u64;
    let mut dedup_inodes: std::collections::HashSet<(u64, u64)> = std::collections::HashSet::new();
    let mut root_devs: Vec<u64> = Vec::new();
    for r in roots {
        if let Ok(m) = fs::symlink_metadata(r) {
            root_devs.push(m.dev());
        }
    }

    'roots: for (ri, root) in roots.iter().enumerate() {
        let root_dev = root_devs.get(ri).copied().unwrap_or(0);
        let root_str = root.to_string_lossy().into_owned();
        let mut stack: VecDeque<(PathBuf, bool)> = VecDeque::new();
        stack.push_back((root.clone(), false));
        while let Some((dir, in_repo)) = stack.pop_back() {
            if cancel() {
                cancelled = true;
                break 'roots;
            }
            let rd = match fs::read_dir(&dir) {
                Ok(rd) => {
                    dirs_enumerated += 1;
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
                    cancelled = true;
                    break;
                }
                let Ok(entry) = entry else {
                    errors.other += 1;
                    continue;
                };
                let p = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                metadata_lookups += 1;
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
            if cancelled {
                break 'roots;
            }
            let mut has_git = in_repo;
            if dir != *root {
                has_git = in_repo;
            }
            if !has_git {
                has_git = entries.iter().any(|(_, n, m)| n == ".git" && m.is_dir());
            }
            for (path, name, meta) in entries {
                if cancel() {
                    cancelled = true;
                    break 'roots;
                }
                if policy.is_excluded(&path) {
                    continue;
                }
                let ft = meta.file_type();
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    if meta.dev() != root_dev {
                        errors.skipped_mounts += 1;
                        continue;
                    }
                    if crate::scope::is_pseudo_scan_path(&path)
                        || crate::scope::is_system_metadata_dir(&name)
                    {
                        errors.skipped_mounts += 1;
                        continue;
                    }
                    if path.to_str().is_none() {
                        errors.skipped_special_paths += 1;
                        continue;
                    }
                    if name.starts_with('.') {
                        if name == ".git" {
                            errors.skipped_dirs += 1;
                        }
                        continue; // hidden directories are skipped by default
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
                        let lower_name = name.to_ascii_lowercase();
                        if path.starts_with(h.join("Library"))
                            && matches!(
                                lower_name.as_str(),
                                "caches"
                                    | "logs"
                                    | "mail"
                                    | "messages"
                                    | "containers"
                                    | "group containers"
                            )
                        {
                            errors.skipped_dirs += 1;
                            continue;
                        }
                    }
                    if let Some(h) = home {
                        if path == h.join("Library/Mobile Documents")
                            || path == h.join("Library/CloudStorage")
                        {
                            // Do not descend into cloud directories (no risk of
                            // triggering downloads; contents are protected anyway).
                            continue;
                        }
                    }
                    stack.push_back((path, has_git));
                    continue;
                }
                if !ft.is_file() {
                    continue;
                }
                scanned_files += 1;
                if scanned_files.is_multiple_of(1000) {
                    progress(LargeProgress {
                        scanned_files,
                        matched: files.len() as u64,
                        elapsed_ms: started.elapsed().as_millis() as i64,
                    });
                }
                let size = meta.len();
                if size < opts.min_size_bytes {
                    continue;
                }
                if let Some(max) = opts.max_size_bytes {
                    if size > max {
                        continue;
                    }
                }
                if path.to_str().is_none() {
                    errors.skipped_special_paths += 1;
                    continue;
                }
                let dataless = meta.is_dataless();
                if dataless {
                    errors.skipped_cloud_placeholders += 1;
                }
                if meta.nlink() > 1 && !dedup_inodes.insert((meta.dev(), meta.ino())) {
                    errors.hardlink_aliases += 1;
                    continue;
                }
                let class = classify_large(&path, &name, home, has_git, policy, dataless);
                if class.protected && !opts.include_protected {
                    continue;
                }
                total_found = total_found.saturating_add(1);
                if files.len() >= MAX_LARGE_CANDIDATES {
                    truncated = true;
                    continue;
                }
                let ext = ext_lower(&name);
                let ftype = type_key(&ext);
                let path_str = path.to_string_lossy().into_owned();
                let dir_str = path
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                files.push(LargeFile {
                    id: fnv1a_hex(&["large", &path_str]),
                    path: path_str,
                    name: name.clone(),
                    dir: dir_str,
                    root: root_str.clone(),
                    size_bytes: meta.blocks().saturating_mul(512),
                    logical_bytes: size,
                    mtime_ms: meta_mtime_ms(&meta),
                    file_type: ftype.to_string(),
                    extension: ext,
                    selectable: !class.protected && !dataless,
                    protected: class.protected || dataless,
                    protected_reasons: class.protected_reasons,
                    warning_tags: class.warning_tags,
                    dev: meta.dev(),
                    ino: meta.ino(),
                    ino_hi: 0,
                    nlink: meta.nlink(),
                    blocks: meta.blocks(),
                });
            }
        }
    }
    let duration_ms = started.elapsed().as_millis() as i64;
    files.sort_by(|a, b| {
        b.size_bytes
            .cmp(&a.size_bytes)
            .then_with(|| a.path.cmp(&b.path))
    });
    let state = if roots.is_empty() {
        "failed"
    } else if cancelled {
        "cancelled"
    } else {
        "completed"
    };
    if truncated {
        warnings.push("匹配文件数量超过上限，结果已截断；请提高最小大小或缩小范围".to_string());
    }
    progress(LargeProgress {
        scanned_files,
        matched: files.len() as u64,
        elapsed_ms: duration_ms,
    });
    let partial_reason = if state == "failed" {
        Some("invalid_roots".to_string())
    } else if cancelled {
        Some("scan_cancelled".to_string())
    } else if truncated {
        Some("candidate_limit_truncated".to_string())
    } else if errors.permission_denied > 0 {
        Some("permission_partial".to_string())
    } else if errors.not_found + errors.other > 0 {
        Some("io_errors_partial".to_string())
    } else if errors.skipped_special_paths > 0 {
        Some("special_path_skipped".to_string())
    } else {
        None
    };
    let counters = ScanCounters {
        directories_enumerated: dirs_enumerated,
        files_enumerated: scanned_files,
        metadata_lookups,
        cache_misses: 1,
        elapsed_ms: duration_ms,
        ..Default::default()
    };
    let root_displays: Vec<String> = roots
        .iter()
        .map(|r| r.to_string_lossy().into_owned())
        .collect();
    let coverage = ScanCoverage {
        scope_kind: "directories".to_string(),
        scope_label_key: "cleanup.scope.directories".to_string(),
        scope_fingerprint: String::new(),
        roots_scanned: root_displays.clone(),
        roots_display: root_displays,
        volume_ids: Vec::new(),
        volumes_discovered: 0,
        volumes_scanned: roots.len() as u32,
        skipped_volumes: Vec::new(),
        exclusions: Vec::new(),
        directories_checked: dirs_enumerated,
        files_checked: scanned_files,
        total_allocated_bytes: files.iter().map(|f| f.size_bytes).sum(),
        total_logical_bytes: files.iter().map(|f| f.logical_bytes).sum(),
        skipped_items: errors.skipped_dirs
            + errors.skipped_mounts
            + errors.skipped_special_paths
            + errors.permission_denied,
        permission_denied_dirs: errors.permission_denied,
        system_protected_skips: errors.skipped_mounts,
        user_excluded_items: 0,
        cloud_placeholders: errors.skipped_cloud_placeholders,
        special_path_skips: errors.skipped_special_paths,
        unknown_unattributed_bytes: None,
        complete: state == "completed" && partial_reason.is_none(),
        partial_reason,
        permission_groups: Vec::new(),
        snapshot_id: None,
        snapshot_min_recorded_bytes: 0,
        recorded_files: 0,
        recorded_allocated_bytes: 0,
        recorded_logical_bytes: 0,
        totals_basis: "full_scan".to_string(),
        tree_truncated: false,
        tree_nodes_materialized: 0,
        tree_nodes_omitted: 0,
        snapshot_truncated: false,
        counters: counters.clone(),
    };
    LargeScanResult {
        scan_id: fnv1a_hex(&[
            "largescan",
            &started_ms.to_string(),
            &roots
                .iter()
                .map(|r| r.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("|"),
        ]),
        scanned_at_ms: started_ms,
        duration_ms,
        roots: roots
            .iter()
            .map(|r| r.to_string_lossy().into_owned())
            .collect(),
        min_size_bytes: opts.min_size_bytes,
        state: state.to_string(),
        cancelled,
        files,
        total_found,
        truncated,
        scanned_files,
        errors,
        warnings,
        invalid_roots,
        coverage: Some(coverage),
        counters,
    }
}

/// Derive a large-file result directly from the shared disk snapshot. No
/// directory enumeration or metadata lookup is performed; module skip rules
/// (hidden dirs, build dirs, packages, home Library/cloud, exclusions,
/// protection, cloud placeholders, hardlink aliases) are applied from the
/// snapshot's recorded flags and identity.
pub fn scan_large_from_snapshot(
    snap: &ScanSnapshot,
    opts: &LargeScanOptions,
    home: Option<&Path>,
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
    progress: &dyn Fn(LargeProgress),
) -> LargeScanResult {
    let started = std::time::Instant::now();
    let started_ms = now_ms();
    let mut errors = LargeErrorCounts::default();
    let mut files: Vec<LargeFile> = Vec::new();
    let mut total_found = 0u32;
    let mut truncated = false;
    let mut cancelled = false;
    let mut dedup: std::collections::HashSet<(u64, u64, u64)> = std::collections::HashSet::new();
    let roots: Vec<String> = opts.roots.clone();
    let max_size = opts.max_size_bytes.unwrap_or(u64::MAX);
    // Group files by dir to avoid recomputing dir skip checks per file.
    let mut dir_ok: Vec<bool> = vec![false; snap.dirs.len()];
    let mut dir_git: Vec<bool> = vec![false; snap.dirs.len()];
    for (i, d) in snap.dirs.iter().enumerate() {
        dir_ok[i] = !d.removed && (d.flags & DIR_LARGE_SKIP == 0);
        dir_git[i] = d.flags & DIR_HAS_GIT != 0;
    }
    for sf in &snap.files {
        if cancel() {
            cancelled = true;
            break;
        }
        if !dir_ok.get(sf.dir as usize).copied().unwrap_or(false) {
            continue;
        }
        if sf.size < opts.min_size_bytes || sf.size > max_size {
            continue;
        }
        let Some(path) = snap.file_path(sf) else {
            continue;
        };
        if policy.is_excluded(&path) {
            continue;
        }
        let dataless = sf.flags & FILE_DATALESS != 0;
        if dataless {
            errors.skipped_cloud_placeholders += 1;
        }
        if sf.nlink > 1 && !dedup.insert((sf.dev, sf.ino_hi, sf.ino)) {
            errors.hardlink_aliases += 1;
            continue;
        }
        let in_repo = dir_git.get(sf.dir as usize).copied().unwrap_or(false);
        let class = classify_large(&path, &sf.name, home, in_repo, policy, dataless);
        if class.protected && !opts.include_protected {
            continue;
        }
        total_found = total_found.saturating_add(1);
        if files.len() >= MAX_LARGE_CANDIDATES {
            truncated = true;
            continue;
        }
        let path_str = path.to_string_lossy().into_owned();
        let dir_str = path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let root_index = snap
            .dirs
            .get(sf.dir as usize)
            .map(|d| d.root_index as usize)
            .unwrap_or(0);
        let root = roots
            .get(root_index)
            .cloned()
            .or_else(|| snap.meta.roots.get(root_index).cloned())
            .unwrap_or_default();
        let ext = ext_lower(&sf.name);
        let ftype = type_key(&ext);
        files.push(LargeFile {
            id: fnv1a_hex(&["large", &path_str]),
            path: path_str,
            name: sf.name.clone(),
            dir: dir_str,
            root,
            size_bytes: sf.allocated,
            logical_bytes: sf.size,
            mtime_ms: sf.mtime_ms,
            file_type: ftype.to_string(),
            extension: ext,
            selectable: !class.protected && !dataless,
            protected: class.protected || dataless,
            protected_reasons: class.protected_reasons,
            warning_tags: class.warning_tags,
            dev: sf.dev,
            ino: sf.ino,
            ino_hi: sf.ino_hi,
            nlink: sf.nlink as u64,
            blocks: sf.allocated / 512,
        });
    }
    files.sort_by(|a, b| {
        b.size_bytes
            .cmp(&a.size_bytes)
            .then_with(|| a.path.cmp(&b.path))
    });
    let duration_ms = started.elapsed().as_millis() as i64;
    let state = if cancelled { "cancelled" } else { "completed" };
    let mut warnings: Vec<String> = Vec::new();
    if truncated {
        warnings.push("匹配文件数量超过上限，结果已截断；请提高最小大小或缩小范围".to_string());
    }
    progress(LargeProgress {
        scanned_files: snap.meta.files_total,
        matched: files.len() as u64,
        elapsed_ms: duration_ms,
    });
    let counters = ScanCounters {
        directories_enumerated: 0,
        files_enumerated: 0,
        metadata_lookups: 0,
        cache_hits: 1,
        cache_misses: 0,
        snapshot_reused: true,
        snapshot_reuse_reason: Some("exact_snapshot_match".to_string()),
        elapsed_ms: duration_ms,
        ..Default::default()
    };
    let mut coverage = snap.coverage_from_meta();
    coverage.scope_kind = snap.meta.scope_kind.clone();
    coverage.scope_label_key = snap.meta.scope_label_key.clone();
    coverage.counters = counters.clone();
    coverage.snapshot_id = Some(snap.meta.snapshot_id.clone());
    coverage.snapshot_min_recorded_bytes = snap.meta.min_recorded_size_bytes;
    coverage.cloud_placeholders = snap.meta.cloud_placeholders;
    coverage.skipped_items = snap.meta.excluded_items
        + snap.meta.skipped_special_paths
        + snap.meta.skipped_system_metadata
        + snap.meta.permission_denied
        + errors.hardlink_aliases;
    coverage.partial_reason = if cancelled {
        Some("scan_cancelled".to_string())
    } else if truncated {
        Some("candidate_limit_truncated".to_string())
    } else {
        coverage.partial_reason.clone()
    };
    coverage.complete = state == "completed" && coverage.partial_reason.is_none();
    LargeScanResult {
        scan_id: fnv1a_hex(&["largescan", &snap.meta.snapshot_id, &started_ms.to_string()]),
        scanned_at_ms: started_ms,
        duration_ms,
        roots,
        min_size_bytes: opts.min_size_bytes,
        state: state.to_string(),
        cancelled,
        files,
        total_found,
        truncated,
        scanned_files: snap.meta.files_total,
        errors,
        warnings,
        invalid_roots: Vec::new(),
        coverage: Some(coverage),
        counters,
    }
}

/// Pure filter/sort/paginate over a scan result. Selection state lives in the
/// frontend keyed by file id; filtering never mutates protections.
pub fn query_large_files(result: &LargeScanResult, q: &LargeQuery) -> LargeQueryResult {
    let min = q.min_size_bytes.unwrap_or(0);
    let max = q.max_size_bytes.unwrap_or(u64::MAX);
    let query_lower = q
        .query
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let type_filter = q
        .type_filter
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "all");
    let mut items: Vec<LargeFile> = result
        .files
        .iter()
        .filter(|f| {
            let size = f.logical_bytes.max(f.size_bytes);
            if f.logical_bytes < min || f.logical_bytes > max {
                return false;
            }
            let _ = size;
            if let Some(after) = q.modified_after_ms {
                if f.mtime_ms < after {
                    return false;
                }
            }
            if let Some(before) = q.modified_before_ms {
                if f.mtime_ms > before {
                    return false;
                }
            }
            if let Some(t) = &type_filter {
                if &f.file_type != t {
                    return false;
                }
            }
            if let Some(ql) = &query_lower {
                if !f.path.to_ascii_lowercase().contains(ql) {
                    return false;
                }
            }
            true
        })
        .cloned()
        .collect();
    let sort = q.sort.clone().unwrap_or_else(|| "size_desc".to_string());
    match sort.as_str() {
        "size_asc" => items.sort_by(|a, b| {
            a.size_bytes
                .cmp(&b.size_bytes)
                .then_with(|| a.path.cmp(&b.path))
        }),
        "mtime_desc" => items.sort_by(|a, b| {
            b.mtime_ms
                .cmp(&a.mtime_ms)
                .then_with(|| a.path.cmp(&b.path))
        }),
        "mtime_asc" => items.sort_by(|a, b| {
            a.mtime_ms
                .cmp(&b.mtime_ms)
                .then_with(|| a.path.cmp(&b.path))
        }),
        "name" => items.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.path.cmp(&b.path))
        }),
        _ => items.sort_by(|a, b| {
            b.size_bytes
                .cmp(&a.size_bytes)
                .then_with(|| a.path.cmp(&b.path))
        }),
    }
    let total = items.len();
    let selectable_total_bytes: u64 = items
        .iter()
        .filter(|f| f.selectable)
        .map(|f| f.size_bytes)
        .sum();
    let all_total_bytes: u64 = items.iter().map(|f| f.size_bytes).sum();
    let offset = q.offset.unwrap_or(0).min(total);
    let limit = q.limit.unwrap_or(200).clamp(1, 1000);
    let page: Vec<LargeFile> = items.into_iter().skip(offset).take(limit).collect();
    LargeQueryResult {
        items: page,
        total,
        offset,
        limit,
        sort,
        selectable_total_bytes,
        all_total_bytes,
    }
}

/// Type keys exposed to the UI filter.
pub fn large_type_keys() -> &'static [&'static str] {
    &[
        "video",
        "images",
        "audio",
        "archives",
        "installers",
        "documents",
        "disk_images",
        "databases",
        "dev",
        "other",
    ]
}

/// Size presets (bytes) exposed to the UI.
pub fn large_size_presets() -> &'static [u64] {
    &[
        10 * 1024 * 1024,
        50 * 1024 * 1024,
        100 * 1024 * 1024,
        500 * 1024 * 1024,
        1024 * 1024 * 1024,
        5 * 1024 * 1024 * 1024,
        10 * 1024 * 1024 * 1024,
    ]
}
