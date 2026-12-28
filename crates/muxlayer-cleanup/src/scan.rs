//! Unified read-only development scan: multi-root discovery, project sizing,
//! Rust target analysis, read-only Git worktree analysis, and protection.
//!
//! One traversal pass discovers projects and Git repositories; a second pass
//! (bounded by `scan_concurrency`) aggregates allocated bytes per project with
//! hardlink dedupe and component classification (`source` / `build` / `deps` /
//! `other`). Nested child projects are excluded from parent totals so project
//! sums never double count. Cargo workspace members merge into the workspace
//! root. Scan never follows symlinks, never crosses filesystems, never runs
//! project scripts or hooks, and never writes to the scanned tree.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use walkdir::WalkDir;

use crate::ecosystem::{analyze_project_assets, scan_global_caches, GlobalCacheEnv};
use crate::protection::ProtectionPolicy;
use crate::rustmod::{
    analyze_rust, canon_path, cargo_version_cancellable, display_path, is_verified_cargo_version,
    path_within_roots, probe_project_cancellable, stable_id, AnalyzeContext, RustBase,
};
use crate::types::{
    AssetCandidate, AssetView, BuildState, Candidate, GlobalCacheInfo, Millis, Project,
    ProjectKind, ProjectStatus, ProtectionRule, ScanErrorSample, ScanErrors, ScanProgress,
    ScanSnapshot, ScanState, ScanTotals,
};
use crate::worktree::{attach_worktrees, discover_worktrees, RawRepo};

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub scan_id: String,
    pub generation: u64,
    pub roots: Vec<PathBuf>,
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

fn discover_root(
    root: &Path,
    policy: &ProtectionPolicy,
    cancel: &(dyn Fn() -> bool + Sync),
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
    let walker = WalkDir::new(root)
        .follow_links(false)
        .same_file_system(true)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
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
                    let parent_key = canon_path(parent);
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
                if DISCOVERY_PRUNE_DIRS.contains(&name.as_ref()) {
                    return false;
                }
                return true;
            }
            if file_type.is_file() {
                if let Some(kind) = marker_kind(name.as_ref()) {
                    if let Some(parent) = path.parent() {
                        let parent_key = canon_path(parent);
                        projects
                            .entry(parent_key)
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
            Ok(_) => {}
            Err(err) => {
                let kind = err.io_error().map(io_error_kind).unwrap_or("other");
                let path = err.path();
                out.errors.record(kind, path, format!("{err}"));
            }
        }
        if out.entries.is_multiple_of(128) && cancel() {
            out.cancelled = true;
            break;
        }
    }
    if cancel() {
        out.cancelled = true;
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

fn size_project(
    seed: &SizeSeed,
    policy: &ProtectionPolicy,
    cancel: &(dyn Fn() -> bool + Sync),
    entries: &AtomicU64,
) -> ProjectSize {
    let mut out = ProjectSize::default();
    let mut seen_inodes: HashSet<(u64, u64)> = HashSet::new();
    let walker = WalkDir::new(&seed.dir)
        .follow_links(false)
        .same_file_system(true)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            let path = entry.path();
            if policy.is_excluded(path) {
                return false;
            }
            if seed.nested_exclude.contains(path) {
                return false;
            }
            true
        });
    let mut count = 0u64;
    for result in walker {
        count += 1;
        if count.is_multiple_of(256) {
            entries.fetch_add(256, Ordering::Relaxed);
            if cancel() {
                break;
            }
        }
        let entry = match result {
            Ok(entry) => entry,
            Err(err) => {
                let kind = err.io_error().map(io_error_kind).unwrap_or("other");
                out.errors.record(kind, err.path(), format!("{err}"));
                continue;
            }
        };
        if entry.depth() == 0 {
            continue;
        }
        let file_type = entry.file_type();
        if file_type.is_symlink() {
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(err) => {
                let kind = err.io_error().map(io_error_kind).unwrap_or("other");
                out.errors
                    .record(kind, Some(entry.path()), format!("{err}"));
                continue;
            }
        };
        let key = (meta.dev(), meta.ino());
        if meta.nlink() > 1 && !seen_inodes.insert(key) {
            continue;
        }
        let allocated = meta.blocks().saturating_mul(512);
        let logical = meta.len();
        let rel = match entry.path().strip_prefix(&seed.dir) {
            Ok(rel) => rel,
            Err(_) => continue,
        };
        let first = rel
            .components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let is_build = BUILD_DIR_NAMES.contains(&first.as_str())
            || seed
                .build_prefixes
                .iter()
                .any(|p| rel_starts_with_prefix(rel, p));
        let is_deps = DEPS_DIR_NAMES.contains(&first.as_str());
        if is_build {
            out.build = out.build.saturating_add(allocated);
        } else if is_deps {
            out.deps = out.deps.saturating_add(allocated);
        } else if first == ".git" {
            out.other = out.other.saturating_add(allocated);
        } else {
            out.source = out.source.saturating_add(allocated);
            let ms = meta
                .mtime()
                .saturating_mul(1000)
                .saturating_add(meta.mtime_nsec() / 1_000_000);
            out.activity_ms = Some(out.activity_ms.map_or(ms, |cur| cur.max(ms)));
        }
        let _ = logical;
    }
    entries.fetch_add(count % 256, Ordering::Relaxed);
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

/// Run a full scan. The caller owns progress throttling (this function calls
/// `progress` on phase transitions and roughly every 100ms during sizing).
pub fn scan(
    options: &ScanOptions,
    cancel: &(dyn Fn() -> bool + Sync),
    progress: &mut dyn FnMut(ScanProgress),
) -> ScanSnapshot {
    let started = Instant::now();
    let mut errors = ErrorCollector::default();
    let roots = effective_roots(&options.roots);
    let policy = ProtectionPolicy::new(&options.user_rules, &options.extra_protected);
    let build_snapshot = |state: ScanState,
                          projects: Vec<Project>,
                          worktrees: Vec<crate::types::WorktreeInfo>,
                          candidates: HashMap<String, Candidate>,
                          errors: ErrorCollector| {
        let mut totals = ScanTotals::default();
        for p in &projects {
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
        totals.worktrees = worktrees.len();
        {
            let mut repos: HashSet<&str> = HashSet::new();
            for w in &worktrees {
                if !w.repository_id.is_empty() {
                    repos.insert(w.repository_id.as_str());
                }
                if w.is_main {
                    totals.main_worktrees += 1;
                } else {
                    totals.linked_worktrees += 1;
                    if matches!(w.integration, crate::types::IntegrationLevel::Integrated) {
                        totals.linked_integrated += 1;
                    }
                    if crate::worktree_remove::removal_item_from_info(w, &roots, &policy).is_ok() {
                        totals.linked_removable += 1;
                    }
                }
            }
            totals.repositories = repos.len();
        }
        let incomplete = errors.total() > 0;
        ScanSnapshot {
            scan_id: options.scan_id.clone(),
            generation: options.generation,
            created_at_ms: options.now_ms,
            duration_ms: started.elapsed().as_millis() as u64,
            state,
            roots: roots.iter().map(|r| display_path(r)).collect(),
            projects,
            worktrees,
            errors: errors.clone().into_scan_errors(),
            incomplete,
            totals,
            assets: Vec::new(),
            global_caches: Vec::new(),
            candidates,
            asset_candidates: HashMap::new(),
            authorized_roots: roots.clone(),
        }
    };

    let mut discovery_entries = 0u64;
    let mut marks: BTreeMap<PathBuf, FoundMark> = BTreeMap::new();
    let mut repo_dirs: Vec<PathBuf> = Vec::new();
    let mut cancelled = false;

    // ---- Phase 1: discovery ----
    for root in &roots {
        if cancel() {
            cancelled = true;
            break;
        }
        let found = discover_root(root, &policy, cancel);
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
    if cancelled {
        return build_snapshot(
            ScanState::Cancelled,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            errors,
        );
    }

    // ---- Phase 2: Rust metadata probes ----
    progress(ScanProgress {
        phase: "inspecting",
        entries_scanned: discovery_entries,
        projects_found: marks.len() as u64,
        candidates_found: 0,
        permission_denied: errors.permission_denied,
        errors_total: errors.total(),
    });
    let mut bases: BTreeMap<PathBuf, RustBase> = BTreeMap::new();
    for (path, mark) in &marks {
        if cancel() {
            cancelled = true;
            break;
        }
        if mark.kinds.contains("rust") {
            let manifest = path.join("Cargo.toml");
            let base = probe_project_cancellable(path, &manifest, Some(cancel));
            if let Some(err) = &base.error {
                errors.record("metadata_failed", Some(path), err.clone());
            }
            bases.insert(path.clone(), base);
        }
    }
    if cancelled {
        return build_snapshot(
            ScanState::Cancelled,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            errors,
        );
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
    let mut seed_roots: Vec<PathBuf> = Vec::new();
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
        let root = roots
            .iter()
            .filter(|r| path_within_roots(path, std::slice::from_ref(*r)))
            .max_by_key(|r| r.components().count())
            .cloned()
            .unwrap_or_else(|| roots.first().cloned().unwrap_or_default());
        seed_roots.push(root);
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
    let workers = options.scan_concurrency.clamp(1, 4).min(seeds.len().max(1));
    let size_entries = AtomicU64::new(0);
    let next_index = AtomicUsize::new(0);
    let mut sizes: Vec<Option<ProjectSize>> = vec![None; seeds.len()];
    let (tx, rx) = mpsc::channel::<(usize, ProjectSize)>();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let tx = tx.clone();
            let seeds_ref = &seeds;
            let policy_ref = &policy;
            let next_ref = &next_index;
            let entries_ref = &size_entries;
            scope.spawn(move || loop {
                if cancel() {
                    break;
                }
                let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                if idx >= seeds_ref.len() {
                    break;
                }
                let result = size_project(&seeds_ref[idx], policy_ref, cancel, entries_ref);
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
    if cancel() {
        cancelled = true;
    }
    if cancelled {
        return build_snapshot(
            ScanState::Cancelled,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            errors,
        );
    }
    // In case a worker was cancelled mid-way, any missing sizes become empty.
    for slot in sizes.iter_mut() {
        if slot.is_none() {
            *slot = Some(ProjectSize::default());
        }
    }

    // ---- Phase 5: read-only worktree discovery ----
    progress(ScanProgress {
        phase: "worktrees",
        entries_scanned: discovery_entries + size_entries.load(Ordering::Relaxed),
        projects_found: seeds.len() as u64,
        candidates_found: 0,
        permission_denied: errors.permission_denied,
        errors_total: errors.total(),
    });
    let mut wt_errors: Vec<String> = Vec::new();
    let raw_repos: Vec<RawRepo> = discover_worktrees(
        &repo_dirs,
        &roots,
        &policy,
        &options.active_tasks,
        cancel,
        &mut wt_errors,
    );
    for msg in wt_errors {
        errors.record("other", None, msg);
    }
    if cancel() {
        return build_snapshot(
            ScanState::Cancelled,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            errors,
        );
    }

    // ---- Phase 6: Rust analysis + project models ----
    let has_rust = !bases.is_empty();
    let cargo_ver = if has_rust {
        cargo_version_cancellable(Some(cancel)).unwrap_or_default()
    } else {
        String::new()
    };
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

    let mut projects: Vec<Project> = Vec::new();
    let mut candidates: HashMap<String, Candidate> = HashMap::new();
    let mut asset_candidates: HashMap<String, AssetCandidate> = HashMap::new();
    let mut global_caches: Vec<GlobalCacheInfo> = Vec::new();
    for (idx, seed) in seeds.iter().enumerate() {
        if cancel() {
            cancelled = true;
            break;
        }
        let size = sizes[idx].take().unwrap_or_default();
        let kinds = seed.kinds.clone();
        let primary = kinds.first().copied().unwrap_or(ProjectKind::Other);
        let base = bases.get(&seed.dir);
        let mut project = Project {
            id: stable_id("d", seed.dir.as_os_str().as_encoded_bytes()),
            name: seed
                .dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| display_path(&seed.dir)),
            path: display_path(&seed.dir),
            root: display_path(&seed_roots[idx]),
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
        let mut status_reasons: Vec<String> = Vec::new();
        if size.errors.total() > 0 {
            status_reasons.push("部分目录无法访问，占用统计可能不完整".to_string());
        }
        if let Some(base) = base {
            let shared = base
                .target_dir
                .as_ref()
                .map(|t| target_counts.get(&display_path(t)).copied().unwrap_or(0) > 1)
                .unwrap_or(false)
                || base
                    .build_dir
                    .as_ref()
                    .map(|b| build_counts.get(&display_path(b)).copied().unwrap_or(0) > 1)
                    .unwrap_or(false);
            let ctx = AnalyzeContext {
                project_id: &project.id,
                project_name: &project.name,
                root: &seed_roots[idx],
                policy: &policy,
                authorized_roots: &roots,
                shared,
                keep_days: options.keep_days,
                now_ms: options.now_ms,
                cargo_version: &cargo_ver,
                cargo_verified,
            };
            let (analysis, cands, profile_assets) = analyze_rust(base, &ctx);
            project.cleanable_bytes = analysis
                .cleanable_bytes
                .saturating_add(analysis.profile_cleanable_bytes);
            project.cleanable_count = analysis.cleanable_count + analysis.profile_cleanable_count;
            for c in cands {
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
            for a in profile_assets {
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
            if let Some(reason) = policy.is_protected(&seed.dir) {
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
                .find(|pr| policy.is_protected(Path::new(&pr.dir)).is_some())
            {
                let reason = policy
                    .is_protected(Path::new(&prof.dir))
                    .unwrap_or_default();
                project
                    .protected_reasons
                    .push(format!("构建目录命中保护规则：{reason}"));
            } else if let Some(prof) = analysis
                .profiles
                .iter()
                .find(|pr| policy.is_excluded(Path::new(&pr.dir)))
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
                for r in &analysis.build_state_reasons {
                    if r.contains("Cargo 版本") {
                        status_reasons.push(r.clone());
                    }
                }
                status = ProjectStatus::Unknown;
            } else if analysis.build_state == BuildState::Unknown {
                for r in &analysis.build_state_reasons {
                    if r.contains("构建锁") {
                        status_reasons.push(r.clone());
                    }
                }
                status = ProjectStatus::Unknown;
            } else if analysis.cleanable_count + analysis.profile_cleanable_count > 0 {
                status = ProjectStatus::Cleanable;
            }
            project.rust = Some(analysis);
            project.status = status;
        } else {
            if let Some(reason) = policy.is_protected(&seed.dir) {
                project
                    .protected_reasons
                    .push(format!("项目命中保护规则：{reason}"));
                project.status = ProjectStatus::Protected;
            }
        }
        // Ecosystem assets are discovered for every project (Node / Python /
        // Swift / Electron). Rust profile assets were already added above.
        let nested_list: Vec<PathBuf> = seed.nested_exclude.iter().cloned().collect();
        let eco_assets = analyze_project_assets(
            &project.id,
            &project.name,
            &seed.dir,
            &seed_roots[idx],
            &project.kinds,
            &nested_list,
            &policy,
            &roots,
            options.keep_days,
            options.now_ms,
        );
        let mut any_eco_cleanable = false;
        for a in eco_assets {
            if a.cleanable {
                any_eco_cleanable = true;
                project.cleanable_bytes =
                    project.cleanable_bytes.saturating_add(a.reclaimable_bytes);
                project.cleanable_count += 1;
            } else if let Some(first) = a.reasons.first() {
                if !project.protected_reasons.iter().any(|r| r == first) {
                    project
                        .protected_reasons
                        .push(format!("{}：{}", a.display_name, first));
                }
            }
            asset_candidates.entry(a.id.clone()).or_insert(a);
        }
        if base.is_none() && project.status != ProjectStatus::Protected {
            if any_eco_cleanable {
                project.status = ProjectStatus::Cleanable;
            } else {
                status_reasons
                    .push("未发现可自动清理的项目级产物（或归属/状态未确认）".to_string());
                project.status = ProjectStatus::Idle;
            }
        } else if base.is_some() && any_eco_cleanable && project.status == ProjectStatus::Idle {
            project.status = ProjectStatus::Cleanable;
        }
        project.status_reasons = status_reasons;
        project.protected_bytes = project.build_bytes.saturating_sub(project.cleanable_bytes);
        projects.push(project);
    }
    if cancelled {
        return build_snapshot(
            ScanState::Cancelled,
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            errors,
        );
    }

    // ---- Phase 6b: global development cache probing (read-only stats + allow-listed actions) ----
    if let Some(env) = &options.global_cache_env {
        let (infos, global_assets) =
            scan_global_caches(env, &policy, options.keep_days, options.now_ms);
        for a in global_assets {
            asset_candidates.insert(a.id.clone(), a);
        }
        global_caches = infos;
    }

    // ---- Phase 7: attach worktree sizes / identity ----
    let mut regen_roots_by_project: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for asset in asset_candidates.values() {
        if asset.cleanable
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
        &policy,
        &roots,
        &options.active_tasks,
        &regen_roots_by_project,
    );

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
    let mut snap = build_snapshot(
        ScanState::Completed,
        projects,
        worktrees,
        candidates,
        errors,
    );
    snap.asset_candidates = asset_candidates;
    snap.assets = assets;
    snap.global_caches = global_caches;
    snap
}
