//! Streaming provisional preview accumulated while a full inventory index
//! build is still running (R9 Batch A Final v2 / A3.1).
//!
//! The accumulator observes the same `DirScanEntry` stream that is written to
//! SQLite. It never touches the filesystem, never creates cleanup candidates
//! and keeps bounded state (top-N files, bounded top-level directory map,
//! bounded project/marker sample, fixed cache categories) so a multi-million
//! file scan can publish live previews with minimal extra memory and CPU.
//!
//! Results are explicitly labelled `state = "provisional"`: they come from a
//! partial walk and MUST NOT be used to build cleanup plans or authorize any
//! destructive operation.

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap};
use std::ffi::OsStr;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use muxlayer_cleanup::inventory::{DirScanEntry, EntryKind};

pub const PREVIEW_TOP_DIRS: usize = 20;
pub const PREVIEW_TOP_FILES: usize = 20;
pub const PREVIEW_PROJECTS: usize = 20;

const MAX_TOP_DIR_KEYS: usize = 4096;
const MAX_TRACKED_FILES: usize = 50;
const MAX_TRACKED_PROJECTS: usize = 50_000;
const MAX_CACHE_DIR_KEYS: usize = 16_384;

/// Marker files/directories used only for the provisional "project discovered"
/// preview. These are hints for the UI; authoritative project analysis happens
/// in the developer module after the index is published.
const PROJECT_MARKERS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "Package.swift",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "CMakeLists.txt",
    "Podfile",
    ".git",
];

/// Directory names that identify well-known build/cache trees. Mapping is
/// intentionally conservative; the preview only reports observed bytes under
/// these directories and never marks them cleanable.
const CACHE_DIR_NAMES: &[(&str, &str)] = &[
    ("node_modules", "node_modules"),
    ("target", "rust_target"),
    ("DerivedData", "derived_data"),
    (".gradle", "gradle"),
    (".npm", "package_manager"),
    (".pnpm-store", "package_manager"),
    (".yarn", "package_manager"),
    (".cache", "generic_cache"),
    ("Caches", "generic_cache"),
    ("Cache", "generic_cache"),
    ("__pycache__", "python_cache"),
    (".venv", "python_cache"),
    ("venv", "python_cache"),
    (".next", "build_output"),
    (".nuxt", "build_output"),
    ("build", "build_output"),
    ("dist", "build_output"),
    ("tmp", "temp"),
    ("Temp", "temp"),
    ("logs", "logs"),
    ("Logs", "logs"),
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewDirectory {
    pub path: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub dirs: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFile {
    pub path: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub modified_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewProject {
    pub path: String,
    pub markers: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreviewCategory {
    pub key: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
}

/// Bounded, read-only snapshot of what the current scan has discovered so far.
/// `state` is always `"provisional"` for values produced before publication.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProvisionalPreview {
    pub scope: String,
    pub state: String,
    pub sequence: u64,
    pub updated_at_ms: i64,
    pub elapsed_ms: u64,
    pub entries: u64,
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub other: u64,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub unknown_files: u64,
    pub permission_denied: u64,
    pub top_directories: Vec<PreviewDirectory>,
    pub top_files: Vec<PreviewFile>,
    pub project_count: u64,
    pub project_count_capped: bool,
    pub projects: Vec<PreviewProject>,
    pub cache_categories: Vec<PreviewCategory>,
}

#[derive(Debug, Clone, Default)]
struct DirAgg {
    path: String,
    allocated: u64,
    logical: u64,
    files: u64,
    dirs: u64,
}

#[derive(Debug, Clone, Eq, PartialEq)]
struct TopFile {
    allocated: u64,
    logical: u64,
    path: String,
    modified_ms: Option<i64>,
}

impl Ord for TopFile {
    fn cmp(&self, other: &Self) -> Ordering {
        self.allocated
            .cmp(&other.allocated)
            .then_with(|| self.logical.cmp(&other.logical))
            .then_with(|| self.path.cmp(&other.path))
    }
}

impl PartialOrd for TopFile {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone)]
struct CategoryStats {
    key: &'static str,
    allocated: u64,
    logical: u64,
    files: u64,
}

#[derive(Debug, Clone)]
struct CacheDirMatch {
    name_key: &'static str,
}

pub struct PreviewAccumulator {
    root_bytes: Vec<u8>,
    root_display: String,
    entries: u64,
    files: u64,
    dirs: u64,
    symlinks: u64,
    other: u64,
    logical_bytes: u64,
    allocated_bytes: u64,
    unknown_files: u64,
    top_dirs: HashMap<Vec<u8>, DirAgg>,
    top_dir_overflow: u64,
    top_files: BinaryHeap<Reverse<TopFile>>,
    projects: HashMap<Vec<u8>, Vec<&'static str>>,
    projects_capped: bool,
    cache_dirs: HashMap<Vec<u8>, CacheDirMatch>,
    cache_categories: Vec<CategoryStats>,
}

impl PreviewAccumulator {
    pub fn new(root: &Path) -> Self {
        let raw = root.as_os_str().as_encoded_bytes();
        let mut root_bytes = raw.to_vec();
        while root_bytes.len() > 1 && is_sep(root_bytes[root_bytes.len() - 1]) {
            root_bytes.pop();
        }
        Self {
            root_bytes,
            root_display: root.to_string_lossy().into_owned(),
            entries: 0,
            files: 0,
            dirs: 0,
            symlinks: 0,
            other: 0,
            logical_bytes: 0,
            allocated_bytes: 0,
            unknown_files: 0,
            top_dirs: HashMap::new(),
            top_dir_overflow: 0,
            top_files: BinaryHeap::with_capacity(MAX_TRACKED_FILES + 1),
            projects: HashMap::new(),
            projects_capped: false,
            cache_dirs: HashMap::new(),
            cache_categories: CACHE_DIR_NAMES
                .iter()
                .map(|(_, key)| CategoryStats {
                    key,
                    allocated: 0,
                    logical: 0,
                    files: 0,
                })
                .collect(),
        }
    }

    /// Observe all entries of one directory batch. `parent_path` is the
    /// directory being enumerated, so the top-level bucket and cache ancestor
    /// lookup are computed once per batch.
    pub fn observe_batch(&mut self, parent_path: &Path, entries: &[DirScanEntry]) {
        if entries.is_empty() {
            return;
        }
        let parent_bytes = parent_path.as_os_str().as_encoded_bytes();
        let Some(top_key) = self.top_key(parent_bytes) else {
            return;
        };
        let parent_in_cache = self
            .cache_category_index(parent_bytes)
            .or_else(|| self.cache_index_for_component(parent_bytes));
        let parent_is_root = top_key.is_empty();
        for entry in entries {
            self.observe_one(
                parent_path,
                parent_bytes,
                top_key,
                parent_in_cache,
                parent_is_root,
                entry,
            );
        }
    }

    fn observe_one(
        &mut self,
        parent_path: &Path,
        parent_bytes: &[u8],
        top_key: &[u8],
        parent_in_cache: Option<usize>,
        parent_is_root: bool,
        entry: &DirScanEntry,
    ) {
        self.entries = self.entries.saturating_add(1);
        let name_bytes = entry.name.as_encoded_bytes();
        match entry.kind {
            EntryKind::Dir => {
                self.dirs = self.dirs.saturating_add(1);
                // Count the directory under its own top-level bucket when it
                // is a direct child of the scan root.
                if parent_is_root {
                    if let Some(agg) = self.ensure_top_bucket_for(name_bytes) {
                        agg.dirs = agg.dirs.saturating_add(1);
                    } else {
                        self.top_dir_overflow = self.top_dir_overflow.saturating_add(1);
                    }
                } else if let Some(agg) = self.ensure_top_bucket_for(top_key) {
                    agg.dirs = agg.dirs.saturating_add(1);
                } else {
                    self.top_dir_overflow = self.top_dir_overflow.saturating_add(1);
                }
                if let Some((_, key)) = CACHE_DIR_NAMES
                    .iter()
                    .find(|(name, _)| entry.name.as_encoded_bytes() == name.as_bytes())
                {
                    if self.cache_dirs.len() < MAX_CACHE_DIR_KEYS {
                        let mut child =
                            Vec::with_capacity(parent_bytes.len() + 1 + name_bytes.len());
                        child.extend_from_slice(parent_bytes);
                        child.push(b'/');
                        child.extend_from_slice(name_bytes);
                        self.cache_dirs
                            .insert(child, CacheDirMatch { name_key: key });
                    }
                }
                // `.git` directories mark a project root for the preview.
                if entry.name.as_encoded_bytes() == b".git" && parent_in_cache.is_none() {
                    self.record_project(parent_bytes, ".git");
                }
            }
            EntryKind::File => {
                self.files = self.files.saturating_add(1);
                let logical = entry.logical_bytes;
                let allocated = if entry.allocated_known {
                    entry.allocated_bytes
                } else {
                    self.unknown_files = self.unknown_files.saturating_add(1);
                    0
                };
                self.logical_bytes = self.logical_bytes.saturating_add(logical);
                self.allocated_bytes = self.allocated_bytes.saturating_add(allocated);
                if !entry.nlink_known || entry.nlink == 0 || !entry.identity_known {
                    self.unknown_files = self.unknown_files.saturating_add(1);
                }
                let agg = self.ensure_top_bucket_for(top_key);
                if let Some(agg) = agg {
                    agg.allocated = agg.allocated.saturating_add(allocated);
                    agg.logical = agg.logical.saturating_add(logical);
                    agg.files = agg.files.saturating_add(1);
                } else if self.top_dirs.len() >= MAX_TOP_DIR_KEYS {
                    self.top_dir_overflow = self.top_dir_overflow.saturating_add(1);
                }
                if let Some(cat_idx) =
                    parent_in_cache.or_else(|| self.cache_category_index(parent_bytes))
                {
                    let cat = &mut self.cache_categories[cat_idx];
                    cat.allocated = cat.allocated.saturating_add(allocated);
                    cat.logical = cat.logical.saturating_add(logical);
                    cat.files = cat.files.saturating_add(1);
                }
                self.consider_top_file(parent_path, entry, logical, allocated);
                if let Some(marker) = marker_for(name_bytes) {
                    if parent_in_cache.is_none() {
                        self.record_project(parent_bytes, marker);
                    }
                }
            }
            EntryKind::Symlink => {
                self.symlinks = self.symlinks.saturating_add(1);
            }
            EntryKind::Other => {
                self.other = self.other.saturating_add(1);
            }
        }
    }

    fn ensure_top_bucket_for(&mut self, key: &[u8]) -> Option<&mut DirAgg> {
        if !self.top_dirs.contains_key(key) {
            if self.top_dirs.len() >= MAX_TOP_DIR_KEYS {
                return None;
            }
            let path = if key.is_empty() {
                self.root_display.clone()
            } else {
                let root = self.root_display.trim_end_matches('/');
                let name = String::from_utf8_lossy(key);
                format!("{root}/{name}")
            };
            self.top_dirs.insert(
                key.to_vec(),
                DirAgg {
                    path,
                    ..Default::default()
                },
            );
        }
        self.top_dirs.get_mut(key)
    }

    fn consider_top_file(
        &mut self,
        parent_path: &Path,
        entry: &DirScanEntry,
        logical: u64,
        allocated: u64,
    ) {
        let key = (allocated, logical);
        let heap = &mut self.top_files;
        if heap.len() >= MAX_TRACKED_FILES {
            if let Some(Reverse(min)) = heap.peek() {
                // Compare without allocating a path for entries that cannot
                // enter the bounded top list.
                if (min.allocated, min.logical) >= key {
                    return;
                }
            }
        }
        let modified_ms = entry.mtime_ns.map(|ns| ns.div_euclid(1_000_000));
        let item = TopFile {
            allocated,
            logical,
            path: join_display(parent_path, &entry.name),
            modified_ms,
        };
        if heap.len() < MAX_TRACKED_FILES {
            heap.push(Reverse(item));
        } else if let Some(mut min) = heap.peek_mut() {
            if min.0 < item {
                *min = Reverse(item);
            }
        }
    }

    fn record_project(&mut self, parent_bytes: &[u8], marker: &'static str) {
        if let Some(markers) = self.projects.get_mut(parent_bytes) {
            if !markers.contains(&marker) {
                markers.push(marker);
            }
            return;
        }
        if self.projects.len() >= MAX_TRACKED_PROJECTS {
            self.projects_capped = true;
            return;
        }
        self.projects.insert(parent_bytes.to_vec(), vec![marker]);
    }

    /// Returns the first path component below the scan root, or an empty
    /// slice for the root itself. `None` when the path is outside the root.
    fn top_key<'a>(&self, parent_bytes: &'a [u8]) -> Option<&'a [u8]> {
        if parent_bytes.len() < self.root_bytes.len() {
            return None;
        }
        if !parent_bytes.starts_with(&self.root_bytes) {
            return None;
        }
        let rest: &[u8] = if self.root_bytes == b"/" {
            &parent_bytes[1..]
        } else {
            let r = &parent_bytes[self.root_bytes.len()..];
            if !r.is_empty() && !is_sep(r[0]) {
                return None;
            }
            if r.is_empty() {
                r
            } else {
                &r[1..]
            }
        };
        if rest.is_empty() {
            return Some(&[]);
        }
        match rest.iter().position(|&b| is_sep(b)) {
            Some(pos) => Some(&rest[..pos]),
            None => Some(rest),
        }
    }

    /// Classify files whose parent directory itself is a well-known cache
    /// directory even before that directory was registered through a `Dir`
    /// entry (batches from parallel walkers may arrive out of order).
    fn cache_index_for_component(&self, parent_bytes: &[u8]) -> Option<usize> {
        let name = parent_bytes
            .rsplit(|&b| is_sep(b))
            .next()
            .filter(|n| !n.is_empty())?;
        let (_, key) = CACHE_DIR_NAMES
            .iter()
            .find(|(dir, _)| name == dir.as_bytes())?;
        self.cache_categories.iter().position(|c| c.key == *key)
    }

    fn cache_category_index(&self, parent_bytes: &[u8]) -> Option<usize> {
        if self.cache_dirs.is_empty() {
            return None;
        }
        let mut end = parent_bytes.len();
        let min_len = self.root_bytes.len();
        loop {
            if let Some(hit) = self.cache_dirs.get(&parent_bytes[..end]) {
                return self
                    .cache_categories
                    .iter()
                    .position(|c| c.key == hit.name_key);
            }
            if end <= min_len {
                return None;
            }
            // Move to the parent directory boundary.
            match parent_bytes[..end].iter().rposition(|&b| is_sep(b)) {
                Some(pos) if pos >= min_len => end = pos,
                _ => return None,
            }
        }
    }

    /// Produce a bounded serialisable snapshot. Never generates candidates or
    /// grants cleanup authority; the state is always `"provisional"`.
    pub fn snapshot(
        &self,
        scope: &str,
        sequence: u64,
        elapsed_ms: u64,
        permission_denied: u64,
    ) -> ProvisionalPreview {
        let mut top_directories: Vec<PreviewDirectory> = self
            .top_dirs
            .values()
            .filter(|d| d.allocated > 0 || d.logical > 0 || d.files > 0 || d.dirs > 0)
            .map(|d| PreviewDirectory {
                path: d.path.clone(),
                allocated_bytes: d.allocated,
                logical_bytes: d.logical,
                files: d.files,
                dirs: d.dirs,
            })
            .collect();
        top_directories.sort_by(|a, b| {
            b.allocated_bytes
                .cmp(&a.allocated_bytes)
                .then_with(|| b.logical_bytes.cmp(&a.logical_bytes))
                .then_with(|| a.path.cmp(&b.path))
        });
        top_directories.truncate(PREVIEW_TOP_DIRS);

        let mut top_files: Vec<TopFile> = self.top_files.iter().map(|r| r.0.clone()).collect();
        top_files.sort_by(|a, b| b.cmp(a));
        top_files.truncate(PREVIEW_TOP_FILES);
        let top_files = top_files
            .into_iter()
            .map(|f| PreviewFile {
                path: f.path,
                allocated_bytes: f.allocated,
                logical_bytes: f.logical,
                modified_ms: f.modified_ms,
            })
            .collect();

        let mut projects: Vec<PreviewProject> = self
            .projects
            .iter()
            .map(|(bytes, markers)| {
                let mut markers: Vec<String> = markers.iter().map(|m| m.to_string()).collect();
                markers.sort();
                PreviewProject {
                    path: String::from_utf8_lossy(bytes).into_owned(),
                    markers,
                }
            })
            .collect();
        projects.sort_by(|a, b| a.path.cmp(&b.path));
        let total_projects = projects.len() as u64;
        projects.truncate(PREVIEW_PROJECTS);

        let mut cache_categories: Vec<PreviewCategory> = self
            .cache_categories
            .iter()
            .filter(|c| c.files > 0 || c.allocated > 0 || c.logical > 0)
            .map(|c| PreviewCategory {
                key: c.key.to_string(),
                allocated_bytes: c.allocated,
                logical_bytes: c.logical,
                files: c.files,
            })
            .collect();
        cache_categories.sort_by(|a, b| {
            b.allocated_bytes
                .cmp(&a.allocated_bytes)
                .then_with(|| a.key.cmp(&b.key))
        });

        let updated_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);

        ProvisionalPreview {
            scope: scope.to_string(),
            state: "provisional".to_string(),
            sequence,
            updated_at_ms,
            elapsed_ms,
            entries: self.entries,
            files: self.files,
            dirs: self.dirs,
            symlinks: self.symlinks,
            other: self.other,
            logical_bytes: self.logical_bytes,
            allocated_bytes: self.allocated_bytes,
            unknown_files: self.unknown_files,
            permission_denied,
            top_directories,
            top_files,
            project_count: total_projects,
            project_count_capped: self.projects_capped,
            projects,
            cache_categories,
        }
    }
}

fn marker_for(name: &[u8]) -> Option<&'static str> {
    PROJECT_MARKERS
        .iter()
        .find(|m| name == m.as_bytes())
        .copied()
}

fn join_display(parent: &Path, name: &OsStr) -> String {
    let mut path = parent.to_path_buf();
    path.push(name);
    path.to_string_lossy().into_owned()
}

fn is_sep(b: u8) -> bool {
    b == b'/' || b == b'\\'
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn entry(name: &str, kind: EntryKind, logical: u64, allocated: u64) -> DirScanEntry {
        DirScanEntry {
            name: OsString::from(name),
            kind,
            dev: 1,
            ino: 1,
            ino_hi: 0,
            identity_known: true,
            nlink: 1,
            nlink_known: true,
            logical_bytes: logical,
            allocated_bytes: allocated,
            allocated_known: true,
            mtime_ns: Some(1_700_000_000_000_000_000),
            ctime_ns: Some(1_700_000_000_000_000_000),
            flags: 0,
            dataless: false,
            clone_id: 0,
            clone_known: false,
            clone_ref_count: 0,
            ext_flags: 0,
        }
    }

    #[test]
    fn accumulator_reports_real_counts_top_items_and_projects() {
        let root = Path::new("/scan");
        let mut acc = PreviewAccumulator::new(root);
        let files = vec![
            entry("small.bin", EntryKind::File, 100, 4096),
            entry("big.bin", EntryKind::File, 9_000_000, 9_003_776),
            entry("Cargo.toml", EntryKind::File, 200, 4096),
            entry("notes.txt", EntryKind::File, 50, 4096),
        ];
        let sub = vec![
            entry("node_modules", EntryKind::Dir, 0, 0),
            entry(".git", EntryKind::Dir, 0, 0),
            entry("package.json", EntryKind::File, 300, 4096),
        ];
        acc.observe_batch(root, &files);
        acc.observe_batch(Path::new("/scan/projectA"), &sub);
        let dep = vec![
            entry("pkg.js", EntryKind::File, 5_000_000, 5_001_216),
            entry("pkg2.js", EntryKind::File, 1_000, 4096),
        ];
        acc.observe_batch(Path::new("/scan/projectA/node_modules"), &dep);

        let snap = acc.snapshot("scope-fp", 3, 42, 2);
        assert_eq!(snap.state, "provisional");
        assert_eq!(snap.sequence, 3);
        assert_eq!(snap.permission_denied, 2);
        assert_eq!(snap.files, 7);
        assert_eq!(snap.dirs, 2);
        assert_eq!(snap.entries, 9);
        assert_eq!(
            snap.logical_bytes,
            100 + 9_000_000 + 200 + 50 + 300 + 5_000_000 + 1_000
        );
        assert_eq!(snap.top_files.len(), 7);
        assert_eq!(snap.top_files[0].path, "/scan/big.bin");
        assert!(snap.top_files[1].path.ends_with("node_modules/pkg.js"));
        assert_eq!(snap.project_count, 2);
        assert!(snap
            .projects
            .iter()
            .any(|p| p.path == "/scan" && p.markers == vec!["Cargo.toml"]));
        assert!(snap.projects.iter().any(|p| p.path == "/scan/projectA"
            && p.markers.contains(&".git".to_string())
            && p.markers.contains(&"package.json".to_string())));
        let node: Vec<&PreviewCategory> = snap
            .cache_categories
            .iter()
            .filter(|c| c.key == "node_modules")
            .collect();
        assert_eq!(node.len(), 1);
        assert_eq!(node[0].files, 2);
        assert_eq!(node[0].allocated_bytes, 5_001_216 + 4096);
        assert_eq!(snap.top_directories.len(), 2);
        assert_eq!(snap.top_directories[0].path, "/scan");
        assert_eq!(snap.top_directories[1].path, "/scan/projectA");
    }

    #[test]
    fn zero_entries_produces_an_honest_empty_preview() {
        let acc = PreviewAccumulator::new(Path::new("/scan"));
        let snap = acc.snapshot("scope-fp", 0, 5, 0);
        assert_eq!(snap.state, "provisional");
        assert_eq!(snap.entries, 0);
        assert_eq!(snap.files, 0);
        assert!(snap.top_directories.is_empty());
        assert!(snap.top_files.is_empty());
        assert!(snap.projects.is_empty());
        assert!(snap.cache_categories.is_empty());
    }

    #[test]
    fn top_files_are_bounded_to_limit() {
        let root = Path::new("/scan");
        let mut acc = PreviewAccumulator::new(root);
        for i in 0..200u64 {
            let batch = vec![entry(
                &format!("f{i}.bin"),
                EntryKind::File,
                i * 1000,
                i * 4096,
            )];
            acc.observe_batch(root, &batch);
        }
        let snap = acc.snapshot("scope-fp", 1, 10, 0);
        assert_eq!(snap.top_files.len(), PREVIEW_TOP_FILES);
        assert_eq!(snap.top_files[0].allocated_bytes, 199 * 4096);
        assert!(snap
            .top_files
            .windows(2)
            .all(|w| w[0].allocated_bytes >= w[1].allocated_bytes));
    }

    #[test]
    fn top_files_keeps_true_top_n_for_unsorted_sizes() {
        let root = Path::new("/scan");
        let mut acc = PreviewAccumulator::new(root);
        // Feed a permutation where large values appear after small ones and
        // are not strictly increasing, which broke the min/max heap direction.
        let sizes: Vec<u64> = (0..200u64)
            .map(|i| match i % 4 {
                0 => 1_000 + i,
                1 => 500_000 - i * 7,
                2 => 100 + i,
                _ => 250_000 + i * 13,
            })
            .collect();
        for (i, size) in sizes.iter().enumerate() {
            let b = vec![entry(
                &format!("f{i:03}.bin"),
                EntryKind::File,
                *size,
                *size,
            )];
            acc.observe_batch(root, &b);
        }
        let snap = acc.snapshot("scope-fp", 1, 10, 0);
        let mut expected = sizes.clone();
        expected.sort_unstable_by(|a, b| b.cmp(a));
        let got: Vec<u64> = snap.top_files.iter().map(|f| f.allocated_bytes).collect();
        assert_eq!(got, expected[..PREVIEW_TOP_FILES].to_vec());
    }

    #[test]
    fn root_slash_top_key_keeps_first_component_intact() {
        let mut acc = PreviewAccumulator::new(Path::new("/"));
        acc.observe_batch(Path::new("/"), &[entry("a.txt", EntryKind::File, 10, 10)]);
        acc.observe_batch(
            Path::new("/Users/alice"),
            &[entry("b.txt", EntryKind::File, 20, 20)],
        );
        acc.observe_batch(
            Path::new("/Users"),
            &[entry("c.txt", EntryKind::File, 30, 30)],
        );
        let snap = acc.snapshot("scope-fp", 1, 10, 0);
        let users = snap
            .top_directories
            .iter()
            .find(|d| d.path == "/Users")
            .expect("/Users bucket must not be truncated to sers");
        assert_eq!(users.files, 2);
        assert_eq!(users.allocated_bytes, 50);
        let root_bucket = snap
            .top_directories
            .iter()
            .find(|d| d.path == "/")
            .expect("root bucket");
        assert_eq!(root_bucket.files, 1);
        assert!(!snap
            .top_directories
            .iter()
            .any(|d| d.path == "/sers" || d.path == "sers"));
    }

    #[test]
    fn entries_outside_root_are_ignored() {
        let root = Path::new("/scan");
        let mut acc = PreviewAccumulator::new(root);
        acc.observe_batch(Path::new("/other"), &[entry("x", EntryKind::File, 10, 10)]);
        let snap = acc.snapshot("scope-fp", 1, 1, 0);
        assert_eq!(snap.entries, 0);
        assert_eq!(snap.files, 0);
    }
}
