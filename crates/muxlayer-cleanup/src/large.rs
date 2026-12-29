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

const PACKAGE_DIR_EXT: &[&str] = &[
    "app",
    "appex",
    "framework",
    "bundle",
    "plugin",
    "kext",
    "xcodeproj",
    "xcworkspace",
    "photoslibrary",
    "imovielibrary",
    "tvlibrary",
    "rtfd",
    "logicx",
    "vmwarevm",
    "pvm",
    "utm",
    "sparsebundle",
    "backupbundle",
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
    name.rsplit_once('.')
        .map(|(_, e)| PACKAGE_DIR_EXT.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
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
    let mut seen = std::collections::HashSet::new();
    protected_reasons.retain(|r| seen.insert(r.clone()));
    FileClass {
        protected: !protected_reasons.is_empty(),
        protected_reasons,
        warning_tags,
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
    let started = std::time::Instant::now();
    let started_ms = now_ms();
    let mut errors = LargeErrorCounts::default();
    let mut warnings: Vec<String> = Vec::new();
    let mut invalid_roots: Vec<String> = Vec::new();
    let mut roots: Vec<PathBuf> = Vec::new();
    for r in &opts.roots {
        match validate_root(Path::new(r)) {
            Ok(p) => {
                if !roots.contains(&p) {
                    roots.push(p);
                }
            }
            Err(msg) => {
                invalid_roots.push(format!("{r}: {msg}"));
            }
        }
    }
    let mut files: Vec<LargeFile> = Vec::new();
    let mut scanned_files = 0u64;
    let mut total_found = 0u32;
    let mut truncated = false;
    let mut cancelled = false;
    let mut root_devs: Vec<u64> = Vec::new();
    for r in &roots {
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
                Ok(rd) => rd,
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
            let mut has_git = false;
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
                let ft = meta.file_type();
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    if meta.dev() != root_dev {
                        errors.skipped_mounts += 1;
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
                if policy.is_excluded(&path) {
                    continue;
                }
                let class = classify_large(&path, &name, home, has_git, policy);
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
                    selectable: !class.protected,
                    protected: class.protected,
                    protected_reasons: class.protected_reasons,
                    warning_tags: class.warning_tags,
                    dev: meta.dev(),
                    ino: meta.ino(),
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
    &[100 * 1024 * 1024, 500 * 1024 * 1024, 1024 * 1024 * 1024]
}
