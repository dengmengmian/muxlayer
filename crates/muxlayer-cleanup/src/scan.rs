//! Unified read-only development scan: multi-root discovery, project sizing,
//! Rust target analysis, read-only Git worktree analysis, and protection.
//!
//! One traversal pass discovers projects and Git repositories; a second pass
//! (bounded by `scan_concurrency`) aggregates allocated bytes per project with
//! hardlink dedupe and component classification (`source` / `build` / `deps` /
//! `other`). Cargo metadata probes and per-project analysis run with bounded
//! worker pools. Scan never follows symlinks, never crosses filesystems, never
//! runs project scripts or hooks, and never writes to the scanned tree.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use walkdir::WalkDir;

use crate::ecosystem::{
    analyze_project_assets, analyze_project_assets_with_source_and_git,
    node_modules_git_states_for_projects, GlobalCacheEnv, NodeModulesGitState,
};
use crate::inventory_source::{InventorySource, ProjectSizeRequest};
use crate::inventory::{
    walk_inventory_with_sink, EntryKind, InventoryEntry, InventoryErrorKind, InventoryOptions,
    InventorySink,
};
use crate::protection::ProtectionPolicy;
use crate::rustmod::{
    analyze_rust, canon_path, cargo_version_cancellable, display_path, is_verified_cargo_version,
    path_within_roots, probe_project_cancellable, stable_id, AnalyzeContext, RustBase,
};
use crate::types::{
    AssetCandidate, AssetView, BuildState, Candidate, GlobalCacheInfo, Millis, Project,
    ProjectKind, ProjectStatus, ProtectionRule, ScanErrorSample, ScanErrors, ScanProgress,
    ScanSnapshot, ScanState, ScanStats, ScanTotals,
};
use crate::worktree::{attach_worktrees, discover_worktrees_parallel, RawRepo};

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub scan_id: String,
    pub generation: u64,
    pub roots: Vec<PathBuf>,
    /// Authorized roots for protection/cleanup decisions. Defaults to `roots`;
    /// scoped local refreshes walk `roots` while authorizing the full dev roots.
    pub authorized_roots: Option<Vec<PathBuf>>,
    pub user_rules: Vec<ProtectionRule>,
    pub extra_protected: Vec<PathBuf>,
    pub keep_days: u32,
    pub now_ms: Millis,
    pub scan_concurrency: usize,
    /// Worktree paths with confirmed active MuxLayer-managed agent tasks.
    pub active_tasks: Vec<(PathBuf, String)>,
    /// Resolved global cache environment; `None` skips global cache probing
    /// (unit tests / minimal scans).
    pub global_cache_env: Option<GlobalCacheEnv>,
    /// When true (whole-disk default scope), the cleanup authorization roots
    /// are derived from the discovered projects/repositories/worktrees instead
    /// of the scan roots (never `/`).
    pub discover_authorized_roots: bool,
    /// Current user home, used to prune noise directories for whole-disk scans.
    pub home_dir: Option<PathBuf>,
}

/// Incremental results emitted while a scan is still running.
#[derive(Debug, Clone)]
pub enum ScanPartialEvent {
    /// Project skeletons discovered by Phase 1 (status `analyzing`).
    Skeleton(Vec<Project>),
    /// A project finished analysis (may be emitted in any order).
    ProjectReady(Box<Project>),
}

#[derive(Debug, Clone, Default)]
struct ErrorCollector {
    permission_denied: u64,
    not_found: u64,
    other: u64,
    metadata_failed: u64,
    samples: Vec<ScanErrorSample>,
    truncated: bool,
}

const MAX_ERROR_SAMPLES: usize = 20;

impl ErrorCollector {
    fn record(&mut self, kind: &str, path: Option<&Path>, message: String) {
        match kind {
            "permission_denied" => self.permission_denied += 1,
            "not_found" => self.not_found += 1,
            "metadata_failed" => self.metadata_failed += 1,
            _ => self.other += 1,
        }
        if self.samples.len() < MAX_ERROR_SAMPLES {
            self.samples.push(ScanErrorSample {
                path: path.map(display_path).unwrap_or_default(),
                kind: kind.to_string(),
                message: truncate(&message, 300),
            });
        } else {
            self.truncated = true;
        }
    }

    fn merge(&mut self, other: &ErrorCollector) {
        self.permission_denied += other.permission_denied;
        self.not_found += other.not_found;
        self.other += other.other;
        self.metadata_failed += other.metadata_failed;
        for sample in &other.samples {
            if self.samples.len() < MAX_ERROR_SAMPLES {
                self.samples.push(sample.clone());
            } else {
                self.truncated = true;
            }
        }
    }

    fn total(&self) -> u64 {
        self.permission_denied + self.not_found + self.other + self.metadata_failed
    }

    fn into_scan_errors(self) -> ScanErrors {
        ScanErrors {
            permission_denied: self.permission_denied,
            not_found: self.not_found,
            other: self.other,
            metadata_failed: self.metadata_failed,
            samples: self.samples,
            truncated: self.truncated,
        }
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    text.chars().take(max).collect::<String>() + "…"
}

fn io_error_kind(err: &std::io::Error) -> &'static str {
    match err.kind() {
        std::io::ErrorKind::PermissionDenied => "permission_denied",
        std::io::ErrorKind::NotFound => "not_found",
        _ => "other",
    }
}

#[derive(Debug, Clone, Default)]
struct FoundMark {
    kinds: BTreeSet<String>,
    is_git: bool,
}

fn kind_from_str(s: &str) -> ProjectKind {
    match s {
        "rust" => ProjectKind::Rust,
        "node" => ProjectKind::Node,
        "go" => ProjectKind::Go,
        "python" => ProjectKind::Python,
        "swift" => ProjectKind::Swift,
        "git" => ProjectKind::Git,
        _ => ProjectKind::Other,
    }
}

fn ordered_kinds(set: &BTreeSet<String>, is_git: bool) -> Vec<ProjectKind> {
    let mut out = Vec::new();
    for name in ["rust", "node", "go", "python", "swift"] {
        if set.contains(name) {
            out.push(kind_from_str(name));
        }
    }
    if out.is_empty() {
        if is_git {
            out.push(ProjectKind::Git);
        } else {
            out.push(ProjectKind::Other);
        }
    }
    out
}

fn marker_kind(name: &str) -> Option<&'static str> {
    match name {
        "Cargo.toml" => Some("rust"),
        "package.json" => Some("node"),
        "go.mod" => Some("go"),
        "pyproject.toml" | "requirements.txt" | "setup.py" | "setup.cfg" => Some("python"),
        "Package.swift" => Some("swift"),
        _ => None,
    }
}

const DISCOVERY_PRUNE_DIRS: &[&str] = &[
    "node_modules",
    "target",
    ".build",
    ".venv",
    "venv",
    ".Trash",
    ".gradle",
    "__pycache__",
    ".next",
    ".nuxt",
    ".turbo",
];

struct RootDiscovery {
    entries: u64,
    projects: BTreeMap<PathBuf, FoundMark>,
    repo_dirs: Vec<PathBuf>,
    errors: ErrorCollector,
    cancelled: bool,
}

const HOME_NOISE_DIRS: &[&str] = &[
    ".cache",
    ".npm",
    ".pnpm-store",
    ".yarn",
    ".rustup",
    ".cargo",
    ".gradle",
    ".m2",
    ".nvm",
    ".pyenv",
    ".rbenv",
    ".local",
    ".Trash",
    "Applications",
    "Music",
    "Movies",
    "Pictures",
    "Public",
];

/// Whole-disk discovery only descends /Users. A worktree registered under a
/// scanned repo must live in that visible tree (never /Volumes, /opt, system
/// paths, shared folders or home Library/cache noise) to be auto-authorized.
fn authorize_full_disk_worktree(path: &Path, home: Option<&Path>) -> bool {
    if !crate::rustmod::path_within_roots(path, &[PathBuf::from("/Users")]) {
        return false;
    }
    let raw = path.to_string_lossy();
    if raw == "/Users/Shared" || raw.starts_with("/Users/Shared/") {
        return false;
    }
    if let Some(home) = home {
        if let Ok(rel) = path.strip_prefix(home) {
            if let Some(std::path::Component::Normal(first)) = rel.components().next() {
                let name = first.to_string_lossy();
                if name == "Library" || HOME_NOISE_DIRS.contains(&name.as_ref()) {
                    return false;
                }
            }
        }
    }
    true
}

fn skip_discovery_dir(
    path: &Path,
    name: &str,
    root: &Path,
    home: Option<&Path>,
    prune_home_noise: bool,
) -> bool {
    if DISCOVERY_PRUNE_DIRS.contains(&name) {
        return true;
    }
    if prune_home_noise && HOME_NOISE_DIRS.contains(&name) {
        return true;
    }
    if name == "Library" {
        if path == Path::new("/Library") || home.map(|h| path == h.join("Library")).unwrap_or(false)
        {
            return true;
        }
    }
    if root == Path::new("/") {
        // Whole-disk scan: descend only into /Users (per-user homes); system,
        // private, virtual and volume mount trees are skipped explicitly.
        let rel = path.strip_prefix("/").ok();
        let first = rel
            .and_then(|r| r.components().next())
            .map(|c| c.as_os_str());
        if first != Some(std::ffi::OsStr::new("Users")) {
            return true;
        }
    }
    let raw = path.to_string_lossy();
    if matches!(
        raw.as_ref(),
        "/System"
            | "/Library"
            | "/Applications"
            | "/usr"
            | "/bin"
            | "/sbin"
            | "/dev"
            | "/private"
            | "/cores"
            | "/Volumes"
            | "/opt"
            | "/Network"
            | "/.Spotlight-V100"
            | "/.fseventsd"
            | "/Users/Shared"
    ) {
        return true;
    }
    false
}

fn discover_root(
    root: &Path,
    policy: &ProtectionPolicy,
    cancel: &(dyn Fn() -> bool + Sync),
    home: Option<&Path>,
) -> RootDiscovery {
    let mut out = RootDiscovery {
        entries: 0,
        projects: BTreeMap::new(),
        repo_dirs: Vec::new(),
        errors: ErrorCollector::default(),
        cancelled: false,
    };
    let projects = &mut out.projects;
    let repo_dirs = &mut out.repo_dirs;
    // Home noise pruning only applies when the walk starts at "/" or at the
    // user's whole home; explicit project/subdirectory roots keep projects
    // even if a directory happens to share a common cache folder name.
    let prune_home_noise = root == Path::new("/") || home.map(|h| root == h).unwrap_or(false);
    // `root` is already canonical (effective_roots) and symlinks are never
    // followed, so walked paths stay canonical without per-entry canonicalize.
    let walker = WalkDir::new(root)
        .follow_links(false)
        .same_file_system(true)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                crate::access::record_directory_enumeration(entry.path());
                return true;
            }
            let path = entry.path();
            if policy.is_excluded(path) {
                return false;
            }
            let file_type = entry.file_type();
            if file_type.is_symlink() {
                return false;
            }
            let name = entry.file_name().to_string_lossy();
            if name == ".git" {
                if let Some(parent) = path.parent() {
                    let parent_key = parent.to_path_buf();
                    let mark = projects.entry(parent_key).or_default();
                    mark.is_git = true;
                    repo_dirs.push(parent.to_path_buf());
                }
                return false;
            }
            if name == ".DS_Store" {
                return false;
            }
            if file_type.is_dir() {
                if skip_discovery_dir(path, &name, root, home, prune_home_noise) {
                    return false;
                }
                crate::access::record_directory_enumeration(path);
                return true;
            }
            if file_type.is_file() {
                if let Some(kind) = marker_kind(name.as_ref()) {
                    if let Some(parent) = path.parent() {
                        projects
                            .entry(parent.to_path_buf())
                            .or_default()
                            .kinds
                            .insert(kind.to_string());
                    }
                }
            }
            true
        });
    for result in walker {
        out.entries += 1;
        match result {
            Ok(_) => {
                crate::access::record(crate::access::AccessKind::FileMetadata, 1);
            }
            Err(err) => {
                let kind = err.io_error().map(io_error_kind).unwrap_or("other");
                let path = err.path();
                out.errors.record(kind, path, format!("{err}"));
            }
        }
        if out.entries.is_multiple_of(256) && cancel() {
            out.cancelled = true;
            break;
        }
    }
    if cancel() {
        out.cancelled = true;
    }
    out
}

const SOURCE_MARKERS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "go.mod",
    "pyproject.toml",
    "requirements.txt",
    "setup.py",
    "setup.cfg",
    "Package.swift",
    ".git",
];

fn source_path_allowed(
    path: &Path,
    root: &Path,
    policy: &ProtectionPolicy,
    home: Option<&Path>,
    prune_home_noise: bool,
) -> bool {
    if path != root && !path.starts_with(root) {
        return false;
    }
    let mut cur = path.to_path_buf();
    loop {
        if policy.is_excluded(&cur) {
            return false;
        }
        if cur == root {
            return true;
        }
        if let Some(name) = cur.file_name().map(|n| n.to_string_lossy().to_string()) {
            if skip_discovery_dir(&cur, &name, root, home, prune_home_noise) {
                return false;
            }
        }
        match cur.parent() {
            Some(parent) if parent != cur => cur = parent.to_path_buf(),
            _ => return false,
        }
    }
}

/// Discover projects/worktrees from the shared inventory marker index.
/// No filesystem directory is enumerated; marker paths come from one SQL
/// query per scope and are pruned with the same rules as the direct walker.
fn discover_root_from_source(
    root: &Path,
    source: &dyn InventorySource,
    policy: &ProtectionPolicy,
    cancel: &(dyn Fn() -> bool + Sync),
    home: Option<&Path>,
) -> RootDiscovery {
    let mut out = RootDiscovery {
        entries: 0,
        projects: BTreeMap::new(),
        repo_dirs: Vec::new(),
        errors: ErrorCollector::default(),
        cancelled: false,
    };
    let prune_home_noise = root == Path::new("/") || home.map(|h| root == h).unwrap_or(false);
    let hits = match source.find_markers(root, SOURCE_MARKERS) {
        Ok(h) => h,
        Err(_) => {
            out.errors
                .record("other", Some(root), "共享清单标记查询失败".to_string());
            return out;
        }
    };
    for hit in hits {
        if cancel() {
            out.cancelled = true;
            break;
        }
        out.entries += 1;
        let Some(parent) = hit.path.parent() else {
            continue;
        };
        if !source_path_allowed(parent, root, policy, home, prune_home_noise) {
            continue;
        }
        if hit.name == ".git" {
            // `.git` may be a directory (normal repo) or a file (linked
            // worktree); both mark the parent. Other directory entries merely
            // named like a manifest file are not projects.
            let mark = out.projects.entry(parent.to_path_buf()).or_default();
            mark.is_git = true;
            if !out.repo_dirs.iter().any(|d| d == parent) {
                out.repo_dirs.push(parent.to_path_buf());
            }
            continue;
        }
        if hit.is_dir {
            continue;
        }
        if let Some(kind) = marker_kind(&hit.name) {
            out.projects
                .entry(parent.to_path_buf())
                .or_default()
                .kinds
                .insert(kind.to_string());
        }
    }
    out
}

#[derive(Debug, Clone)]
struct SizeSeed {
    dir: PathBuf,
    kinds: Vec<ProjectKind>,
    is_git: bool,
    is_workspace: bool,
    build_prefixes: Vec<PathBuf>,
    nested_exclude: HashSet<PathBuf>,
}

#[derive(Debug, Clone, Default)]
struct ProjectSize {
    total: u64,
    build: u64,
    source: u64,
    deps: u64,
    other: u64,
    activity_ms: Option<i64>,
    errors: ErrorCollector,
}

const BUILD_DIR_NAMES: &[&str] = &[
    "target",
    "build",
    "dist",
    "out",
    ".next",
    ".nuxt",
    ".turbo",
    ".build",
    "deriveddata",
];

/// Directory name alone is not evidence of build output (a personal `target/`
/// or `build/` folder inside a Git repo must stay source). Classify only when
/// the project ecosystem proves that directory name is a build dir, or when a
/// verified Cargo build_prefix matched.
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

fn rel_starts_with_prefix(rel: &Path, prefix: &Path) -> bool {
    rel.components().count() >= prefix.components().count()
        && rel.components().zip(prefix.components()).all(|(a, b)| {
            a.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
        })
}

struct ProjectSizeSink {
    root: PathBuf,
    kinds: Vec<ProjectKind>,
    build_prefixes: Vec<PathBuf>,
    size: ProjectSize,
    /// Multi-link files are accumulated per identity and merged after the
    /// parallel walk so hardlinks split across worker sinks are counted once.
    hardlinks: HashMap<(u64, u64, u64), (u64, u8, Option<i64>)>,
}

impl Default for ProjectSizeSink {
    fn default() -> Self {
        Self {
            root: PathBuf::new(),
            kinds: Vec::new(),
            build_prefixes: Vec::new(),
            size: ProjectSize::default(),
            hardlinks: HashMap::new(),
        }
    }
}

impl ProjectSizeSink {
    fn add_classified(&mut self, cat: u8, allocated: u64, mtime_ms: Option<i64>) {
        match cat {
            0 => self.size.build = self.size.build.saturating_add(allocated),
            1 => self.size.deps = self.size.deps.saturating_add(allocated),
            2 => self.size.other = self.size.other.saturating_add(allocated),
            _ => {
                self.size.source = self.size.source.saturating_add(allocated);
                if let Some(ms) = mtime_ms {
                    self.size.activity_ms =
                        Some(self.size.activity_ms.map_or(ms, |cur| cur.max(ms)));
                }
            }
        }
    }

    fn finalize(self) -> ProjectSize {
        let mut out = self.size;
        for (allocated, cat, mtime_ms) in self.hardlinks.values() {
            match cat {
                0 => out.build = out.build.saturating_add(*allocated),
                1 => out.deps = out.deps.saturating_add(*allocated),
                2 => out.other = out.other.saturating_add(*allocated),
                _ => {
                    out.source = out.source.saturating_add(*allocated);
                    if let Some(ms) = mtime_ms {
                        out.activity_ms = Some(out.activity_ms.map_or(*ms, |cur| cur.max(*ms)));
                    }
                }
            }
        }
        out
    }
}

impl InventorySink for ProjectSizeSink {
    fn record(&mut self, parent: &Path, entry: &InventoryEntry<'_>) {
        if entry.kind != EntryKind::File {
            return;
        }
        let rel = match parent.strip_prefix(&self.root) {
            Ok(rel) => rel.join(entry.name),
            Err(_) => return,
        };
        let first = rel
            .components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let is_build = self
            .build_prefixes
            .iter()
            .any(|p| rel_starts_with_prefix(&rel, p))
            || build_dir_has_evidence(&first, &self.kinds);
        let is_deps = DEPS_DIR_NAMES.contains(&first.as_str());
        let allocated = entry.allocated_bytes;
        let cat = if is_build {
            0
        } else if is_deps {
            1
        } else if first == ".git" {
            2
        } else {
            3
        };
        let mtime_ms = entry.mtime_ns.map(|ns| ns / 1_000_000);
        if entry.nlink > 1 {
            self.hardlinks
                .entry((entry.dev, entry.ino_hi, entry.ino))
                .or_insert((allocated, cat, mtime_ms));
        } else {
            self.add_classified(cat, allocated, mtime_ms);
        }
    }

    fn record_error(&mut self, path: &Path, kind: InventoryErrorKind, message: &str) {
        self.size
            .errors
            .record(kind.label(), Some(path), message.to_string());
    }

    fn merge(&mut self, other: Self) {
        self.size.build = self.size.build.saturating_add(other.size.build);
        self.size.source = self.size.source.saturating_add(other.size.source);
        self.size.deps = self.size.deps.saturating_add(other.size.deps);
        self.size.other = self.size.other.saturating_add(other.size.other);
        if let Some(ms) = other.size.activity_ms {
            self.size.activity_ms = Some(self.size.activity_ms.map_or(ms, |cur| cur.max(ms)));
        }
        self.size.errors.merge(&other.size.errors);
        for (key, val) in other.hardlinks {
            self.hardlinks.entry(key).or_insert(val);
        }
    }
}

fn size_project(
    seed: &SizeSeed,
    policy: &ProtectionPolicy,
    cancel: &(dyn Fn() -> bool + Sync),
    entries: &AtomicU64,
    inner_workers: usize,
) -> ProjectSize {
    let skip = |p: &Path| policy.is_excluded(p) || seed.nested_exclude.contains(p);
    let opts = InventoryOptions {
        root: &seed.dir,
        concurrency: inner_workers.max(1),
        same_device: true,
        skip: Some(&skip),
        cancel: Some(cancel),
        disable_dataless_materialization: true,
        entries_counter: Some(entries),
        consumer: crate::access::ScanConsumer::Developer,
    };
    let root = seed.dir.clone();
    let kinds = seed.kinds.clone();
    let build_prefixes = seed.build_prefixes.clone();
    let make_sink = move || ProjectSizeSink {
        root: root.clone(),
        kinds: kinds.clone(),
        build_prefixes: build_prefixes.clone(),
        size: ProjectSize::default(),
        hardlinks: HashMap::new(),
    };
    let walk = walk_inventory_with_sink::<ProjectSizeSink, _>(&opts, make_sink);
    let mut out = walk.sink.finalize();
    out.total = out
        .build
        .saturating_add(out.source)
        .saturating_add(out.deps)
        .saturating_add(out.other);
    out
}

fn effective_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut canon: Vec<PathBuf> = Vec::new();
    for root in roots {
        if root.is_dir() {
            let c = canon_path(root);
            if !canon.contains(&c) {
                canon.push(c);
            }
        }
    }
    canon.sort_by(|a, b| {
        a.components()
            .count()
            .cmp(&b.components().count())
            .then_with(|| a.cmp(b))
    });
    let mut kept: Vec<PathBuf> = Vec::new();
    for root in canon {
        if kept
            .iter()
            .any(|k| path_within_roots(&root, std::slice::from_ref(k)))
        {
            continue;
        }
        kept.push(root);
    }
    kept
}

fn root_for_path(path: &Path, roots: &[PathBuf]) -> PathBuf {
    roots
        .iter()
        .filter(|r| path_within_roots(path, std::slice::from_ref(*r)))
        .max_by_key(|r| r.components().count())
        .cloned()
        .unwrap_or_else(|| roots.first().cloned().unwrap_or_default())
}

fn skeleton_project(path: &Path, mark: &FoundMark, authorized: &[PathBuf]) -> Project {
    let kinds = ordered_kinds(&mark.kinds, mark.is_git);
    let primary = kinds.first().copied().unwrap_or(ProjectKind::Other);
    Project {
        id: stable_id("d", path.as_os_str().as_encoded_bytes()),
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| display_path(path)),
        path: display_path(path),
        root: display_path(&root_for_path(path, authorized)),
        kind: primary,
        kinds,
        is_workspace: false,
        is_git: mark.is_git,
        is_worktree: false,
        main_worktree: false,
        repo: None,
        branch: None,
        head: None,
        total_bytes: 0,
        build_bytes: 0,
        source_bytes: 0,
        deps_bytes: 0,
        other_bytes: 0,
        cleanable_bytes: 0,
        cleanable_count: 0,
        protected_bytes: 0,
        activity_ms: None,
        status: ProjectStatus::Analyzing,
        status_reasons: vec!["正在分析项目…".to_string()],
        protected_reasons: Vec::new(),
        rust: None,
    }
}

struct AnalyzeRefs<'a> {
    source: Option<&'a dyn InventorySource>,
    seeds: &'a [SizeSeed],
    sizes: &'a [ProjectSize],
    bases: &'a BTreeMap<PathBuf, RustBase>,
    target_counts: &'a HashMap<String, usize>,
    build_counts: &'a HashMap<String, usize>,
    policy: &'a ProtectionPolicy,
    authorized: &'a [PathBuf],
    options: &'a ScanOptions,
    cargo_ver: &'a str,
    cargo_verified: bool,
    node_git_states: &'a HashMap<PathBuf, NodeModulesGitState>,
}

struct AnalyzedProject {
    idx: usize,
    project: Project,
    candidates: Vec<Candidate>,
    assets: Vec<AssetCandidate>,
    errors: ErrorCollector,
}

fn analyze_one(
    idx: usize,
    r: &AnalyzeRefs<'_>,
    cancel: &(dyn Fn() -> bool + Sync),
) -> AnalyzedProject {
    let seed = &r.seeds[idx];
    let size = r.sizes[idx].clone();
    let kinds = seed.kinds.clone();
    let primary = kinds.first().copied().unwrap_or(ProjectKind::Other);
    let base = r.bases.get(&seed.dir);
    let root_for_project = root_for_path(&seed.dir, r.authorized);
    let mut project = Project {
        id: stable_id("d", seed.dir.as_os_str().as_encoded_bytes()),
        name: seed
            .dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| display_path(&seed.dir)),
        path: display_path(&seed.dir),
        root: display_path(&root_for_project),
        kind: primary,
        kinds,
        is_workspace: seed.is_workspace,
        is_git: seed.is_git,
        is_worktree: false,
        main_worktree: false,
        repo: None,
        branch: None,
        head: None,
        total_bytes: size.total,
        build_bytes: size.build,
        source_bytes: size.source,
        deps_bytes: size.deps,
        other_bytes: size.other,
        cleanable_bytes: 0,
        cleanable_count: 0,
        protected_bytes: 0,
        activity_ms: size.activity_ms,
        status: ProjectStatus::Idle,
        status_reasons: Vec::new(),
        protected_reasons: Vec::new(),
        rust: None,
    };
    let errors = ErrorCollector::default();
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut assets: Vec<AssetCandidate> = Vec::new();
    let mut status_reasons: Vec<String> = Vec::new();
    if size.errors.total() > 0 {
        status_reasons.push("部分目录无法访问，占用统计可能不完整".to_string());
    }
    if let Some(base) = base {
        let shared = base
            .target_dir
            .as_ref()
            .map(|t| r.target_counts.get(&display_path(t)).copied().unwrap_or(0) > 1)
            .unwrap_or(false)
            || base
                .build_dir
                .as_ref()
                .map(|b| r.build_counts.get(&display_path(b)).copied().unwrap_or(0) > 1)
                .unwrap_or(false);
        let ctx = AnalyzeContext {
            project_id: &project.id,
            project_name: &project.name,
            root: &root_for_project,
            policy: r.policy,
            authorized_roots: r.authorized,
            shared,
            keep_days: r.options.keep_days,
            now_ms: r.options.now_ms,
            cargo_version: r.cargo_ver,
            cargo_verified: r.cargo_verified,
            cancel: Some(cancel),
            source: r.source,
        };
        let (analysis, cands, profile_assets) = analyze_rust(base, &ctx);
        project.cleanable_bytes = analysis
            .cleanable_bytes
            .saturating_add(analysis.profile_cleanable_bytes);
        project.cleanable_count = analysis.cleanable_count + analysis.profile_cleanable_count;
        candidates.extend(cands);
        assets.extend(profile_assets);
        if let Some(reason) = r.policy.is_protected(&seed.dir) {
            project
                .protected_reasons
                .push(format!("项目命中保护规则：{reason}"));
        }
        if analysis.shared {
            project
                .protected_reasons
                .push("共享构建目录（多个项目共用），默认保护".to_string());
        }
        if analysis.outside_authorized {
            project
                .protected_reasons
                .push("构建目录位于授权扫描范围之外，不自动扩大扫描范围".to_string());
        }
        if let Some(prof) = analysis
            .profiles
            .iter()
            .find(|pr| r.policy.is_protected(Path::new(&pr.dir)).is_some())
        {
            let reason = r
                .policy
                .is_protected(Path::new(&prof.dir))
                .unwrap_or_default();
            project
                .protected_reasons
                .push(format!("构建目录命中保护规则：{reason}"));
        } else if let Some(prof) = analysis
            .profiles
            .iter()
            .find(|pr| r.policy.is_excluded(Path::new(&pr.dir)))
        {
            let _ = prof;
            project
                .protected_reasons
                .push("构建目录已被排除，不纳入清理范围".to_string());
        }
        let mut status = ProjectStatus::Idle;
        if analysis.build_state == BuildState::Building {
            status_reasons.push("正在编译（Cargo 构建锁被占用）".to_string());
            status = ProjectStatus::Building;
        } else if !project.protected_reasons.is_empty() {
            status = ProjectStatus::Protected;
        } else if let Some(err) = &analysis.error {
            status_reasons.push(err.clone());
            status = ProjectStatus::Unknown;
        } else if !analysis.cargo_version_verified {
            for reason in &analysis.build_state_reasons {
                if reason.contains("Cargo 版本") {
                    status_reasons.push(reason.clone());
                }
            }
            status = ProjectStatus::Unknown;
        } else if analysis.build_state == BuildState::Unknown {
            for reason in &analysis.build_state_reasons {
                if reason.contains("构建锁") {
                    status_reasons.push(reason.clone());
                }
            }
            status = ProjectStatus::Unknown;
        } else if analysis.cleanable_count + analysis.profile_cleanable_count > 0 {
            status = ProjectStatus::Cleanable;
        }
        project.rust = Some(analysis);
        project.status = status;
    } else if let Some(reason) = r.policy.is_protected(&seed.dir) {
        project
            .protected_reasons
            .push(format!("项目命中保护规则：{reason}"));
        project.status = ProjectStatus::Protected;
    }
    // Ecosystem assets are discovered for every project (Node / Python /
    // Swift / Electron). Rust profile assets were already added above.
    let nested_list: Vec<PathBuf> = seed.nested_exclude.iter().cloned().collect();
    let eco_assets = crate::access::with_consumer(
        crate::access::ScanConsumer::Developer,
        || match r.source {
            Some(source) => analyze_project_assets_with_source_and_git(
                source,
                &project.id,
                &project.name,
                &seed.dir,
                &root_for_project,
                &project.kinds,
                &nested_list,
                r.policy,
                r.authorized,
                r.options.keep_days,
                r.options.now_ms,
                Some(cancel),
                r.node_git_states.get(&seed.dir).copied(),
            ),
            None => analyze_project_assets(
                &project.id,
                &project.name,
                &seed.dir,
                &root_for_project,
                &project.kinds,
                &nested_list,
                r.policy,
                r.authorized,
                r.options.keep_days,
                r.options.now_ms,
                Some(cancel),
            ),
        },
    );
    let mut any_eco_cleanable = false;
    let mut build_cleanable = project.cleanable_bytes;
    for a in eco_assets {
        if a.cleanable {
            any_eco_cleanable = true;
            project.cleanable_bytes = project.cleanable_bytes.saturating_add(a.reclaimable_bytes);
            project.cleanable_count += 1;
            // Dependencies (node_modules / Python venv) are reported in
            // deps_bytes, not build_bytes; only build/cache assets reduce the
            // protected build estimate.
            if !matches!(a.kind.as_str(), "node_modules" | "python_venv") {
                build_cleanable = build_cleanable.saturating_add(a.reclaimable_bytes);
            }
        } else if let Some(first) = a.reasons.first() {
            if !project.protected_reasons.iter().any(|r| r == first) {
                project
                    .protected_reasons
                    .push(format!("{}：{}", a.display_name, first));
            }
        }
        assets.push(a);
    }
    if base.is_none() && project.status != ProjectStatus::Protected {
        if any_eco_cleanable {
            project.status = ProjectStatus::Cleanable;
        } else {
            status_reasons.push("未发现可自动清理的项目级产物（或归属/状态未确认）".to_string());
            project.status = ProjectStatus::Idle;
        }
    } else if base.is_some() && any_eco_cleanable && project.status == ProjectStatus::Idle {
        project.status = ProjectStatus::Cleanable;
    }
    project.status_reasons = status_reasons;
    // Protected build bytes = build bytes not covered by verified build
    // cleanable candidates. Dependencies cleanable (node_modules/venv) are not
    // subtracted from build_bytes (previously mixed different scopes).
    project.protected_bytes = project
        .build_bytes
        .saturating_sub(build_cleanable.min(project.build_bytes));
    AnalyzedProject {
        idx,
        project,
        candidates,
        assets,
        errors,
    }
}

/// Recompute snapshot totals from projects and worktrees (used after a local
/// refresh merges a scoped scan into an existing snapshot).
pub fn recompute_totals(
    snapshot: &mut ScanSnapshot,
    policy: &ProtectionPolicy,
    authorized_roots: &[PathBuf],
) {
    let mut totals = ScanTotals::default();
    for p in &snapshot.projects {
        totals.projects += 1;
        totals.total_bytes = totals.total_bytes.saturating_add(p.total_bytes);
        totals.build_bytes = totals.build_bytes.saturating_add(p.build_bytes);
        totals.cleanable_bytes = totals.cleanable_bytes.saturating_add(p.cleanable_bytes);
        totals.cleanable_candidates += p.cleanable_count;
        if p.status == ProjectStatus::Building {
            totals.building_projects += 1;
        }
        if p.status == ProjectStatus::Protected {
            totals.protected_projects += 1;
        }
    }
    totals.worktrees = snapshot.worktrees.len();
    let mut repos: HashSet<String> = HashSet::new();
    for w in &mut snapshot.worktrees {
        w.removable_state =
            crate::worktree_remove::worktree_removable_state(w, authorized_roots, policy)
                .to_string();
        if !w.repository_id.is_empty() {
            repos.insert(w.repository_id.clone());
        }
        if w.is_main {
            totals.main_worktrees += 1;
            if w.outside_roots || !w.accessible {
                totals.main_worktrees_outside += 1;
            }
        } else {
            totals.linked_worktrees += 1;
            if matches!(w.integration, crate::types::IntegrationLevel::Integrated) {
                totals.linked_integrated += 1;
            }
            match w.removable_state.as_str() {
                "removable" => totals.linked_removable += 1,
                "pre_clean" => totals.linked_pre_clean += 1,
                "needs_review" => totals.linked_needs_review += 1,
                "blocked" => totals.linked_blocked += 1,
                "inaccessible" => totals.linked_inaccessible += 1,
                "prunable" => totals.linked_prunable += 1,
                _ => {}
            }
        }
    }
    totals.repositories = repos.len();
    snapshot.totals = totals;
}

/// Merge a completed scoped refresh snapshot into the current full snapshot.
/// `stats` / `duration_ms` keep the last FULL scan values; the scoped refresh
/// timing is stored separately in `refresh_stats` / `refresh_duration_ms`
/// alongside `refreshed_at_ms` / `refresh_scope`. Errors are merged
/// conservatively (max + union samples + logical OR incomplete).
#[allow(clippy::too_many_arguments)]
pub fn merge_scoped_refresh(
    current: &ScanSnapshot,
    scoped: &ScanSnapshot,
    walk_roots: &[PathBuf],
    scope_str: &str,
    repo_scope: bool,
    label: &str,
    now: i64,
    generation: u64,
    new_scan_id: &str,
    policy: &ProtectionPolicy,
    authorized: &[PathBuf],
) -> Result<ScanSnapshot, String> {
    if scoped.state != ScanState::Completed {
        return Err(if scoped.state == ScanState::Cancelled {
            "SCAN_CANCELLED".to_string()
        } else {
            "FAILED".to_string()
        });
    }
    let in_walk = |p: &str| -> bool {
        let pb = Path::new(p);
        walk_roots
            .iter()
            .any(|r| pb == r.as_path() || pb.starts_with(r))
    };
    let mut merged = current.clone();
    let removed_ids: HashSet<String> = merged
        .projects
        .iter()
        .filter(|p| in_walk(&p.path))
        .map(|p| p.id.clone())
        .collect();
    merged.projects.retain(|p| !in_walk(&p.path));
    merged.projects.extend(scoped.projects.iter().cloned());
    merged.projects.sort_by(|a, b| a.path.cmp(&b.path));
    merged.candidates.retain(|_, c| {
        !in_walk(&c.unit_path) && !in_walk(&c.profile_dir) && !removed_ids.contains(&c.project_id)
    });
    for (k, c) in &scoped.candidates {
        merged.candidates.insert(k.clone(), c.clone());
    }
    merged.asset_candidates.retain(|_, a| {
        if a.scope == "global" {
            return true;
        }
        if a.project_id
            .as_ref()
            .map(|id| removed_ids.contains(id))
            .unwrap_or(false)
        {
            return false;
        }
        if in_walk(&a.path) {
            return false;
        }
        a.targets.is_empty() || !a.targets.iter().all(|t| in_walk(&t.path))
    });
    for (k, a) in &scoped.asset_candidates {
        merged.asset_candidates.insert(k.clone(), a.clone());
    }
    merged.worktrees.retain(|w| {
        if in_walk(&w.path) {
            return false;
        }
        if repo_scope && w.repo_root == scope_str {
            return false;
        }
        true
    });
    merged.worktrees.extend(
        scoped
            .worktrees
            .iter()
            .filter(|w| in_walk(&w.path) || (repo_scope && w.repo_root == scope_str))
            .cloned(),
    );
    merged.worktrees.sort_by(|a, b| {
        a.repo_name
            .cmp(&b.repo_name)
            .then_with(|| b.is_main.cmp(&a.is_main))
            .then_with(|| a.path.cmp(&b.path))
    });
    // Rebuild lightweight asset views from the merged asset candidates.
    let mut assets: Vec<crate::types::AssetView> = merged
        .asset_candidates
        .values()
        .map(|a| a.to_view())
        .collect();
    assets.sort_by(|a, b| {
        b.scope
            .cmp(&a.scope)
            .then_with(|| a.project_name.cmp(&b.project_name))
            .then_with(|| a.path.cmp(&b.path))
    });
    merged.assets = assets;
    // Conservative error merge: a scoped refresh cannot clear errors observed
    // in untouched parts; fold in new scoped errors so incomplete data is
    // never presented as complete.
    merged.errors.permission_denied = merged
        .errors
        .permission_denied
        .max(scoped.errors.permission_denied);
    merged.errors.not_found = merged.errors.not_found.max(scoped.errors.not_found);
    merged.errors.other = merged.errors.other.max(scoped.errors.other);
    merged.errors.metadata_failed = merged
        .errors
        .metadata_failed
        .max(scoped.errors.metadata_failed);
    for sample in &scoped.errors.samples {
        if merged.errors.samples.len() < 64
            && !merged
                .errors
                .samples
                .iter()
                .any(|x| x.path == sample.path && x.kind == sample.kind)
        {
            merged.errors.samples.push(sample.clone());
        }
    }
    merged.incomplete = merged.incomplete
        || scoped.incomplete
        || scoped.errors.metadata_failed > 0
        || scoped.errors.permission_denied > 0
        || scoped.errors.other > 0;
    // R2.2: scoped refresh timing is tracked separately; the full-scan
    // `stats` and `duration_ms` remain untouched.
    merged.refresh_stats = Some(scoped.stats.clone());
    merged.refresh_duration_ms = Some(scoped.duration_ms);
    merged.scan_id = new_scan_id.to_string();
    merged.generation = generation;
    merged.refreshed_at_ms = Some(now);
    merged.refresh_scope = Some(label.to_string());
    merged.historical = false;
    merged.stale = false;
    merged.authorized_roots = authorized.to_vec();
    recompute_totals(&mut merged, policy, authorized);
    Ok(merged)
}

/// Run a full scan. The caller owns progress throttling (this function calls
/// `progress` on phase transitions and roughly every 100ms during sizing).
pub fn scan(
    options: &ScanOptions,
    cancel: &(dyn Fn() -> bool + Sync),
    progress: &mut dyn FnMut(ScanProgress),
) -> ScanSnapshot {
    scan_with_observer(options, cancel, progress, &mut |_| {})
}

/// Full scan with incremental observer events: project skeletons after
/// discovery, then each analysed project as it completes.
pub fn scan_with_observer(
    options: &ScanOptions,
    cancel: &(dyn Fn() -> bool + Sync),
    progress: &mut dyn FnMut(ScanProgress),
    observer: &mut dyn FnMut(ScanPartialEvent),
) -> ScanSnapshot {
    scan_with_source(options, None, cancel, progress, observer)
}

/// Inventory-backed developer scan. When `source` is supplied, project
/// discovery and per-project sizing are derived from the shared inventory;
/// only Cargo/Git probes, manifest content reads and the safety analysis keep
/// their explicit read-only access.
pub fn scan_with_source(
    options: &ScanOptions,
    source: Option<&dyn InventorySource>,
    cancel: &(dyn Fn() -> bool + Sync),
    progress: &mut dyn FnMut(ScanProgress),
    observer: &mut dyn FnMut(ScanPartialEvent),
) -> ScanSnapshot {
    let started = Instant::now();
    let commands_start = crate::proc::commands_executed();
    let mut stats = ScanStats::default();
    let mut errors = ErrorCollector::default();
    let roots = effective_roots(&options.roots);
    let authorized = match &options.authorized_roots {
        Some(r) => effective_roots(r),
        None => roots.clone(),
    };
    let policy = ProtectionPolicy::new(&options.user_rules, &options.extra_protected);
    let mut authorized = authorized.clone();

    let finish = |state: ScanState,
                  projects: Vec<Project>,
                  worktrees: Vec<crate::types::WorktreeInfo>,
                  candidates: HashMap<String, Candidate>,
                  errors: ErrorCollector,
                  stats: &ScanStats,
                  authorized: &[PathBuf]|
     -> ScanSnapshot {
        let mut snap = ScanSnapshot {
            scan_id: options.scan_id.clone(),
            generation: options.generation,
            created_at_ms: options.now_ms,
            duration_ms: started.elapsed().as_millis() as u64,
            refreshed_at_ms: None,
            refresh_scope: None,
            historical: false,
            stale: false,
            stats: stats.clone(),
            refresh_stats: None,
            refresh_duration_ms: None,
            state,
            roots: roots.iter().map(|r| display_path(r)).collect(),
            projects,
            worktrees,
            errors: errors.clone().into_scan_errors(),
            incomplete: errors.total() > 0,
            totals: ScanTotals::default(),
            assets: Vec::new(),
            global_caches: Vec::new(),
            candidates,
            asset_candidates: HashMap::new(),
            authorized_roots: authorized.to_vec(),
        };
        recompute_totals(&mut snap, &policy, authorized);
        snap
    };
    let empty_cancelled =
        |errors: ErrorCollector, stats: &ScanStats, authorized: &[PathBuf]| -> ScanSnapshot {
            finish(
                ScanState::Cancelled,
                Vec::new(),
                Vec::new(),
                HashMap::new(),
                errors,
                stats,
                authorized,
            )
        };

    let mut discovery_entries = 0u64;
    let mut marks: BTreeMap<PathBuf, FoundMark> = BTreeMap::new();
    let mut repo_dirs: Vec<PathBuf> = Vec::new();
    let mut cancelled = false;

    // ---- Phase 1: discovery ----
    let phase_start = Instant::now();
    for root in &roots {
        if cancel() {
            cancelled = true;
            break;
        }
        let found = crate::access::with_consumer(crate::access::ScanConsumer::Developer, || {
            match source {
                Some(src) => discover_root_from_source(
                    root,
                    src,
                    &policy,
                    cancel,
                    options.home_dir.as_deref(),
                ),
                None => discover_root(root, &policy, cancel, options.home_dir.as_deref()),
            }
        });
        discovery_entries += found.entries;
        errors.merge(&found.errors);
        for (path, mark) in found.projects {
            let entry = marks.entry(path).or_default();
            for k in mark.kinds {
                entry.kinds.insert(k);
            }
            entry.is_git |= mark.is_git;
        }
        for dir in found.repo_dirs {
            if !repo_dirs.contains(&dir) {
                repo_dirs.push(dir);
            }
        }
        progress(ScanProgress {
            phase: "discovering",
            entries_scanned: discovery_entries,
            projects_found: marks.len() as u64,
            candidates_found: 0,
            permission_denied: errors.permission_denied,
            errors_total: errors.total(),
        });
        if found.cancelled {
            cancelled = true;
            break;
        }
    }
    stats.discovery_ms = phase_start.elapsed().as_millis() as u64;
    stats.entries_discovered = discovery_entries;
    if cancelled {
        stats.total_ms = started.elapsed().as_millis() as u64;
        stats.subprocess_commands = crate::proc::commands_executed() - commands_start;
        return empty_cancelled(errors, &stats, &authorized);
    }
    if options.discover_authorized_roots {
        // Whole-disk default scope: authorize only the discovered project
        // directories + repositories, never the scan root `/`.
        let mut auto: Vec<PathBuf> = marks.keys().cloned().collect();
        auto.extend(repo_dirs.iter().cloned());
        auto.sort();
        auto.dedup();
        authorized = auto;
    }
    // Emit project skeletons immediately so the UI can render progress before
    // heavy sizing/analysis completes.
    let skeletons: Vec<Project> = marks
        .iter()
        .map(|(path, mark)| skeleton_project(path, mark, &authorized))
        .collect();
    observer(ScanPartialEvent::Skeleton(skeletons));

    // ---- Phase 2: Rust metadata probes (bounded worker pool) ----
    progress(ScanProgress {
        phase: "inspecting",
        entries_scanned: discovery_entries,
        projects_found: marks.len() as u64,
        candidates_found: 0,
        permission_denied: errors.permission_denied,
        errors_total: errors.total(),
    });
    let phase_start = Instant::now();
    let rust_targets: Vec<(PathBuf, PathBuf)> = marks
        .iter()
        .filter(|(_, mark)| mark.kinds.contains("rust"))
        .map(|(path, _)| (path.clone(), path.join("Cargo.toml")))
        .collect();
    stats.rust_projects = rust_targets.len() as u64;
    let mut bases: BTreeMap<PathBuf, RustBase> = BTreeMap::new();
    let mut actual_probes: Option<u64> = None;
    if !rust_targets.is_empty() {
        // Probe workspace root manifests first and reuse their
        // `cargo metadata` result for every member manifest (no per-member
        // metadata subprocess). Non-workspace targets are still probed
        // individually.
        let mut workspace_indices: Vec<usize> = Vec::new();
        let mut other_indices: Vec<usize> = Vec::new();
        for (i, (_dir, manifest)) in rust_targets.iter().enumerate() {
            let is_workspace_root = fs::read_to_string(manifest)
                .map(|text| {
                    crate::access::record_manifest_read(
                        crate::access::ScanConsumer::Developer,
                        text.len() as u64,
                    );
                    text.lines()
                        .any(|line| line.trim_start().starts_with("[workspace"))
                })
                .unwrap_or(false);
            if is_workspace_root {
                workspace_indices.push(i);
            } else {
                other_indices.push(i);
            }
        }
        let probe_indices = |indices: &[usize], bases: &mut BTreeMap<PathBuf, RustBase>, probes: &mut u64| {
            if indices.is_empty() {
                return;
            }
            let workers = options.scan_concurrency.clamp(1, 4).min(indices.len());
            let next_index = AtomicUsize::new(0);
            let (tx, rx) = mpsc::channel::<(usize, RustBase)>();
            let base_ctx = crate::proc::capture_context();
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    let tx = tx.clone();
                    let targets_ref = &rust_targets;
                    let indices_ref = indices;
                    let next_ref = &next_index;
                    let worker_ctx = base_ctx.clone();
                    scope.spawn(move || loop {
                        if cancel() {
                            break;
                        }
                        let pos = next_ref.fetch_add(1, Ordering::Relaxed);
                        if pos >= indices_ref.len() {
                            break;
                        }
                        let i = indices_ref[pos];
                        let (dir, manifest) = &targets_ref[i];
                        let base = crate::access::with_consumer(
                            crate::access::ScanConsumer::Developer,
                            || {
                                crate::proc::with_process_context(worker_ctx.clone(), || {
                                    probe_project_cancellable(dir, manifest, Some(cancel))
                                })
                            },
                        );
                        if tx.send((i, base)).is_err() {
                            break;
                        }
                    });
                }
                drop(tx);
                for _ in 0..indices.len() {
                    match rx.recv_timeout(Duration::from_millis(100)) {
                        Ok((i, base)) => {
                            bases.insert(rust_targets[i].0.clone(), base);
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if cancel() {
                                break;
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            });
            *probes = probes.saturating_add(indices.len() as u64);
        };
        let mut probes = 0u64;
        probe_indices(&workspace_indices, &mut bases, &mut probes);
        // Map canonical manifest path -> target index for workspace reuse.
        let manifest_index: HashMap<PathBuf, usize> = rust_targets
            .iter()
            .enumerate()
            .map(|(i, (_, manifest))| (canon_path(manifest), i))
            .collect();
        let mut covered_by_workspace: HashSet<usize> = HashSet::new();
        for &wi in &workspace_indices {
            let root_base = bases.get(&rust_targets[wi].0).cloned();
            let Some(root_base) = root_base else { continue };
            if root_base.error.is_some() {
                continue;
            }
            for member_manifest in &root_base.member_manifests {
                let Some(&mi) = manifest_index.get(member_manifest) else {
                    continue;
                };
                if mi == wi || bases.contains_key(&rust_targets[mi].0) {
                    continue;
                }
                let (member_dir, _) = &rust_targets[mi];
                let mut member_base = root_base.clone();
                member_base.project_dir = member_dir.clone();
                member_base.manifest_path = rust_targets[mi].1.clone();
                bases.insert(member_dir.clone(), member_base);
                covered_by_workspace.insert(mi);
            }
        }
        let remaining: Vec<usize> = other_indices
            .iter()
            .copied()
            .filter(|i| !covered_by_workspace.contains(i))
            .collect();
        probe_indices(&remaining, &mut bases, &mut probes);
        actual_probes = Some(probes);
    }
    if cancel() {
        cancelled = true;
    }
    for (path, base) in &bases {
        if let Some(err) = &base.error {
            errors.record("metadata_failed", Some(path), err.clone());
            stats.metadata_failures += 1;
        }
    }
    stats.metadata_probes = actual_probes.unwrap_or(rust_targets.len() as u64);
    stats.metadata_ms = phase_start.elapsed().as_millis() as u64;
    if cancelled {
        stats.total_ms = started.elapsed().as_millis() as u64;
        stats.subprocess_commands = crate::proc::commands_executed() - commands_start;
        return empty_cancelled(errors, &stats, &authorized);
    }

    // Workspace members merge into their root project (if the root is in scope).
    let mut member_dirs: HashSet<PathBuf> = HashSet::new();
    let mut workspace_roots: HashSet<PathBuf> = HashSet::new();
    for (path, base) in &bases {
        if base.error.is_none()
            && base.workspace_root != *path
            && marks.contains_key(&base.workspace_root)
        {
            member_dirs.insert(path.clone());
            workspace_roots.insert(base.workspace_root.clone());
        }
    }
    let kept_paths: Vec<PathBuf> = marks
        .keys()
        .filter(|p| !member_dirs.contains(*p))
        .cloned()
        .collect();

    // ---- Phase 3: build size seeds ----
    let mut seeds: Vec<SizeSeed> = Vec::new();
    for path in &kept_paths {
        let mark = &marks[path];
        let kinds = ordered_kinds(&mark.kinds, mark.is_git);
        let base = bases.get(path);
        let mut build_prefixes: Vec<PathBuf> = Vec::new();
        if let Some(base) = base {
            for dir in [base.target_dir.as_ref(), base.build_dir.as_ref()]
                .into_iter()
                .flatten()
            {
                if let Ok(rel) = dir.strip_prefix(path) {
                    if !rel.as_os_str().is_empty() && !build_prefixes.contains(&rel.to_path_buf()) {
                        build_prefixes.push(rel.to_path_buf());
                    }
                }
            }
        }
        let nested_exclude: HashSet<PathBuf> = kept_paths
            .iter()
            .filter(|other| *other != path && other.starts_with(path))
            .cloned()
            .collect();
        seeds.push(SizeSeed {
            dir: path.clone(),
            kinds,
            is_git: mark.is_git,
            is_workspace: base.map(|b| b.is_workspace).unwrap_or(false)
                || workspace_roots.contains(path)
                || member_dirs.iter().any(|m| {
                    bases
                        .get(m)
                        .map(|b| b.workspace_root == *path)
                        .unwrap_or(false)
                }),
            build_prefixes,
            nested_exclude,
        });
    }

    // ---- Phase 4: parallel sizing (bounded by scan_concurrency) ----
    let phase_start = Instant::now();
    let workers = options.scan_concurrency.clamp(1, 4).min(seeds.len().max(1));
    // Global concurrency budget shared across the outer project workers and
    // each project's inner directory workers (no nested unbounded pooling).
    let total_budget = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 8);
    let inner_workers = (total_budget / workers.max(1)).clamp(1, 4);
    let size_entries = AtomicU64::new(0);
    let next_index = AtomicUsize::new(0);
    let mut sizes: Vec<Option<ProjectSize>> = vec![None; seeds.len()];
    if let Some(src) = source {
        let requests: Vec<ProjectSizeRequest> = seeds
            .iter()
            .map(|seed| ProjectSizeRequest {
                root: seed.dir.clone(),
                kinds: seed.kinds.clone(),
                build_prefixes: seed.build_prefixes.clone(),
                nested_exclude: seed.nested_exclude.clone(),
            })
            .collect();
        match src.size_projects(&requests, &policy, cancel) {
            Ok(results) => {
                for (idx, res) in results.into_iter().enumerate() {
                    if idx >= sizes.len() {
                        break;
                    }
                    let mut size = ProjectSize {
                        total: res.total,
                        build: res.build,
                        source: res.source,
                        deps: res.deps,
                        other: res.other,
                        activity_ms: res.activity_ms,
                        errors: ErrorCollector::default(),
                    };
                    for (kind, path, msg) in res.errors {
                        size.errors.record(&kind, Some(&path), msg);
                    }
                    errors.merge(&size.errors);
                    sizes[idx] = Some(size);
                }
                progress(ScanProgress {
                    phase: "sizing",
                    entries_scanned: discovery_entries,
                    projects_found: seeds.len() as u64,
                    candidates_found: 0,
                    permission_denied: errors.permission_denied,
                    errors_total: errors.total(),
                });
            }
            Err(e) => {
                // An inventory-backed source is authoritative: never fall
                // back to an independent filesystem sizing walk.
                errors.record("other", None, format!("共享清单项目统计失败：{e}"));
                stats.sizing_ms = phase_start.elapsed().as_millis() as u64;
                stats.total_ms = started.elapsed().as_millis() as u64;
                stats.subprocess_commands = crate::proc::commands_executed() - commands_start;
                return finish(
                    ScanState::Failed,
                    Vec::new(),
                    Vec::new(),
                    HashMap::new(),
                    errors,
                    &stats,
                    &authorized,
                );
            }
        }
    }
    if source.is_none() {
        let (tx, rx) = mpsc::channel::<(usize, ProjectSize)>();
        let size_ctx = crate::proc::capture_context();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let tx = tx.clone();
                let seeds_ref = &seeds;
                let policy_ref = &policy;
                let next_ref = &next_index;
                let entries_ref = &size_entries;
                let worker_ctx = size_ctx.clone();
                scope.spawn(move || loop {
                    if cancel() {
                        break;
                    }
                    let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= seeds_ref.len() {
                        break;
                    }
                    let result = crate::access::with_consumer(
                        crate::access::ScanConsumer::Developer,
                        || {
                            crate::proc::with_process_context(worker_ctx.clone(), || {
                                size_project(
                                    &seeds_ref[idx],
                                    policy_ref,
                                    cancel,
                                    entries_ref,
                                    inner_workers,
                                )
                            })
                        },
                    );
                    if tx.send((idx, result)).is_err() {
                        break;
                    }
                });
            }
            drop(tx);
            let mut last_progress = Instant::now();
            let mut cancelled_here = false;
            loop {
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok((idx, result)) => {
                        errors.merge(&result.errors);
                        sizes[idx] = Some(result);
                        if last_progress.elapsed() >= Duration::from_millis(100) {
                            last_progress = Instant::now();
                            progress(ScanProgress {
                                phase: "sizing",
                                entries_scanned: discovery_entries
                                    + size_entries.load(Ordering::Relaxed),
                                projects_found: seeds.len() as u64,
                                candidates_found: 0,
                                permission_denied: errors.permission_denied,
                                errors_total: errors.total(),
                            });
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if cancel() {
                            cancelled_here = true;
                        }
                        progress(ScanProgress {
                            phase: "sizing",
                            entries_scanned: discovery_entries + size_entries.load(Ordering::Relaxed),
                            projects_found: seeds.len() as u64,
                            candidates_found: 0,
                            permission_denied: errors.permission_denied,
                            errors_total: errors.total(),
                        });
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            if cancelled_here && cancel() {
                cancelled = true;
            }
        });
    }
    if cancel() {
        cancelled = true;
    }
    stats.sizing_ms = phase_start.elapsed().as_millis() as u64;
    stats.entries_sized = size_entries.load(Ordering::Relaxed);
    if cancelled {
        stats.total_ms = started.elapsed().as_millis() as u64;
        stats.subprocess_commands = crate::proc::commands_executed() - commands_start;
        return empty_cancelled(errors, &stats, &authorized);
    }
    for slot in sizes.iter_mut() {
        if slot.is_none() {
            *slot = Some(ProjectSize::default());
        }
    }
    let sizes: Vec<ProjectSize> = sizes.into_iter().flatten().collect();

    // ---- Phase 5: read-only worktree discovery (parallel over repositories) ----
    progress(ScanProgress {
        phase: "worktrees",
        entries_scanned: discovery_entries + size_entries.load(Ordering::Relaxed),
        projects_found: seeds.len() as u64,
        candidates_found: 0,
        permission_denied: errors.permission_denied,
        errors_total: errors.total(),
    });
    let phase_start = Instant::now();
    let mut wt_errors: Vec<String> = Vec::new();
    // For whole-disk scans the walk roots stay the visibility boundary so
    // linked worktrees are not misclassified as outside roots; authorization
    // is narrowed to discovered project/repository/worktree paths below.
    let whole_disk = roots.iter().any(|r| r == Path::new("/"));
    let wt_roots: Vec<PathBuf> = if options.discover_authorized_roots {
        roots
            .iter()
            .map(|r| {
                if r == Path::new("/") {
                    PathBuf::from("/Users")
                } else {
                    r.clone()
                }
            })
            .collect()
    } else {
        authorized.clone()
    };
    let raw_repos: Vec<RawRepo> = discover_worktrees_parallel(
        &repo_dirs,
        &wt_roots,
        &policy,
        &options.active_tasks,
        cancel,
        &mut wt_errors,
        3,
    );
    for msg in wt_errors {
        errors.record("other", None, msg);
    }
    if options.discover_authorized_roots {
        for repo in &raw_repos {
            for wt in &repo.worktrees {
                if wt.outside_roots || policy.is_excluded(&wt.path) {
                    continue;
                }
                if whole_disk
                    && !authorize_full_disk_worktree(&wt.path, options.home_dir.as_deref())
                {
                    continue;
                }
                if !authorized.contains(&wt.path) {
                    authorized.push(wt.path.clone());
                }
            }
        }
    }
    stats.worktrees_ms = phase_start.elapsed().as_millis() as u64;
    if cancel() {
        stats.total_ms = started.elapsed().as_millis() as u64;
        stats.subprocess_commands = crate::proc::commands_executed() - commands_start;
        return empty_cancelled(errors, &stats, &authorized);
    }

    // ---- Phase 6: parallel Rust/ecosystem analysis + project models ----
    progress(ScanProgress {
        phase: "analyzing",
        entries_scanned: discovery_entries + size_entries.load(Ordering::Relaxed),
        projects_found: seeds.len() as u64,
        candidates_found: 0,
        permission_denied: errors.permission_denied,
        errors_total: errors.total(),
    });
    let phase_start = Instant::now();
    let has_rust = !bases.is_empty();
    let cargo_ver = if has_rust {
        cargo_version_cancellable(Some(cancel)).unwrap_or_default()
    } else {
        String::new()
    };
    stats.metadata_probes += u64::from(has_rust);

    let cargo_verified = !cargo_ver.is_empty() && is_verified_cargo_version(&cargo_ver);
    let mut target_counts: HashMap<String, usize> = HashMap::new();
    let mut build_counts: HashMap<String, usize> = HashMap::new();
    for (path, base) in &bases {
        if base.error.is_some() || member_dirs.contains(path) {
            continue;
        }
        if let Some(t) = &base.target_dir {
            *target_counts.entry(display_path(t)).or_default() += 1;
        }
        if let Some(b) = &base.build_dir {
            *build_counts.entry(display_path(b)).or_default() += 1;
        }
    }
    // Batch node_modules Git tracking checks: one `git ls-files` per
    // repository instead of one subprocess per Node project (R9-092).
    let node_git_states: HashMap<PathBuf, NodeModulesGitState> = if let Some(src) = source {
        let dirs: Vec<PathBuf> = seeds
            .iter()
            .filter(|seed| {
                let facts = src.summary(&seed.dir.join("node_modules"));
                facts.kind == "dir" && facts.error.as_deref() != Some("symlink")
            })
            .map(|seed| seed.dir.clone())
            .collect();
        if dirs.is_empty() {
            HashMap::new()
        } else {
            crate::access::with_consumer(crate::access::ScanConsumer::Developer, || {
                node_modules_git_states_for_projects(&dirs, Some(cancel))
            })
        }
    } else {
        HashMap::new()
    };
    let refs = AnalyzeRefs {
        source,
        seeds: &seeds,
        sizes: &sizes,
        bases: &bases,
        target_counts: &target_counts,
        build_counts: &build_counts,
        policy: &policy,
        authorized: &authorized,
        options,
        cargo_ver: &cargo_ver,
        cargo_verified,
        node_git_states: &node_git_states,
    };
    let mut analyzed: Vec<Option<AnalyzedProject>> = (0..seeds.len()).map(|_| None).collect();
    if !seeds.is_empty() {
        let workers = options.scan_concurrency.clamp(1, 4).min(seeds.len());
        let next_index = AtomicUsize::new(0);
        let (tx, rx) = mpsc::channel::<AnalyzedProject>();
        let analyze_ctx = crate::proc::capture_context();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let tx = tx.clone();
                let refs_ref = &refs;
                let next_ref = &next_index;
                let worker_ctx = analyze_ctx.clone();
                scope.spawn(move || loop {
                    if cancel() {
                        break;
                    }
                    let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= refs_ref.seeds.len() {
                        break;
                    }
                    let result = crate::access::with_consumer(
                        crate::access::ScanConsumer::Developer,
                        || {
                            crate::proc::with_process_context(worker_ctx.clone(), || {
                                analyze_one(idx, refs_ref, cancel)
                            })
                        },
                    );
                    if tx.send(result).is_err() {
                        break;
                    }
                });
            }
            drop(tx);
            let mut last_progress = Instant::now();
            loop {
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(done) => {
                        observer(ScanPartialEvent::ProjectReady(Box::new(
                            done.project.clone(),
                        )));
                        let idx = done.idx;
                        analyzed[idx] = Some(done);
                        if last_progress.elapsed() >= Duration::from_millis(100) {
                            last_progress = Instant::now();
                            let ready = analyzed.iter().filter(|a| a.is_some()).count() as u64;
                            progress(ScanProgress {
                                phase: "analyzing",
                                entries_scanned: discovery_entries
                                    + size_entries.load(Ordering::Relaxed),
                                projects_found: ready,
                                candidates_found: 0,
                                permission_denied: errors.permission_denied,
                                errors_total: errors.total(),
                            });
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        progress(ScanProgress {
                            phase: "analyzing",
                            entries_scanned: discovery_entries
                                + size_entries.load(Ordering::Relaxed),
                            projects_found: analyzed.iter().filter(|a| a.is_some()).count() as u64,
                            candidates_found: 0,
                            permission_denied: errors.permission_denied,
                            errors_total: errors.total(),
                        });
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
    }
    if cancel() {
        cancelled = true;
    }
    stats.analysis_ms = phase_start.elapsed().as_millis() as u64;
    if cancelled {
        stats.total_ms = started.elapsed().as_millis() as u64;
        stats.subprocess_commands = crate::proc::commands_executed() - commands_start;
        return empty_cancelled(errors, &stats, &authorized);
    }

    let mut projects: Vec<Project> = Vec::new();
    let mut candidates: HashMap<String, Candidate> = HashMap::new();
    let mut asset_candidates: HashMap<String, AssetCandidate> = HashMap::new();
    for done in analyzed.into_iter().flatten() {
        errors.merge(&done.errors);
        for c in done.candidates {
            if candidates.contains_key(&c.id) {
                errors.record(
                    "other",
                    Some(Path::new(&c.unit_path)),
                    "重复的候选 ID，已跳过".to_string(),
                );
            } else {
                candidates.insert(c.id.clone(), c);
            }
        }
        for a in done.assets {
            if asset_candidates.contains_key(&a.id) {
                errors.record(
                    "other",
                    Some(Path::new(&a.path)),
                    "重复的资产候选 ID，已跳过".to_string(),
                );
            } else {
                asset_candidates.insert(a.id.clone(), a);
            }
        }
        projects.push(done.project);
    }

    // ---- Phase 6b: global development cache probing (read-only stats + allow-listed actions) ----
    let phase_start = Instant::now();
    let mut global_caches: Vec<GlobalCacheInfo> = Vec::new();
    if let Some(env) = &options.global_cache_env {
        let fs_source = crate::inventory_source::FsInventorySource;
        let (infos, global_assets) = crate::access::with_consumer(
            crate::access::ScanConsumer::Developer,
            || match source {
                Some(src) => crate::ecosystem::scan_global_caches_with_source(
                    env,
                    &policy,
                    options.keep_days,
                    options.now_ms,
                    cancel,
                    src,
                ),
                None => crate::ecosystem::scan_global_caches_with_source(
                    env,
                    &policy,
                    options.keep_days,
                    options.now_ms,
                    cancel,
                    &fs_source,
                ),
            },
        );
        for a in global_assets {
            asset_candidates.insert(a.id.clone(), a);
        }
        global_caches = infos;
    }
    stats.global_ms = phase_start.elapsed().as_millis() as u64;
    if cancel() {
        stats.total_ms = started.elapsed().as_millis() as u64;
        stats.subprocess_commands = crate::proc::commands_executed() - commands_start;
        return empty_cancelled(errors, &stats, &authorized);
    }

    // ---- Phase 7: attach worktree sizes / identity ----
    let phase_start = Instant::now();
    let mut regen_roots_by_project: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for asset in asset_candidates.values() {
        // Only strictly reproducible artifacts (no reinstall/network step)
        // qualify as regenerable for worktree-removal classification. Assets
        // such as node_modules / venv still use their own explicit cleanup
        // plan first, then the worktree is re-scanned.
        if asset.cleanable
            && !asset.requires_reinstall
            && !asset.requires_network
            && asset.scope == "project"
            && asset.command_action.is_none()
            && !asset.targets.is_empty()
        {
            if let Some(pid) = &asset.project_id {
                let entry = regen_roots_by_project.entry(pid.clone()).or_default();
                for t in &asset.targets {
                    entry.push(PathBuf::from(&t.path));
                }
            }
        }
    }
    for p in &projects {
        if let Some(rust) = &p.rust {
            if !rust.fully_regenerable_dirs.is_empty() {
                let entry = regen_roots_by_project.entry(p.id.clone()).or_default();
                for dir in &rust.fully_regenerable_dirs {
                    entry.push(PathBuf::from(dir));
                }
            }
        }
    }
    for roots_list in regen_roots_by_project.values_mut() {
        roots_list.sort();
        roots_list.dedup();
    }
    let worktrees = attach_worktrees(
        raw_repos,
        &mut projects,
        &options.active_tasks,
        &regen_roots_by_project,
    );
    stats.finalize_ms = phase_start.elapsed().as_millis() as u64;

    progress(ScanProgress {
        phase: "finalizing",
        entries_scanned: discovery_entries + size_entries.load(Ordering::Relaxed),
        projects_found: projects.len() as u64,
        candidates_found: candidates.len() as u64,
        permission_denied: errors.permission_denied,
        errors_total: errors.total(),
    });

    projects.sort_by(|a, b| a.path.cmp(&b.path));
    let mut assets: Vec<AssetView> = asset_candidates.values().map(|a| a.to_view()).collect();
    assets.sort_by(|a, b| {
        b.scope
            .cmp(&a.scope)
            .then_with(|| a.project_name.cmp(&b.project_name))
            .then_with(|| a.path.cmp(&b.path))
    });
    stats.total_ms = started.elapsed().as_millis() as u64;
    stats.subprocess_commands = crate::proc::commands_executed() - commands_start;
    let mut snap = finish(
        ScanState::Completed,
        projects,
        worktrees,
        candidates,
        errors,
        &stats,
        &authorized,
    );
    snap.asset_candidates = asset_candidates;
    snap.assets = assets;
    snap.global_caches = global_caches;
    snap
}
