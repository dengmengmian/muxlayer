//! Read-only inventory source contract shared by business modules.
//!
//! Runtime scans consume persisted index rows through an implementation of
//! [`InventorySource`] (see `muxlayer-index`); direct filesystem consumers
//! (unit tests, legacy single-module compatibility) use [`FsInventorySource`].
//! Business modules must never re-enumerate directories when a shared
//! inventory source is supplied.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::accounting::{stat_file, summarize_dir_cancellable_fast};
use crate::platform::{meta_blocks, meta_dev, meta_ino, meta_mtime_ms};
use crate::protection::ProtectionPolicy;
use crate::types::{InventoryVersion, ProjectKind, ScanIdentity};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    File,
    Dir,
    Symlink,
    Other,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Dir => "dir",
            Self::Symlink => "symlink",
            Self::Other => "other",
        }
    }
}

/// Metadata facts for one path, equivalent to `rules::inspect_path` /
/// `app::item_from_path` without touching the filesystem.
#[derive(Debug, Clone, Default)]
pub struct PathFacts {
    pub kind: String,
    pub accessible: bool,
    pub size_known: bool,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub mtime_ms: Option<i64>,
    pub identity: Option<ScanIdentity>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SourceEntry {
    pub path: PathBuf,
    pub name: String,
    pub kind: SourceKind,
    pub mtime_ms: Option<i64>,
    /// Full facts for files (dirs may be summarized lazily via `summary`).
    pub facts: PathFacts,
}

impl SourceEntry {
    pub fn is_symlink(&self) -> bool {
        self.kind == SourceKind::Symlink
    }
    pub fn is_dir(&self) -> bool {
        self.kind == SourceKind::Dir
    }
    pub fn is_file(&self) -> bool {
        self.kind == SourceKind::File
    }
}

#[derive(Debug, Clone)]
pub struct MarkerHit {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone)]
pub struct ProjectSizeRequest {
    pub root: PathBuf,
    pub kinds: Vec<ProjectKind>,
    pub build_prefixes: Vec<PathBuf>,
    pub nested_exclude: HashSet<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct ProjectSizeResult {
    pub total: u64,
    pub build: u64,
    pub source: u64,
    pub deps: u64,
    pub other: u64,
    pub activity_ms: Option<i64>,
    pub errors: Vec<(String, PathBuf, String)>,
}

impl ProjectSizeResult {
    pub fn finish(mut self) -> Self {
        self.total = self
            .build
            .saturating_add(self.source)
            .saturating_add(self.deps)
            .saturating_add(self.other);
        self
    }
}

pub fn classify_project_rel_path(
    rel: &Path,
    kinds: &[ProjectKind],
    build_prefixes: &[PathBuf],
) -> u8 {
    let first = rel
        .components()
        .next()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let is_build = build_prefixes
        .iter()
        .any(|p| rel_starts_with_prefix(rel, p))
        || build_dir_has_evidence(&first, kinds);
    let is_deps = DEPS_DIR_NAMES.contains(&first.as_str());
    if is_build {
        0
    } else if is_deps {
        1
    } else if first == ".git" {
        2
    } else {
        3
    }
}

const BUILD_DIR_NAMES: &[&str] = &[
    "target", "build", "dist", "out", ".next", ".nuxt", ".turbo", ".build", "deriveddata",
];

fn build_dir_has_evidence(first: &str, kinds: &[ProjectKind]) -> bool {
    if !BUILD_DIR_NAMES.contains(&first) {
        return false;
    }
    let has = |k: ProjectKind| kinds.contains(&k);
    match first {
        "target" => has(ProjectKind::Rust),
        "dist" | "out" | ".next" | ".nuxt" | ".turbo" => has(ProjectKind::Node),
        ".build" | "deriveddata" => has(ProjectKind::Swift),
        "build" => {
            has(ProjectKind::Node)
                || has(ProjectKind::Rust)
                || has(ProjectKind::Go)
                || has(ProjectKind::Python)
                || has(ProjectKind::Swift)
        }
        _ => false,
    }
}

const DEPS_DIR_NAMES: &[&str] = &[
    "node_modules",
    "vendor",
    ".venv",
    "venv",
    ".tox",
    ".gradle",
    ".cache",
];

pub fn rel_starts_with_prefix(rel: &Path, prefix: &Path) -> bool {
    rel.components().count() >= prefix.components().count()
        && rel.components().zip(prefix.components()).all(|(a, b)| {
            a.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
        })
}

/// Shared inventory source consumed by Developer, Smart and ecosystem
/// analysis. Implementations must not mutate state; index-backed
/// implementations read from one fixed read transaction and report
/// `inventory_version()`.
pub trait InventorySource: Send + Sync {
    fn inventory_version(&self) -> Option<InventoryVersion> {
        None
    }

    /// Direct children of `path`, sorted by name. Missing/unreadable dirs
    /// return `Err`.
    fn list_dir(&self, path: &Path) -> Result<Vec<SourceEntry>, String>;

    /// Metadata/size facts for one file or directory (recursive for dirs).
    fn summary(&self, path: &Path) -> PathFacts;

    /// Regular files strictly below `path` up to `max_depth` directory levels
    /// (files directly inside `path` are depth 1). Sorted by path.
    fn files_below(&self, path: &Path, max_depth: u32, limit: usize) -> Result<Vec<SourceEntry>, String> {
        let mut out = Vec::new();
        let mut stack: Vec<(PathBuf, u32)> = vec![(path.to_path_buf(), 0)];
        while let Some((dir, depth)) = stack.pop() {
            if out.len() >= limit {
                break;
            }
            let Ok(entries) = self.list_dir(&dir) else {
                continue;
            };
            for e in entries {
                if out.len() >= limit {
                    break;
                }
                match e.kind {
                    SourceKind::File => out.push(e),
                    SourceKind::Dir if depth + 1 < max_depth => {
                        stack.push((e.path, depth + 1));
                    }
                    SourceKind::Symlink => {
                        if depth + 1 <= max_depth {
                            out.push(e);
                        }
                    }
                    _ => {}
                }
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    /// Marker path names under `root` (matching file or directory basename).
    fn find_markers(&self, root: &Path, names: &[&str]) -> Result<Vec<MarkerHit>, String>;

    /// Exact directory-tree facts used by ecosystem asset candidates.
    /// Index implementations build this from persisted rows (no filesystem
    /// traversal); direct filesystem sources use the verified live snapshot.
    fn asset_tree(
        &self,
        path: &Path,
        cancel: Option<&dyn Fn() -> bool>,
    ) -> Result<crate::tree::TreeSnapshot, String> {
        crate::tree::tree_snapshot_cancellable(path, cancel).map_err(|e| e.message)
    }

    /// Aggregate project sizing in one pass over the shared inventory.
    /// Implementations that cannot do this return `Err` (direct filesystem
    /// scan paths use the legacy parallel walker instead).
    fn size_projects(
        &self,
        _requests: &[ProjectSizeRequest],
        _policy: &ProtectionPolicy,
        _cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<ProjectSizeResult>, String> {
        Err("source_sizing_unsupported".to_string())
    }
}

/// Direct filesystem implementation used only by legacy/unit-test paths.
pub struct FsInventorySource;

fn identity_from_meta(meta: &fs::Metadata, regular: bool) -> ScanIdentity {
    ScanIdentity {
        dev: meta_dev(meta),
        ino: meta_ino(meta),
        ino_hi: 0,
        size: if regular { meta.len() } else { 0 },
        blocks: if regular {
            meta_blocks(meta)
        } else {
            0
        },
        mtime_ms: meta_mtime_ms(meta),
        regular,
    }
}

fn facts_from_meta(meta: &fs::Metadata) -> PathFacts {
    let ft = meta.file_type();
    if ft.is_symlink() {
        return PathFacts {
            kind: "symlink".to_string(),
            accessible: false,
            size_known: true,
            mtime_ms: Some(meta_mtime_ms(meta)),
            error: Some("symlink".to_string()),
            ..Default::default()
        };
    }
    if meta.is_dir() {
        return PathFacts {
            kind: "dir".to_string(),
            accessible: true,
            size_known: false,
            mtime_ms: Some(meta_mtime_ms(meta)),
            identity: Some(identity_from_meta(meta, false)),
            ..Default::default()
        };
    }
    if meta.is_file() {
        return PathFacts {
            kind: "file".to_string(),
            accessible: true,
            size_known: true,
            allocated_bytes: meta_blocks(meta).saturating_mul(512),
            logical_bytes: meta.len(),
            files: 1,
            mtime_ms: Some(meta_mtime_ms(meta)),
            identity: Some(identity_from_meta(meta, true)),
            error: None,
        };
    }
    PathFacts {
        kind: "other".to_string(),
        accessible: false,
        size_known: false,
        error: Some("unsupported_kind".to_string()),
        ..Default::default()
    }
}

impl FsInventorySource {
    fn entry_for(path: &Path) -> Option<SourceEntry> {
        crate::access::record(crate::access::AccessKind::FileMetadata, 1);
        let meta = fs::symlink_metadata(path).ok()?;
        let ft = meta.file_type();
        let kind = if ft.is_symlink() {
            SourceKind::Symlink
        } else if ft.is_dir() {
            SourceKind::Dir
        } else if ft.is_file() {
            SourceKind::File
        } else {
            SourceKind::Other
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut facts = facts_from_meta(&meta);
        if kind == SourceKind::Dir {
            facts.kind = "dir".to_string();
        }
        Some(SourceEntry {
            path: path.to_path_buf(),
            name,
            kind,
            mtime_ms: Some(meta_mtime_ms(&meta)),
            facts,
        })
    }
}

impl InventorySource for FsInventorySource {
    fn list_dir(&self, path: &Path) -> Result<Vec<SourceEntry>, String> {
        let rd = crate::access::read_dir_counted(path).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for entry in rd.flatten() {
            if let Some(e) = Self::entry_for(&entry.path()) {
                out.push(e);
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn summary(&self, path: &Path) -> PathFacts {
        crate::access::record(crate::access::AccessKind::FileMetadata, 1);
        let Ok(meta) = fs::symlink_metadata(path) else {
            return PathFacts {
                accessible: false,
                error: Some("unreadable".to_string()),
                ..Default::default()
            };
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            return PathFacts {
                kind: "symlink".to_string(),
                accessible: false,
                size_known: true,
                mtime_ms: Some(meta_mtime_ms(&meta)),
                error: Some("symlink".to_string()),
                ..Default::default()
            };
        }
        if meta.is_dir() {
            let summary = summarize_dir_cancellable_fast(path, None);
            let identity = identity_from_meta(&meta, false);
            if summary.error.is_some() {
                return PathFacts {
                    kind: "dir".to_string(),
                    accessible: false,
                    size_known: false,
                    files: summary.size.files,
                    mtime_ms: summary.newest_mtime_ms.or(Some(meta_mtime_ms(&meta))),
                    identity: Some(identity),
                    error: summary.error,
                    ..Default::default()
                };
            }
            return PathFacts {
                kind: "dir".to_string(),
                accessible: true,
                size_known: true,
                allocated_bytes: summary.size.allocated_bytes,
                logical_bytes: summary.size.logical_bytes,
                files: summary.size.files + summary.size.symlinks,
                mtime_ms: summary.newest_mtime_ms.or(Some(meta_mtime_ms(&meta))),
                identity: Some(identity),
                error: None,
            };
        }
        if meta.is_file() {
            let s = stat_file(path);
            return PathFacts {
                kind: "file".to_string(),
                accessible: true,
                size_known: s.is_some(),
                allocated_bytes: s.as_ref().map(|x| x.allocated_bytes).unwrap_or(0),
                logical_bytes: s.as_ref().map(|x| x.logical_bytes).unwrap_or(0),
                files: 1,
                mtime_ms: Some(meta_mtime_ms(&meta)),
                identity: Some(identity_from_meta(&meta, true)),
                error: None,
            };
        }
        PathFacts {
            kind: "other".to_string(),
            accessible: false,
            error: Some("unsupported_kind".to_string()),
            ..Default::default()
        }
    }

    fn find_markers(&self, root: &Path, names: &[&str]) -> Result<Vec<MarkerHit>, String> {
        let mut out = Vec::new();
        for entry in walkdir::WalkDir::new(root)
            .follow_links(false)
            .same_file_system(true)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    crate::access::record_directory_enumeration(e.path());
                    return true;
                }
                let name = e.file_name().to_string_lossy();
                if e.file_type().is_dir() {
                    if matches!(
                        name.as_ref(),
                        "node_modules" | "target" | ".build" | ".venv" | "venv" | ".Trash"
                    ) {
                        return false;
                    }
                    crate::access::record_directory_enumeration(e.path());
                }
                true
            })
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().to_string();
            if names.contains(&name.as_str()) {
                crate::access::record(crate::access::AccessKind::FileMetadata, 1);
                out.push(MarkerHit {
                    path: entry.path().to_path_buf(),
                    name,
                    is_dir: entry.file_type().is_dir(),
                });
            }
        }
        Ok(out)
    }
}
