//! R7 — shared filesystem metadata snapshot used for cross-module reuse
//! (disk analysis → large files → duplicates), cache validation and
//! incremental refresh.
//!
//! The snapshot is built during disk analysis in the same single traversal
//! (no extra directory enumeration). It stores a compact directory table and
//! one record per regular file at or above `min_record_bytes` (default
//! 256 KiB): directory index + file name instead of repeating full paths.
//! Larger files only means multi-million tiny files do not blow up memory;
//! callers that request a lower threshold are told the snapshot coverage is
//! insufficient and fall back to a direct scan (honestly reported).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsmeta::MetaExt;
use crate::platform::meta_mtime_ms;
use crate::util::{fnv1a_hex, now_ms};

/// Default minimum file size recorded in the shared snapshot.
pub const SNAPSHOT_MIN_RECORD_BYTES: u64 = 256 * 1024;

/// Hard cap for recorded file entries in one shared snapshot.
pub const SNAPSHOT_MAX_RECORDED_FILES: usize = 4_000_000;

// Directory flags used by module-specific derivation (large / dupes).
pub const DIR_HIDDEN: u32 = 1 << 0;
pub const DIR_LARGE_SKIP: u32 = 1 << 1;
pub const DIR_DUPES_SKIP: u32 = 1 << 2;
pub const DIR_HAS_GIT: u32 = 1 << 3;
pub const DIR_PACKAGE: u32 = 1 << 4;
pub const DIR_SKIP_NAME: u32 = 1 << 5;
pub const DIR_HOME_LIBRARY: u32 = 1 << 6;

// File flags.
pub const FILE_DATALESS: u32 = 1 << 0;
pub const FILE_HIDDEN: u32 = 1 << 1;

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
    "band",
    "fcpbundle",
    "scn",
    "vmwarevm",
    "pvm",
    "utm",
    "sparsebundle",
    "backupbundle",
];

const LARGE_HOME_LIBRARY_SKIPS: &[&str] = &[
    "caches",
    "logs",
    "mail",
    "messages",
    "containers",
    "group containers",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhaseTiming {
    pub phase: String,
    pub elapsed_ms: i64,
}

/// Counters used to prove snapshot reuse / incremental work honestly.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanCounters {
    pub directories_enumerated: u64,
    pub files_enumerated: u64,
    pub metadata_lookups: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub bytes_read: u64,
    pub hash_bytes_read: u64,
    pub snapshot_reused: bool,
    pub snapshot_reuse_reason: Option<String>,
    pub full_rescan_count: u32,
    pub incremental_refresh_count: u32,
    /// Object-level incremental accounting: objects updated/reused without
    /// rebuilding the full result.
    #[serde(default)]
    pub objects_updated: u64,
    #[serde(default)]
    pub objects_reused: u64,
    pub ipc_bytes: u64,
    pub elapsed_ms: i64,
    pub phases: Vec<PhaseTiming>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionDeniedGroup {
    pub category: String,
    pub count: u64,
    pub samples: Vec<String>,
}

/// Coverage report shown on disk/large/dupes results. Every field is measured
/// from the actual traversal, never estimated.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanCoverage {
    pub scope_kind: String,
    pub scope_label_key: String,
    pub scope_fingerprint: String,
    pub roots_scanned: Vec<String>,
    pub roots_display: Vec<String>,
    pub volume_ids: Vec<String>,
    pub volumes_discovered: u32,
    pub volumes_scanned: u32,
    pub skipped_volumes: Vec<String>,
    pub exclusions: Vec<String>,
    pub directories_checked: u64,
    pub files_checked: u64,
    pub total_allocated_bytes: u64,
    pub total_logical_bytes: u64,
    pub skipped_items: u64,
    pub permission_denied_dirs: u64,
    pub system_protected_skips: u64,
    pub user_excluded_items: u64,
    pub cloud_placeholders: u64,
    pub special_path_skips: u64,
    pub unknown_unattributed_bytes: Option<u64>,
    pub complete: bool,
    pub partial_reason: Option<String>,
    pub permission_groups: Vec<PermissionDeniedGroup>,
    pub snapshot_id: Option<String>,
    pub snapshot_min_recorded_bytes: u64,
    /// Exact recorded-file aggregates updated by incremental refresh.
    #[serde(default)]
    pub recorded_files: u64,
    #[serde(default)]
    pub recorded_allocated_bytes: u64,
    #[serde(default)]
    pub recorded_logical_bytes: u64,
    /// "full_scan" for a fresh traversal; "baseline_after_incremental_refresh"
    /// when aggregate totals stayed on the baseline scan basis.
    #[serde(default)]
    pub totals_basis: String,
    /// Directory navigation tree materialisation state (disk scan only): the
    /// traversal/snapshot can be complete while navigation nodes hit the cap.
    #[serde(default)]
    pub tree_truncated: bool,
    #[serde(default)]
    pub tree_nodes_materialized: u64,
    #[serde(default)]
    pub tree_nodes_omitted: u64,
    /// Snapshot file-record storage hit its hard cap (snapshot incomplete).
    #[serde(default)]
    pub snapshot_truncated: bool,
    pub counters: ScanCounters,
}

impl ScanCoverage {
    pub fn mark_partial(&mut self, reason: &str) {
        self.complete = false;
        if self.partial_reason.is_none() {
            self.partial_reason = Some(reason.to_string());
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSnapshotMeta {
    pub snapshot_id: String,
    pub generation: u64,
    pub scanned_at_ms: i64,
    pub refreshed_at_ms: Option<i64>,
    pub duration_ms: i64,
    pub scope_kind: String,
    pub scope_label_key: String,
    pub scope_fingerprint: String,
    pub roots: Vec<String>,
    pub roots_display: Vec<String>,
    pub volume_ids: Vec<String>,
    pub exclusions: Vec<String>,
    pub min_recorded_size_bytes: u64,
    /// completed | partial | cancelled | failed
    pub state: String,
    pub complete: bool,
    pub partial_reason: Option<String>,
    pub version: u64,
    pub dirs_total: u64,
    pub files_total: u64,
    pub recorded_files: u64,
    #[serde(default)]
    pub recorded_allocated_bytes: u64,
    #[serde(default)]
    pub recorded_logical_bytes: u64,
    /// "full_scan" | "baseline_after_incremental_refresh"
    #[serde(default)]
    pub totals_basis: String,
    #[serde(default)]
    pub snapshot_record_truncated: bool,
    #[serde(default)]
    pub incremental_refresh_count: u64,
    pub total_allocated_bytes: u64,
    pub total_logical_bytes: u64,
    pub permission_denied: u64,
    pub cloud_placeholders: u64,
    pub excluded_items: u64,
    pub skipped_special_paths: u64,
    pub skipped_system_metadata: u64,
    pub permission_groups: Vec<PermissionDeniedGroup>,
    pub denied_samples: Vec<String>,
    pub coverage_notes: Vec<String>,
    /// Actual persisted inventory version this snapshot was derived from.
    /// Absent for legacy direct-walk snapshots.
    #[serde(default)]
    pub inventory_version: Option<crate::types::InventoryVersion>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapDir {
    pub path: String,
    pub parent: Option<u32>,
    pub root_index: u16,
    pub flags: u32,
    pub mtime_ms: i64,
    pub mtime_nsec: i64,
    pub dev: u64,
    pub ino: u64,
    /// High 64 bits of the 128-bit file object identity (Windows).
    #[serde(default)]
    pub ino_hi: u64,
    #[serde(default)]
    pub removed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapFile {
    pub dir: u32,
    pub name: String,
    pub size: u64,
    pub allocated: u64,
    pub mtime_ms: i64,
    pub mtime_nsec: i64,
    pub ctime_ms: i64,
    /// Sub-second component of ctime (nanoseconds). 0 for legacy records
    /// written before the field existed; combined as ms*1e6+nsec.
    #[serde(default)]
    pub ctime_nsec: i64,
    pub dev: u64,
    pub ino: u64,
    /// High 64 bits of the 128-bit file object identity (Windows).
    #[serde(default)]
    pub ino_hi: u64,
    pub nlink: u32,
    pub flags: u32,
}

#[derive(Debug, Clone)]
pub struct ScanSnapshot {
    pub meta: ScanSnapshotMeta,
    pub dirs: Vec<SnapDir>,
    pub files: Vec<SnapFile>,
}

impl ScanSnapshot {
    pub fn file_path(&self, f: &SnapFile) -> Option<PathBuf> {
        let d = self.dirs.get(f.dir as usize)?;
        if d.removed {
            return None;
        }
        Some(Path::new(&d.path).join(&f.name))
    }

    pub fn dir_path<'a>(&self, d: &'a SnapDir) -> &'a Path {
        Path::new(&d.path)
    }

    pub fn live_file_count(&self) -> usize {
        self.files
            .iter()
            .filter(|f| self.dirs.get(f.dir as usize).is_some_and(|d| !d.removed))
            .count()
    }

    pub fn find_dir(&self, path: &str) -> Option<u32> {
        self.dirs
            .iter()
            .enumerate()
            .find(|(_, d)| !d.removed && d.path == path)
            .map(|(i, _)| i as u32)
    }

    pub fn coverage_from_meta(&self) -> ScanCoverage {
        let m = &self.meta;
        ScanCoverage {
            scope_kind: m.scope_kind.clone(),
            scope_label_key: m.scope_label_key.clone(),
            scope_fingerprint: m.scope_fingerprint.clone(),
            roots_scanned: m.roots.clone(),
            roots_display: m.roots_display.clone(),
            volume_ids: m.volume_ids.clone(),
            volumes_discovered: 0,
            volumes_scanned: m.volume_ids.len() as u32,
            skipped_volumes: Vec::new(),
            exclusions: m.exclusions.clone(),
            directories_checked: m.dirs_total,
            files_checked: m.files_total,
            total_allocated_bytes: m.total_allocated_bytes,
            total_logical_bytes: m.total_logical_bytes,
            skipped_items: m.excluded_items
                + m.skipped_special_paths
                + m.skipped_system_metadata
                + m.permission_denied,
            permission_denied_dirs: m.permission_denied,
            system_protected_skips: m.skipped_system_metadata,
            user_excluded_items: m.excluded_items,
            cloud_placeholders: m.cloud_placeholders,
            special_path_skips: m.skipped_special_paths,
            unknown_unattributed_bytes: None,
            complete: m.complete && m.state == "completed",
            partial_reason: m.partial_reason.clone(),
            permission_groups: m.permission_groups.clone(),
            snapshot_id: Some(m.snapshot_id.clone()),
            snapshot_min_recorded_bytes: m.min_recorded_size_bytes,
            recorded_files: m.recorded_files,
            recorded_allocated_bytes: m.recorded_allocated_bytes,
            recorded_logical_bytes: m.recorded_logical_bytes,
            totals_basis: m.totals_basis.clone(),
            tree_truncated: false,
            tree_nodes_materialized: 0,
            tree_nodes_omitted: 0,
            snapshot_truncated: m.snapshot_record_truncated,
            counters: ScanCounters {
                directories_enumerated: m.dirs_total,
                files_enumerated: m.files_total,
                metadata_lookups: m.files_total,
                cache_misses: 1,
                incremental_refresh_count: m.incremental_refresh_count as u32,
                elapsed_ms: m.duration_ms,
                ..Default::default()
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct SnapshotCollectOptions {
    pub min_record_bytes: u64,
    pub home: Option<PathBuf>,
    pub exclusions: Vec<PathBuf>,
    pub scope_kind: String,
    pub scope_label_key: String,
    pub scope_fingerprint: String,
    pub roots_display: Vec<String>,
    pub volume_ids: Vec<String>,
    pub generation: u64,
    /// Maximum recorded file entries (default 4,000,000).
    pub record_limit: usize,
}

impl Default for SnapshotCollectOptions {
    fn default() -> Self {
        Self {
            min_record_bytes: SNAPSHOT_MIN_RECORD_BYTES,
            home: None,
            exclusions: Vec::new(),
            scope_kind: "entireMac".to_string(),
            scope_label_key: "cleanup.scope.entireMac".to_string(),
            scope_fingerprint: String::new(),
            roots_display: Vec::new(),
            volume_ids: Vec::new(),
            generation: 0,
            record_limit: SNAPSHOT_MAX_RECORDED_FILES,
        }
    }
}

/// Classify a permission-denied path without claiming Full Disk Access is
/// the cause. Categories are stable keys translated by the UI.
pub fn classify_permission_denied(path: &Path, home: Option<&Path>, kind: &str) -> &'static str {
    if kind == "not_found" {
        return "not_found";
    }
    if kind == "other" {
        return "io_error";
    }
    if let Some(h) = home {
        let protected = [
            "Library/Mail",
            "Library/Messages",
            "Library/Safari",
            "Library/Cookies",
            "Library/Application Support/com.apple.TCC",
            "Library/Application Support/com.apple.sharedfilelist",
            "Library/Application Support/AddressBook",
            "Library/Calendars",
            "Library/Contacts",
            "Library/Reminders",
            "Library/Metadata",
            "Library/Suggestions",
            "Library/IdentityServices",
            "Library/PersonalizationPortrait",
            "Library/Sharing",
            "Library/HomeKit",
            "Library/Health",
        ];
        for rel in protected {
            if path.starts_with(h.join(rel)) {
                return "privacy_protected";
            }
        }
    }
    let s = path.to_string_lossy();
    if s.starts_with("/System")
        || s.starts_with("/usr")
        || s.starts_with("/bin")
        || s.starts_with("/sbin")
        || s.starts_with("/private/etc")
        || s.starts_with("/Library")
    {
        return "system_protected";
    }
    "permission_denied"
}

pub fn is_skip_dir_name(name: &str) -> bool {
    SKIP_DIR_NAMES.iter().any(|s| s.eq_ignore_ascii_case(name))
}

pub fn is_package_dir_name(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(_, e)| PACKAGE_DIR_EXT.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn child_dir_flags(child_name: &str, parent_flags: u32, path: &Path, home: Option<&Path>) -> u32 {
    let mut flags = parent_flags & (DIR_HIDDEN | DIR_LARGE_SKIP | DIR_DUPES_SKIP | DIR_HAS_GIT);
    let lower = child_name.to_ascii_lowercase();
    if child_name.starts_with('.') {
        flags |= DIR_HIDDEN | DIR_LARGE_SKIP | DIR_DUPES_SKIP;
    }
    if is_skip_dir_name(child_name) {
        flags |= DIR_SKIP_NAME | DIR_LARGE_SKIP | DIR_DUPES_SKIP;
    }
    if is_package_dir_name(child_name) {
        flags |= DIR_PACKAGE | DIR_LARGE_SKIP | DIR_DUPES_SKIP;
    }
    if let Some(h) = home {
        let home_lib = h.join("Library");
        if path == home_lib {
            flags |= DIR_HOME_LIBRARY | DIR_DUPES_SKIP;
        } else if path.starts_with(&home_lib) {
            flags |= DIR_HOME_LIBRARY;
            if LARGE_HOME_LIBRARY_SKIPS.contains(&lower.as_str()) {
                flags |= DIR_LARGE_SKIP | DIR_DUPES_SKIP;
            }
            if path == home_lib.join("Mobile Documents")
                || path == home_lib.join("CloudStorage")
                || path == home_lib.join("Group Containers")
            {
                flags |= DIR_LARGE_SKIP;
            }
        }
        if path == h.join(".Trash") {
            flags |= DIR_LARGE_SKIP | DIR_DUPES_SKIP;
        }
    }
    flags
}

/// Builder invoked during disk traversal. It only receives entries already
/// enumerated by the walker; it never issues directory listings itself.
pub struct SnapshotBuilder {
    pub opts: SnapshotCollectOptions,
    pub dirs: Vec<SnapDir>,
    pub files: Vec<SnapFile>,
    pub files_visited: u64,
    pub cloud_placeholders: u64,
    pub skipped_special_paths: u64,
    pub skipped_system_metadata: u64,
    pub excluded_items: u64,
    pub denied: BTreeMap<String, (u64, Vec<String>)>,
    pub denied_samples: Vec<String>,
    /// Hard file-record cap reached: the snapshot is incomplete and must
    /// never be advertised as complete or reused.
    pub record_limit_truncated: bool,
    /// Maximum recorded file entries (default 4,000,000). Exposed for tests
    /// and callers that need an explicit bounded budget.
    pub record_limit: usize,
}

impl SnapshotBuilder {
    pub fn new(opts: SnapshotCollectOptions) -> Self {
        let record_limit = opts.record_limit;
        Self {
            opts,
            dirs: Vec::new(),
            files: Vec::new(),
            files_visited: 0,
            cloud_placeholders: 0,
            skipped_special_paths: 0,
            skipped_system_metadata: 0,
            excluded_items: 0,
            denied: BTreeMap::new(),
            denied_samples: Vec::new(),
            record_limit_truncated: false,
            record_limit,
        }
    }

    pub fn add_root_dir(&mut self, path: &Path, root_index: u16) -> Option<u32> {
        self.add_dir(path, None, root_index, 0)
    }

    pub fn add_dir(
        &mut self,
        path: &Path,
        parent: Option<u32>,
        root_index: u16,
        inherited_flags: u32,
    ) -> Option<u32> {
        if path.to_str().is_none() {
            self.skipped_special_paths += 1;
            return None;
        }
        let meta = match fs::symlink_metadata(path) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => m,
            _ => return None,
        };
        // Callers traverse each directory once (visited (dev,ino) guard in
        // the walker), so no second path->index HashMap copies every path
        // string: on a real whole-disk scan this saves ~100+ MiB of peak RSS.
        let path_str = path.to_string_lossy().into_owned();
        let parent_flags = parent
            .and_then(|p| self.dirs.get(p as usize))
            .map(|d| d.flags)
            .unwrap_or(0);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let flags = if parent.is_none() {
            // Root keeps hidden/skip inherited semantics only if its own name
            // is hidden (custom hidden directory is still scanned explicitly).
            if name.starts_with('.') {
                DIR_HIDDEN
            } else {
                0
            }
        } else {
            child_dir_flags(&name, parent_flags, path, self.opts.home.as_deref())
        };
        let _ = inherited_flags;
        let idx = self.dirs.len() as u32;
        self.dirs.push(SnapDir {
            path: path_str,
            parent,
            root_index,
            flags,
            mtime_ms: meta_mtime_ms(&meta),
            mtime_nsec: meta.mtime_nsec(),
            dev: meta.dev(),
            ino: meta.ino(),
            ino_hi: 0,
            removed: false,
        });
        Some(idx)
    }

    pub fn note_dir_has_git(&mut self, dir: Option<u32>) {
        if let Some(id) = dir {
            if let Some(d) = self.dirs.get_mut(id as usize) {
                d.flags |= DIR_HAS_GIT;
            }
        }
    }

    pub fn add_file(&mut self, dir: Option<u32>, name: &str, path: &Path, meta: &fs::Metadata) {
        self.files_visited += 1;
        let dataless = meta.is_dataless();
        if dataless {
            self.cloud_placeholders += 1;
        }
        let Some(dir) = dir else {
            if path.to_str().is_none() {
                self.skipped_special_paths += 1;
            }
            return;
        };
        if path.to_str().is_none() || name.contains('\u{0}') {
            self.skipped_special_paths += 1;
            return;
        }
        if meta.len() < self.opts.min_record_bytes {
            return;
        }
        if self.files.len() >= self.record_limit {
            self.record_limit_truncated = true;
            return;
        }
        let mut flags = 0u32;
        if dataless {
            flags |= FILE_DATALESS;
        }
        if name.starts_with('.') {
            flags |= FILE_HIDDEN;
        }
        self.files.push(SnapFile {
            dir,
            name: name.to_string(),
            size: meta.len(),
            allocated: meta.blocks().saturating_mul(512),
            mtime_ms: meta_mtime_ms(meta),
            mtime_nsec: meta.mtime_nsec(),
            ctime_ms: meta.ctime_ms(),
            ctime_nsec: meta.ctime_ns().rem_euclid(1_000_000_000),
            dev: meta.dev(),
            ino: meta.ino(),
            ino_hi: 0,
            nlink: meta.nlink() as u32,
            flags,
        });
    }

    pub fn record_denied(&mut self, path: &Path, kind: &str) {
        let cat = classify_permission_denied(path, self.opts.home.as_deref(), kind).to_string();
        let entry = self.denied.entry(cat).or_insert((0, Vec::new()));
        entry.0 += 1;
        if entry.1.len() < 12 {
            entry.1.push(path.to_string_lossy().into_owned());
        }
        if self.denied_samples.len() < 100 {
            self.denied_samples
                .push(path.to_string_lossy().into_owned());
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finish(
        self,
        snapshot_id: String,
        generation: u64,
        scanned_at_ms: i64,
        duration_ms: i64,
        state: &str,
        roots: Vec<String>,
        dirs_total: u64,
        files_total: u64,
        total_allocated_bytes: u64,
        total_logical_bytes: u64,
        permission_denied: u64,
    ) -> ScanSnapshot {
        let permission_groups: Vec<PermissionDeniedGroup> = self
            .denied
            .iter()
            .map(|(category, (count, samples))| PermissionDeniedGroup {
                category: category.clone(),
                count: *count,
                samples: samples.clone(),
            })
            .collect();
        let complete =
            state == "completed" && permission_denied == 0 && !self.record_limit_truncated;
        let mut coverage_notes = Vec::new();
        if state == "cancelled" {
            coverage_notes.push("scan_cancelled".to_string());
        }
        if permission_denied > 0 {
            coverage_notes.push("permission_partial".to_string());
        }
        if self.record_limit_truncated {
            coverage_notes.push("snapshot_record_limit_truncated".to_string());
        }
        let recorded_allocated_bytes: u64 = self.files.iter().map(|f| f.allocated).sum();
        let recorded_logical_bytes: u64 = self.files.iter().map(|f| f.size).sum();
        let meta = ScanSnapshotMeta {
            snapshot_id,
            generation,
            scanned_at_ms,
            refreshed_at_ms: None,
            duration_ms,
            scope_kind: self.opts.scope_kind.clone(),
            scope_label_key: self.opts.scope_label_key.clone(),
            scope_fingerprint: self.opts.scope_fingerprint.clone(),
            roots,
            roots_display: self.opts.roots_display.clone(),
            volume_ids: self.opts.volume_ids.clone(),
            exclusions: self
                .opts
                .exclusions
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            min_recorded_size_bytes: self.opts.min_record_bytes,
            state: state.to_string(),
            complete,
            partial_reason: if complete {
                None
            } else if state == "cancelled" {
                Some("scan_cancelled".to_string())
            } else if self.record_limit_truncated {
                Some("snapshot_record_limit_truncated".to_string())
            } else {
                Some("permission_partial".to_string())
            },
            version: 1,
            dirs_total,
            files_total,
            recorded_files: self.files.len() as u64,
            recorded_allocated_bytes,
            recorded_logical_bytes,
            totals_basis: "full_scan".to_string(),
            snapshot_record_truncated: self.record_limit_truncated,
            incremental_refresh_count: 0,
            total_allocated_bytes,
            total_logical_bytes,
            permission_denied,
            cloud_placeholders: self.cloud_placeholders,
            excluded_items: self.excluded_items,
            skipped_special_paths: self.skipped_special_paths,
            skipped_system_metadata: self.skipped_system_metadata,
            permission_groups,
            denied_samples: self.denied_samples,
            coverage_notes,
            inventory_version: None,
        };
        ScanSnapshot {
            meta,
            dirs: self.dirs,
            files: self.files,
        }
    }
}

/// Validate that a snapshot is still safe/correct to reuse for a resolved
/// scope at the current generation. Returns a stable reason key on failure.
pub fn validate_snapshot(
    snap: &ScanSnapshot,
    scope_fingerprint: &str,
    roots: &[String],
    volume_ids: &[String],
    generation: u64,
) -> Result<(), &'static str> {
    let m = &snap.meta;
    if m.state != "completed" {
        return Err("SNAPSHOT_PARTIAL");
    }
    // Permission-denied/IO partial results may still be reused for the exact
    // same scope: derived results preserve the partial coverage flags and the
    // permission-change check below invalidates the snapshot if access changed.
    // Cancelled/truncated/special-path-partial snapshots are not reusable.
    match m.partial_reason.as_deref() {
        Some("scan_cancelled")
        | Some("node_limit_truncated")
        | Some("snapshot_record_limit_truncated")
        | Some("special_path_skipped")
        | Some("scan_failed") => return Err("SNAPSHOT_PARTIAL"),
        _ if m.snapshot_record_truncated => return Err("SNAPSHOT_PARTIAL"),
        _ => {}
    }
    if m.scope_fingerprint != scope_fingerprint {
        return Err("SCOPE_CHANGED");
    }
    if m.generation != generation {
        return Err("GENERATION_STALE");
    }
    if m.roots != roots {
        return Err("ROOT_SET_CHANGED");
    }
    // Volume identity: a mounted volume can disappear or be replaced.
    if m.volume_ids != volume_ids {
        // Volume ids may legitimately be empty for custom dirs; only treat a
        // difference as invalidation when the snapshot recorded volumes.
        if !m.volume_ids.is_empty() || !volume_ids.is_empty() {
            return Err("VOLUME_CHANGED");
        }
    }
    for root in roots {
        let p = Path::new(root);
        match fs::symlink_metadata(p) {
            Ok(meta) if meta.is_dir() && fs::read_dir(p).is_ok() => {}
            Ok(_) => return Err("ROOT_UNREADABLE"),
            Err(_) => return Err("ROOT_MISSING"),
        }
    }
    // Permission change detection: if a directory that was denied at scan
    // time is now readable, the snapshot is no longer complete for the scope.
    for sample in m.denied_samples.iter().take(16) {
        let p = Path::new(sample);
        if p.is_dir() && fs::read_dir(p).is_ok() {
            return Err("PERMISSION_CHANGED");
        }
    }
    Ok(())
}

/// Result of an incremental metadata refresh over an existing snapshot.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncrementalRefreshStats {
    pub dirs_enumerated: u64,
    pub files_checked: u64,
    pub added_files: u64,
    pub removed_files: u64,
    pub updated_files: u64,
    pub added_dirs: u64,
    pub removed_dirs: u64,
    pub duration_ms: i64,
    pub version: u64,
}

#[derive(Clone)]
struct DirUpdate {
    mtime_ms: i64,
    mtime_nsec: i64,
    ino: u64,
    flags: u32,
}

/// Changes computed by a read-only validation pass. Nothing is applied until
/// the whole pass finishes without cancellation, so a cancelled/failed refresh
/// never leaves a half-updated snapshot and never needs a clone of the old
/// snapshot (bounded extra memory = only changed/new records).
#[derive(Default)]
struct RefreshPlan {
    stats: IncrementalRefreshStats,
    dir_updates: HashMap<u32, DirUpdate>,
    file_updates: HashMap<usize, SnapFile>,
    dropped_files: HashSet<usize>,
    removed_dirs: HashSet<u32>,
    added_dirs: Vec<SnapDir>,
    added_files: Vec<(u32, SnapFile)>,
}

fn collect_children_map(snap: &ScanSnapshot) -> HashMap<u32, Vec<u32>> {
    let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
    for (i, d) in snap.dirs.iter().enumerate() {
        if d.removed {
            continue;
        }
        if let Some(p) = d.parent {
            map.entry(p).or_default().push(i as u32);
        }
    }
    map
}

fn collect_subtree(children: &HashMap<u32, Vec<u32>>, root: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        out.push(id);
        if let Some(kids) = children.get(&id) {
            stack.extend(kids.iter().copied());
        }
    }
    out
}

fn mark_removed_subtree(
    plan: &mut RefreshPlan,
    children: &HashMap<u32, Vec<u32>>,
    files_by_dir: &HashMap<u32, Vec<usize>>,
    snap: &ScanSnapshot,
    root: u32,
) {
    for id in collect_subtree(children, root) {
        let already = snap
            .dirs
            .get(id as usize)
            .map(|d| d.removed)
            .unwrap_or(true);
        if already || !plan.removed_dirs.insert(id) {
            continue;
        }
        plan.stats.removed_dirs += 1;
        if let Some(fis) = files_by_dir.get(&id) {
            for &fi in fis {
                if plan.dropped_files.insert(fi) {
                    plan.stats.removed_files += 1;
                }
            }
        }
    }
}

fn refresh_io_err(e: &std::io::Error) -> &'static str {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        "permission_partial"
    } else {
        "io_error_partial"
    }
}

#[allow(clippy::too_many_arguments)]
fn plan_walk_new_dir(
    old_dir_len: u32,
    plan: &mut RefreshPlan,
    path: &Path,
    parent: Option<u32>,
    root_index: u16,
    own_flags: u32,
    min_size: u64,
    home: Option<&Path>,
    exclusions: &[PathBuf],
    root_dev: u64,
    mount_points: &HashSet<String>,
    cancel: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    if cancel() {
        return Err("cancelled");
    }
    if path.to_str().is_none() {
        return Err("special_path");
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(refresh_io_err(&e)),
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Ok(());
    }
    let pstr = path.to_string_lossy();
    if mount_points.contains(pstr.as_ref()) || meta.dev() != root_dev {
        // Mount boundary: initial scans never descend into mounted volumes.
        return Ok(());
    }
    if own_flags & DIR_PACKAGE != 0 {
        // Package directories are aggregate leaves in initial scans and are
        // deliberately absent from snapshot file/dir records.
        return Ok(());
    }
    let idx = old_dir_len + plan.added_dirs.len() as u32;
    plan.added_dirs.push(SnapDir {
        path: path.to_string_lossy().into_owned(),
        parent,
        root_index,
        flags: own_flags,
        mtime_ms: meta_mtime_ms(&meta),
        mtime_nsec: meta.mtime_nsec(),
        dev: meta.dev(),
        ino: meta.ino(),
        ino_hi: 0,
        removed: false,
    });
    let slot = (idx - old_dir_len) as usize;
    plan.stats.added_dirs += 1;
    let rd = match fs::read_dir(path) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // New directory vanished between listing and enumeration.
            plan.added_dirs.pop();
            plan.stats.added_dirs = plan.stats.added_dirs.saturating_sub(1);
            return Ok(());
        }
        Err(e) => return Err(refresh_io_err(&e)),
    };
    plan.stats.dirs_enumerated += 1;
    let mut entries: Vec<(String, PathBuf, fs::Metadata)> = Vec::new();
    let mut saw_git = false;
    for entry in rd {
        if cancel() {
            return Err("cancelled");
        }
        let entry = entry.map_err(|e| refresh_io_err(&e))?;
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            return Err("special_path");
        };
        let name = name.to_string();
        let p = entry.path();
        if name == ".git" && p.is_dir() {
            saw_git = true;
        }
        let m = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(refresh_io_err(&e)),
        };
        if m.file_type().is_symlink() {
            continue;
        }
        if exclusions.iter().any(|e| p == *e || p.starts_with(e)) {
            continue;
        }
        if m.is_dir()
            && (crate::scope::is_pseudo_scan_path(&p)
                || crate::scope::is_system_metadata_dir(&name))
        {
            continue;
        }
        entries.push((name, p, m));
    }
    if saw_git {
        plan.added_dirs[slot].flags |= DIR_HAS_GIT;
    }
    let dir_flags = plan.added_dirs[slot].flags;
    for (name, p, m) in entries {
        if cancel() {
            return Err("cancelled");
        }
        if m.is_dir() {
            let cf = child_dir_flags(&name, dir_flags, &p, home);
            plan_walk_new_dir(
                old_dir_len,
                plan,
                &p,
                Some(idx),
                root_index,
                cf,
                min_size,
                home,
                exclusions,
                root_dev,
                mount_points,
                cancel,
            )?;
        } else if m.is_file() {
            if m.len() < min_size {
                continue;
            }
            if p.to_str().is_none() {
                return Err("special_path");
            }
            let mut fflags = 0u32;
            if m.is_dataless() {
                fflags |= FILE_DATALESS;
            }
            if name.starts_with('.') {
                fflags |= FILE_HIDDEN;
            }
            plan.added_files.push((
                idx,
                SnapFile {
                    dir: idx,
                    name,
                    size: m.len(),
                    allocated: m.blocks().saturating_mul(512),
                    mtime_ms: meta_mtime_ms(&m),
                    mtime_nsec: m.mtime_nsec(),
                    ctime_ms: m.ctime_ms(),
                    ctime_nsec: m.ctime_ns().rem_euclid(1_000_000_000),
                    dev: m.dev(),
                    ino: m.ino(),
                    ino_hi: 0,
                    nlink: m.nlink() as u32,
                    flags: fflags,
                },
            ));
            plan.stats.added_files += 1;
        }
    }
    Ok(())
}

fn drop_record(plan: &mut RefreshPlan, fi: usize) {
    if plan.dropped_files.insert(fi) {
        plan.stats.removed_files += 1;
    }
}

fn updated_record(cur: &SnapFile, m: &fs::Metadata, dataless: bool) -> SnapFile {
    let mut flags = cur.flags;
    if dataless {
        flags |= FILE_DATALESS;
    } else {
        flags &= !FILE_DATALESS;
    }
    SnapFile {
        dir: cur.dir,
        name: cur.name.clone(),
        size: m.len(),
        allocated: m.blocks().saturating_mul(512),
        mtime_ms: meta_mtime_ms(m),
        mtime_nsec: m.mtime_nsec(),
        ctime_ms: m.ctime_ms(),
        ctime_nsec: m.ctime_ns().rem_euclid(1_000_000_000),
        dev: m.dev(),
        ino: m.ino(),
        ino_hi: cur.ino_hi,
        nlink: m.nlink() as u32,
        flags,
    }
}

/// Opaque change plan produced by `plan_incremental_refresh`; applying it is
/// fast and in-memory, so callers can do the filesystem validation pass
/// without exclusive access and only take the write lock for the commit.
pub struct IncrementalRefreshPlan {
    plan: RefreshPlan,
    elapsed_ms: i64,
}

/// Read-only validation pass of an incremental refresh: enumerates changed
/// directories, re-stats recorded files in unchanged directories and records
/// additions/removals/updates. Never mutates the snapshot; cancellation
/// returns `Err("cancelled")` and leaves nothing to commit.
pub fn plan_incremental_refresh(
    snap: &ScanSnapshot,
    exclusions: &[PathBuf],
    home: Option<&Path>,
    cancel: &dyn Fn() -> bool,
) -> Result<IncrementalRefreshPlan, &'static str> {
    let started = std::time::Instant::now();
    if snap.meta.state != "completed" || snap.meta.snapshot_record_truncated {
        return Err("SNAPSHOT_PARTIAL");
    }
    match snap.meta.partial_reason.as_deref() {
        Some("scan_cancelled")
        | Some("node_limit_truncated")
        | Some("snapshot_record_limit_truncated")
        | Some("special_path_skipped")
        | Some("scan_failed") => return Err("SNAPSHOT_PARTIAL"),
        _ => {}
    }
    let min_size = snap.meta.min_recorded_size_bytes;
    let is_excluded = |p: &Path| exclusions.iter().any(|e| p == *e || p.starts_with(e));
    let mount_points: HashSet<String> = crate::disk::cached_mount_table()
        .into_iter()
        .filter(|r| r.mount_point != "/")
        .map(|r| r.mount_point)
        .collect();
    let old_dir_len = snap.dirs.len() as u32;
    let mut plan = RefreshPlan::default();
    {
        let snap_ref: &ScanSnapshot = snap;
        let mut files_by_dir: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, f) in snap_ref.files.iter().enumerate() {
            files_by_dir.entry(f.dir).or_default().push(i);
        }
        let children_map = collect_children_map(snap_ref);
        let mut root_devs: HashMap<u16, u64> = HashMap::new();
        for d in &snap_ref.dirs {
            if d.parent.is_none() && !d.removed {
                root_devs.entry(d.root_index).or_insert(d.dev);
            }
        }
        let dir_count = snap_ref.dirs.len();
        let mut i = 0usize;
        while i < dir_count {
            if cancel() {
                return Err("cancelled");
            }
            let d = &snap_ref.dirs[i];
            let dir_id = i as u32;
            if d.removed || plan.removed_dirs.contains(&dir_id) || is_excluded(Path::new(&d.path)) {
                i += 1;
                continue;
            }
            let stored_mtime_ms = d.mtime_ms;
            let stored_mtime_nsec = d.mtime_nsec;
            let root_index = d.root_index;
            let parent_for_children = Some(dir_id);
            let flags = d.flags;
            let dir_path = PathBuf::from(&d.path);
            let is_root = d.parent.is_none();
            let root_dev = *root_devs.get(&root_index).unwrap_or(&d.dev);
            let dir_meta = match fs::symlink_metadata(&dir_path) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if is_root {
                        return Err("ROOT_UNAVAILABLE");
                    }
                    mark_removed_subtree(&mut plan, &children_map, &files_by_dir, snap_ref, dir_id);
                    i += 1;
                    continue;
                }
                Err(e) => return Err(refresh_io_err(&e)),
            };
            if !dir_meta.is_dir() || dir_meta.file_type().is_symlink() {
                if is_root {
                    return Err("ROOT_UNAVAILABLE");
                }
                mark_removed_subtree(&mut plan, &children_map, &files_by_dir, snap_ref, dir_id);
                i += 1;
                continue;
            }
            if is_root {
                if dir_meta.dev() != d.dev {
                    return Err("ROOT_CHANGED");
                }
            } else {
                let pstr = dir_path.to_string_lossy();
                if mount_points.contains(pstr.as_ref()) || dir_meta.dev() != root_dev {
                    // A mounted volume now sits over this directory: initial
                    // scans treat it as a boundary leaf and record nothing.
                    mark_removed_subtree(&mut plan, &children_map, &files_by_dir, snap_ref, dir_id);
                    i += 1;
                    continue;
                }
            }
            let dir_changed = dir_meta.mtime() != stored_mtime_ms / 1000
                || dir_meta.mtime_nsec() != stored_mtime_nsec
                || dir_meta.ino() != d.ino;
            if dir_changed {
                let rd = match fs::read_dir(&dir_path) {
                    Ok(rd) => rd,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        if is_root {
                            return Err("ROOT_UNAVAILABLE");
                        }
                        mark_removed_subtree(
                            &mut plan,
                            &children_map,
                            &files_by_dir,
                            snap_ref,
                            dir_id,
                        );
                        i += 1;
                        continue;
                    }
                    Err(e) => return Err(refresh_io_err(&e)),
                };
                plan.stats.dirs_enumerated += 1;
                let mut entries: Vec<(String, PathBuf, fs::Metadata)> = Vec::new();
                let mut saw_git = false;
                for entry in rd {
                    if cancel() {
                        return Err("cancelled");
                    }
                    let entry = entry.map_err(|e| refresh_io_err(&e))?;
                    let name_os = entry.file_name();
                    let Some(name) = name_os.to_str() else {
                        return Err("special_path");
                    };
                    let name = name.to_string();
                    let p = entry.path();
                    if name == ".git" && p.is_dir() {
                        saw_git = true;
                    }
                    let meta = match fs::symlink_metadata(&p) {
                        Ok(m) => m,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(e) => return Err(refresh_io_err(&e)),
                    };
                    if meta.file_type().is_symlink() {
                        continue;
                    }
                    if is_excluded(&p) {
                        continue;
                    }
                    if meta.is_dir()
                        && (crate::scope::is_pseudo_scan_path(&p)
                            || crate::scope::is_system_metadata_dir(&name))
                    {
                        continue;
                    }
                    entries.push((name, p, meta));
                }
                let updated_flags = (flags & !DIR_HAS_GIT) | if saw_git { DIR_HAS_GIT } else { 0 };
                plan.dir_updates.insert(
                    dir_id,
                    DirUpdate {
                        mtime_ms: meta_mtime_ms(&dir_meta),
                        mtime_nsec: dir_meta.mtime_nsec(),
                        ino: dir_meta.ino(),
                        flags: updated_flags,
                    },
                );

                let mut seen_file_names: HashSet<String> = HashSet::new();
                let mut seen_sub_dirs: HashSet<String> = HashSet::new();
                // Existing recorded files in this directory.
                for &fi in files_by_dir.get(&dir_id).into_iter().flatten() {
                    if plan.dropped_files.contains(&fi) {
                        continue;
                    }
                    let cur = &snap_ref.files[fi];
                    let fname = cur.name.clone();
                    seen_file_names.insert(fname.clone());
                    let entry_meta = entries
                        .iter()
                        .find(|(n, _, _)| *n == fname)
                        .map(|(_, _, m)| m);
                    match entry_meta {
                        Some(m) if m.is_file() => {
                            plan.stats.files_checked += 1;
                            let dataless = m.is_dataless();
                            let was_dataless = cur.flags & FILE_DATALESS != 0;
                            if cur.size != m.len()
                                || cur.mtime_nsec != m.mtime_nsec()
                                || cur.mtime_ms / 1000 != m.mtime()
                                || cur.ino != m.ino()
                                || cur.ctime_ms != m.ctime_ms()
                                || cur.ctime_nsec != m.ctime_ns().rem_euclid(1_000_000_000)
                                || cur.ctime_nsec != m.ctime_ns().rem_euclid(1_000_000_000)
                                || dataless != was_dataless
                            {
                                plan.file_updates
                                    .insert(fi, updated_record(cur, m, dataless));
                                plan.stats.updated_files += 1;
                            }
                        }
                        _ => drop_record(&mut plan, fi),
                    }
                }
                // New files + subdirectory bookkeeping.
                for (name, p, meta) in &entries {
                    if meta.is_file() {
                        if seen_file_names.contains(name) {
                            continue;
                        }
                        if meta.len() < min_size {
                            continue;
                        }
                        if p.to_str().is_none() {
                            return Err("special_path");
                        }
                        let mut fflags = 0u32;
                        if meta.is_dataless() {
                            fflags |= FILE_DATALESS;
                        }
                        if name.starts_with('.') {
                            fflags |= FILE_HIDDEN;
                        }
                        plan.added_files.push((
                            dir_id,
                            SnapFile {
                                dir: dir_id,
                                name: name.clone(),
                                size: meta.len(),
                                allocated: meta.blocks().saturating_mul(512),
                                mtime_ms: meta_mtime_ms(meta),
                                mtime_nsec: meta.mtime_nsec(),
                                ctime_ms: meta.ctime_ms(),
                                ctime_nsec: meta.ctime_ns().rem_euclid(1_000_000_000),
                                dev: meta.dev(),
                                ino: meta.ino(),
                                ino_hi: 0,
                                nlink: meta.nlink() as u32,
                                flags: fflags,
                            },
                        ));
                        plan.stats.added_files += 1;
                    } else if meta.is_dir() {
                        seen_sub_dirs.insert(name.clone());
                    }
                }
                // Existing child dirs: names gone from this listing are removed.
                if let Some(existing_children) = children_map.get(&dir_id) {
                    for &ci in existing_children {
                        if snap_ref.dirs[ci as usize].removed || plan.removed_dirs.contains(&ci) {
                            continue;
                        }
                        let cname = Path::new(&snap_ref.dirs[ci as usize].path)
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if !seen_sub_dirs.contains(&cname) {
                            mark_removed_subtree(
                                &mut plan,
                                &children_map,
                                &files_by_dir,
                                snap_ref,
                                ci,
                            );
                        }
                    }
                }
                // New child dirs: walk their subtree and record the changes.
                for (name, p, meta) in &entries {
                    if !meta.is_dir() {
                        continue;
                    }
                    let already_existing = children_map
                        .get(&dir_id)
                        .map(|kids| {
                            kids.iter().any(|&ci| {
                                !snap_ref.dirs[ci as usize].removed
                                    && !plan.removed_dirs.contains(&ci)
                                    && snap_ref.dirs[ci as usize].path == p.to_string_lossy()
                            })
                        })
                        .unwrap_or(false);
                    if already_existing {
                        continue;
                    }
                    let cf = child_dir_flags(name, updated_flags, p, home);
                    plan_walk_new_dir(
                        old_dir_len,
                        &mut plan,
                        p,
                        parent_for_children,
                        root_index,
                        cf,
                        min_size,
                        home,
                        exclusions,
                        root_dev,
                        &mount_points,
                        cancel,
                    )?;
                }
            } else {
                // Directory listing unchanged: stat recorded files only.
                for &fi in files_by_dir.get(&dir_id).into_iter().flatten() {
                    if plan.dropped_files.contains(&fi) {
                        continue;
                    }
                    if cancel() {
                        return Err("cancelled");
                    }
                    plan.stats.files_checked += 1;
                    let cur = &snap_ref.files[fi];
                    let fpath = dir_path.join(&cur.name);
                    match fs::symlink_metadata(&fpath) {
                        Ok(m) if m.is_file() => {
                            let dataless = m.is_dataless();
                            let was_dataless = cur.flags & FILE_DATALESS != 0;
                            if cur.size != m.len()
                                || cur.mtime_ms / 1000 != m.mtime()
                                || cur.mtime_nsec != m.mtime_nsec()
                                || cur.ino != m.ino()
                                || cur.ctime_ms != m.ctime_ms()
                                || dataless != was_dataless
                            {
                                plan.file_updates
                                    .insert(fi, updated_record(cur, &m, dataless));
                                plan.stats.updated_files += 1;
                            }
                        }
                        Ok(_) => drop_record(&mut plan, fi),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            drop_record(&mut plan, fi);
                        }
                        Err(e) => return Err(refresh_io_err(&e)),
                    }
                }
            }
            i += 1;
        }
    }
    if cancel() {
        return Err("cancelled");
    }
    let live_records = snap
        .files
        .len()
        .saturating_sub(plan.dropped_files.len())
        .saturating_add(plan.added_files.len());
    if live_records > SNAPSHOT_MAX_RECORDED_FILES {
        return Err("SNAPSHOT_RECORD_LIMIT");
    }
    Ok(IncrementalRefreshPlan {
        plan,
        elapsed_ms: started.elapsed().as_millis() as i64,
    })
}

/// Apply a validated change plan to the snapshot (in-memory, no I/O).
/// Aggregate baseline totals (`files_total`, `total_allocated_bytes`,
/// `total_logical_bytes`) stay on the baseline scan basis while exact
/// recorded-file aggregates are recomputed and `totals_basis` is marked
/// explicitly ("baseline_after_incremental_refresh").
pub fn apply_incremental_refresh(
    snap: &mut ScanSnapshot,
    plan: IncrementalRefreshPlan,
) -> IncrementalRefreshStats {
    let IncrementalRefreshPlan { plan, elapsed_ms } = plan;
    for id in &plan.removed_dirs {
        if let Some(d) = snap.dirs.get_mut(*id as usize) {
            d.removed = true;
        }
    }
    for (id, upd) in plan.dir_updates {
        if let Some(d) = snap.dirs.get_mut(id as usize) {
            d.mtime_ms = upd.mtime_ms;
            d.mtime_nsec = upd.mtime_nsec;
            d.ino = upd.ino;
            d.flags = upd.flags;
        }
    }
    for (fi, rec) in plan.file_updates {
        if let Some(slot) = snap.files.get_mut(fi) {
            *slot = rec;
        }
    }
    if !plan.dropped_files.is_empty() {
        let mut idx = 0usize;
        snap.files.retain(|_| {
            let keep = !plan.dropped_files.contains(&idx);
            idx += 1;
            keep
        });
    }
    for (_dir, rec) in plan.added_files {
        snap.files.push(rec);
    }
    snap.dirs.extend(plan.added_dirs);
    // Compact directory tombstones once they grow beyond a bounded budget so
    // repeated churn cannot grow the dir table unboundedly.
    let removed_dirs = snap.dirs.iter().filter(|d| d.removed).count();
    if removed_dirs > 64
        || (snap.dirs.len() >= 64 && removed_dirs.saturating_mul(4) > snap.dirs.len())
    {
        let old_dirs = std::mem::take(&mut snap.dirs);
        let mut map = vec![u32::MAX; old_dirs.len()];
        let mut next = 0u32;
        for (i, d) in old_dirs.iter().enumerate() {
            if !d.removed {
                map[i] = next;
                next += 1;
            }
        }
        let mut new_dirs = Vec::with_capacity(next as usize);
        for d in old_dirs {
            if d.removed {
                continue;
            }
            let mut nd = d;
            nd.parent = nd
                .parent
                .and_then(|p| map.get(p as usize).copied())
                .filter(|x| *x != u32::MAX);
            new_dirs.push(nd);
        }
        for f in &mut snap.files {
            f.dir = map.get(f.dir as usize).copied().unwrap_or(u32::MAX);
        }
        snap.files.retain(|f| f.dir != u32::MAX);
        snap.dirs = new_dirs;
    }
    snap.meta.version += 1;
    snap.meta.refreshed_at_ms = Some(now_ms());
    snap.meta.duration_ms += elapsed_ms;
    snap.meta.incremental_refresh_count += 1;
    snap.meta.totals_basis = "baseline_after_incremental_refresh".to_string();
    snap.meta.recorded_files = snap.files.len() as u64;
    snap.meta.recorded_allocated_bytes = snap.files.iter().map(|f| f.allocated).sum();
    snap.meta.recorded_logical_bytes = snap.files.iter().map(|f| f.size).sum();
    snap.meta
        .coverage_notes
        .push("incremental_refresh_metadata_only".to_string());
    let mut stats = plan.stats;
    stats.duration_ms = elapsed_ms;
    stats.version = snap.meta.version;
    stats
}

/// Incrementally refresh a snapshot without re-enumerating unchanged
/// directories:
/// - directory metadata changed (entry added/removed/renamed) → re-enumerate
///   that directory; new subdirectories are walked recursively;
/// - files in unchanged directories are re-stat'ed (metadata lookup only) so
///   in-place modifications are detected;
/// - missing files/directories are removed.
///
/// Content changes are NOT verified; execution always revalidates identity.
pub fn incremental_refresh(
    snap: &mut ScanSnapshot,
    exclusions: &[PathBuf],
    home: Option<&Path>,
    cancel: &dyn Fn() -> bool,
) -> Result<IncrementalRefreshStats, &'static str> {
    let plan = plan_incremental_refresh(snap, exclusions, home, cancel)?;
    Ok(apply_incremental_refresh(snap, plan))
}

/// Persisted metadata for snapshot validity across app restarts. Only the
/// metadata is persisted; full file records are memory-only and never
/// silently reused across restarts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedSnapshotMeta {
    pub meta: ScanSnapshotMeta,
    pub saved_at_ms: i64,
}

pub fn snapshot_id(parts: &[&str]) -> String {
    fnv1a_hex(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, len: usize) {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(path, vec![b'x'; len]).unwrap();
    }

    fn sample_snapshot(root: &Path, min_size: u64) -> ScanSnapshot {
        let mut b = SnapshotBuilder::new(SnapshotCollectOptions {
            min_record_bytes: min_size,
            ..Default::default()
        });
        let root_id = b.add_root_dir(root, 0);
        let dir = root.join("a");
        let dir_id = b.add_dir(&dir, root_id, 0, 0);
        for name in ["f1.bin", "f2.bin"] {
            let p = dir.join(name);
            let m = fs::symlink_metadata(&p).unwrap();
            b.add_file(dir_id, name, &p, &m);
        }
        b.finish(
            "snap-1".into(),
            1,
            1,
            1,
            "completed",
            vec![root.to_string_lossy().into_owned()],
            2,
            2,
            2 * min_size,
            2 * min_size,
            0,
        )
    }

    #[test]
    fn snapshot_records_metadata_by_dir_and_name() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("a");
        write(&dir.join("f1.bin"), 300);
        write(&dir.join("f2.bin"), 300);
        write(&dir.join("small.bin"), 10);
        let snap = sample_snapshot(tmp.path(), 256);
        assert_eq!(snap.files.len(), 2);
        assert!(snap
            .file_path(&snap.files[0])
            .unwrap()
            .starts_with(tmp.path()));
    }

    #[test]
    fn validate_rejects_scope_generation_and_partial() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("a");
        write(&dir.join("f1.bin"), 300);
        write(&dir.join("f2.bin"), 300);
        let mut snap = sample_snapshot(tmp.path(), 256);
        let roots = vec![tmp.path().to_string_lossy().into_owned()];
        assert!(validate_snapshot(
            &snap,
            snap.meta.scope_fingerprint.clone().as_str(),
            &roots,
            &[],
            1
        )
        .is_ok());
        assert_eq!(
            validate_snapshot(&snap, "other", &roots, &[], 1),
            Err("SCOPE_CHANGED")
        );
        assert_eq!(
            validate_snapshot(
                &snap,
                snap.meta.scope_fingerprint.clone().as_str(),
                &roots,
                &[],
                2
            ),
            Err("GENERATION_STALE")
        );
        snap.meta.permission_denied = 1;
        snap.meta.partial_reason = Some("permission_partial".into());
        assert!(validate_snapshot(
            &snap,
            snap.meta.scope_fingerprint.clone().as_str(),
            &roots,
            &[],
            1
        )
        .is_ok());
        snap.meta.partial_reason = Some("scan_cancelled".into());
        assert_eq!(
            validate_snapshot(
                &snap,
                snap.meta.scope_fingerprint.clone().as_str(),
                &roots,
                &[],
                1
            ),
            Err("SNAPSHOT_PARTIAL")
        );
    }

    #[test]
    fn validate_detects_volume_change_and_permission_change() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("a");
        write(&dir.join("f1.bin"), 300);
        write(&dir.join("f2.bin"), 300);
        let mut snap = sample_snapshot(tmp.path(), 256);
        snap.meta.volume_ids = vec!["volume:x".into()];
        let roots = vec![tmp.path().to_string_lossy().into_owned()];
        assert_eq!(
            validate_snapshot(
                &snap,
                &snap.meta.scope_fingerprint,
                &roots,
                &["volume:y".into()],
                1
            ),
            Err("VOLUME_CHANGED")
        );
        let denied = tempfile::tempdir().unwrap();
        snap.meta.denied_samples = vec![denied.path().to_string_lossy().into_owned()];
        assert_eq!(
            validate_snapshot(
                &snap,
                &snap.meta.scope_fingerprint,
                &roots,
                &["volume:x".into()],
                1
            ),
            Err("PERMISSION_CHANGED")
        );
    }

    #[test]
    fn incremental_refresh_detects_add_modify_delete_and_move() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("a");
        write(&dir.join("f1.bin"), 300);
        write(&dir.join("f2.bin"), 300);
        let mut snap = sample_snapshot(tmp.path(), 256);
        let before_version = snap.meta.version;
        // modify f1
        write(&dir.join("f1.bin"), 400);
        // delete f2, add f3
        fs::remove_file(dir.join("f2.bin")).unwrap();
        write(&dir.join("f3.bin"), 500);
        let stats = incremental_refresh(&mut snap, &[], None, &|| false).unwrap();
        assert_eq!(stats.updated_files, 1);
        assert_eq!(stats.removed_files, 1);
        assert_eq!(stats.added_files, 1);
        assert_eq!(stats.dirs_enumerated, 1);
        assert!(snap.meta.version > before_version);
        let names: HashSet<_> = snap.files.iter().map(|f| f.name.clone()).collect();
        assert!(names.contains("f1.bin"));
        assert!(names.contains("f3.bin"));
        assert!(!names.contains("f2.bin"));
        let f1 = snap.files.iter().find(|f| f.name == "f1.bin").unwrap();
        assert_eq!(f1.size, 400);
    }

    #[test]
    fn incremental_refresh_does_not_reenumerate_unchanged_many_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let mut subdirs = Vec::new();
        for i in 0..10 {
            let d = root.join(format!("d{i}"));
            fs::create_dir_all(&d).unwrap();
            write(&d.join("f.bin"), 300);
            subdirs.push(d);
        }
        let mut b = SnapshotBuilder::new(SnapshotCollectOptions {
            min_record_bytes: 256,
            ..Default::default()
        });
        let rid = b.add_root_dir(&root, 0);
        for d in &subdirs {
            let did = b.add_dir(d, rid, 0, 0);
            let p = d.join("f.bin");
            let m = fs::symlink_metadata(&p).unwrap();
            b.add_file(did, "f.bin", &p, &m);
        }
        let mut snap = b.finish(
            "s".into(),
            1,
            1,
            1,
            "completed",
            vec![root.to_string_lossy().into_owned()],
            11,
            10,
            3000,
            3000,
            0,
        );
        // Modify one file in place: directory mtime unchanged, only its file
        // stat changes, so only the root dir change check (no entry change)
        // and zero re-enumerations expected.
        write(&subdirs[3].join("f.bin"), 333);
        let stats = incremental_refresh(&mut snap, &[], None, &|| false).unwrap();
        assert_eq!(stats.dirs_enumerated, 0);
        assert_eq!(stats.updated_files, 1);
        assert_eq!(stats.files_checked, 10);
    }
}
