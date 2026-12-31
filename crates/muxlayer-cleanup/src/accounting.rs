//! Disk accounting primitives (allocated blocks, hardlink dedupe, symlink 0).
//!
//! All display sizes are `st_blocks * 512` (allocated), never logical size.
//! APFS clones/snapshots cannot be distinguished from stat alone and are
//! documented as an estimation boundary (`clone_uncertain`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::inventory::{
    walk_inventory, walk_inventory_serial, EntryKind, InventoryEntry, InventoryErrorKind,
    InventoryOptions, InventorySink, SerialInventoryOptions,
};
use crate::platform::{meta_blocks, meta_dev, meta_ino, meta_nlink};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SizeSummary {
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub symlinks: u64,
    pub hardlinks_deduped: u64,
}

impl SizeSummary {
    pub fn merge(&mut self, other: &SizeSummary) {
        self.allocated_bytes = self.allocated_bytes.saturating_add(other.allocated_bytes);
        self.logical_bytes = self.logical_bytes.saturating_add(other.logical_bytes);
        self.files = self.files.saturating_add(other.files);
        self.symlinks = self.symlinks.saturating_add(other.symlinks);
        self.hardlinks_deduped = self
            .hardlinks_deduped
            .saturating_add(other.hardlinks_deduped);
    }
}

#[derive(Debug, Default)]
pub struct SizeAccumulator {
    seen_inodes: HashSet<(u64, u64)>,
    pub summary: SizeSummary,
}

impl SizeAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a regular file's metadata, deduplicating multi-link inodes so the
    /// same physical blocks are counted once.
    pub fn add_file(&mut self, meta: &fs::Metadata) {
        let key = (meta_dev(meta), meta_ino(meta));
        if meta_nlink(meta) > 1 && !self.seen_inodes.insert(key) {
            self.summary.hardlinks_deduped += 1;
            return;
        }
        self.summary.allocated_bytes = self
            .summary
            .allocated_bytes
            .saturating_add(meta_blocks(meta).saturating_mul(512));
        self.summary.logical_bytes = self.summary.logical_bytes.saturating_add(meta.len());
        self.summary.files += 1;
    }

    pub fn add_symlink(&mut self) {
        self.summary.symlinks += 1;
    }

    pub fn merge(&mut self, other: SizeAccumulator) {
        self.summary.merge(&other.summary);
        for key in other.seen_inodes {
            self.seen_inodes.insert(key);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DirSummary {
    pub size: SizeSummary,
    pub newest_mtime_ms: Option<i64>,
    pub newest_source_mtime_ms: Option<i64>,
    pub error: Option<String>,
}

/// Summarize one directory tree without following symlinks and without
/// crossing into other filesystems. Permission errors are reported as errors,
/// never silently treated as empty.
pub fn summarize_dir(path: &Path, skip: &dyn Fn(&Path) -> bool) -> DirSummary {
    summarize_dir_cancellable(path, skip, None)
}

/// Fast path when no path exclusion filter is needed (skips per-entry path
/// construction). Same semantics as `summarize_dir_cancellable` with `|_| false`.
pub fn summarize_dir_fast(path: &Path) -> DirSummary {
    // No cancellation callback -> safe to use bounded parallel workers.
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().min(4))
        .unwrap_or(1)
        .max(1);
    let opts = InventoryOptions {
        root: path,
        concurrency: workers,
        same_device: true,
        skip: None,
        cancel: None,
        disable_dataless_materialization: true,
    };
    walk_inventory::<AccountingSink>(&opts).sink.into_summary()
}

pub fn summarize_dir_cancellable_fast(
    path: &Path,
    cancel: Option<&dyn Fn() -> bool>,
) -> DirSummary {
    if cancel.is_none() {
        return summarize_dir_fast(path);
    }
    let opts = SerialInventoryOptions {
        root: path,
        same_device: true,
        skip: None,
        cancel,
        disable_dataless_materialization: true,
        entries_counter: None,
    };
    walk_inventory_serial::<AccountingSink>(&opts).sink.into_summary()
}

/// Summarize a directory tree with an optional cancellation check. When
/// cancelled, `error` is set to `Some("已取消")` and a partial summary is
/// returned; callers must treat it as aborted, never as a complete size.
pub fn summarize_dir_cancellable(
    path: &Path,
    skip: &dyn Fn(&Path) -> bool,
    cancel: Option<&dyn Fn() -> bool>,
) -> DirSummary {
    let opts = SerialInventoryOptions {
        root: path,
        same_device: true,
        skip: Some(skip),
        cancel,
        disable_dataless_materialization: true,
        entries_counter: None,
    };
    let walk = walk_inventory_serial::<AccountingSink>(&opts);
    walk.sink.into_summary()
}

#[derive(Default)]
struct AccountingSink {
    single_allocated: u64,
    single_logical: u64,
    single_files: u64,
    /// Multi-link files keyed by (dev, ino); merged across workers so the same
    /// file object is never counted twice even if enumerated from two dirs.
    multi: HashMap<(u64, u64), (u64, u64)>,
    multi_occurrences: u64,
    symlinks: u64,
    newest_mtime_ms: Option<i64>,
    error: Option<String>,
}

impl AccountingSink {
    fn into_summary(mut self) -> DirSummary {
        let mut allocated = self.single_allocated;
        let mut logical = self.single_logical;
        let mut files = self.single_files;
        for (alloc, log) in self.multi.values() {
            allocated = allocated.saturating_add(*alloc);
            logical = logical.saturating_add(*log);
            files += 1;
        }
        let hardlinks_deduped = self
            .multi_occurrences
            .saturating_sub(self.multi.len() as u64);
        DirSummary {
            size: SizeSummary {
                allocated_bytes: allocated,
                logical_bytes: logical,
                files,
                symlinks: self.symlinks,
                hardlinks_deduped,
            },
            newest_mtime_ms: self.newest_mtime_ms,
            newest_source_mtime_ms: None,
            error: self.error.take(),
        }
    }
}

impl InventorySink for AccountingSink {
    fn record(&mut self, _parent: &Path, entry: &InventoryEntry<'_>) {
        match entry.kind {
            EntryKind::File => {
                if entry.nlink > 1 {
                    self.multi_occurrences = self.multi_occurrences.saturating_add(1);
                    self.multi
                        .entry((entry.dev, entry.ino))
                        .or_insert((entry.allocated_bytes, entry.logical_bytes));
                } else {
                    self.single_files = self.single_files.saturating_add(1);
                    self.single_allocated =
                        self.single_allocated.saturating_add(entry.allocated_bytes);
                    self.single_logical = self.single_logical.saturating_add(entry.logical_bytes);
                }
                if let Some(ns) = entry.mtime_ns {
                    let ms = ns / 1_000_000;
                    self.newest_mtime_ms = Some(self.newest_mtime_ms.map_or(ms, |cur| cur.max(ms)));
                }
            }
            EntryKind::Symlink => {
                self.symlinks = self.symlinks.saturating_add(1);
            }
            EntryKind::Dir | EntryKind::Other => {}
        }
    }

    fn record_error(&mut self, path: &Path, _kind: InventoryErrorKind, message: &str) {
        if self.error.is_none() {
            self.error = Some(format!("{}: {message}", path.display()));
        }
    }

    fn merge(&mut self, other: Self) {
        self.single_allocated = self.single_allocated.saturating_add(other.single_allocated);
        self.single_logical = self.single_logical.saturating_add(other.single_logical);
        self.single_files = self.single_files.saturating_add(other.single_files);
        self.multi_occurrences = self
            .multi_occurrences
            .saturating_add(other.multi_occurrences);
        for (k, v) in other.multi {
            self.multi.entry(k).or_insert(v);
        }
        self.symlinks = self.symlinks.saturating_add(other.symlinks);
        if let Some(ms) = other.newest_mtime_ms {
            self.newest_mtime_ms = Some(self.newest_mtime_ms.map_or(ms, |cur| cur.max(ms)));
        }
        if self.error.is_none() {
            self.error = other.error;
        }
    }
}

/// Summarize a single regular file; symlinks/non-regular return None.
pub fn stat_file(path: &Path) -> Option<SizeSummary> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let mut acc = SizeAccumulator::new();
    acc.add_file(&meta);
    Some(acc.summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    fn base(tmp: &TempDir) -> std::path::PathBuf {
        fs::canonicalize(tmp.path()).unwrap()
    }

    #[test]
    fn hardlinks_are_counted_once_and_symlinks_are_zero() {
        let tmp = TempDir::new().unwrap();
        let root = base(&tmp);
        let dir = root.join("d");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.bin"), vec![1u8; 4096]).unwrap();
        fs::hard_link(dir.join("a.bin"), dir.join("b.bin")).unwrap();
        let outside = root.join("outside.bin");
        fs::write(&outside, vec![2u8; 8192]).unwrap();
        symlink(&outside, dir.join("link.bin")).unwrap();

        let summary = summarize_dir_fast(&dir);
        assert!(summary.error.is_none());
        assert_eq!(
            summary.size.files, 1,
            "hardlink duplicate is not a second file"
        );
        assert_eq!(summary.size.hardlinks_deduped, 1);
        assert_eq!(summary.size.symlinks, 1);
        assert!(summary.size.allocated_bytes >= 4096);
        assert!(
            summary.size.allocated_bytes < 12288,
            "symlink target must not be counted"
        );
    }

    #[test]
    fn sparse_file_uses_allocated_blocks_not_logical_size() {
        let tmp = TempDir::new().unwrap();
        let root = base(&tmp);
        let file = root.join("sparse.bin");
        fs::File::create(&file)
            .unwrap()
            .set_len(16 * 1024 * 1024)
            .unwrap();
        let summary = stat_file(&file).unwrap();
        assert_eq!(summary.logical_bytes, 16 * 1024 * 1024);
        assert!(summary.allocated_bytes < summary.logical_bytes);
        assert_eq!(summary.files, 1);
    }

    #[test]
    fn symlink_is_not_followed_by_stat_file() {
        let tmp = TempDir::new().unwrap();
        let root = base(&tmp);
        let real = root.join("real");
        fs::write(&real, vec![0u8; 2048]).unwrap();
        let link = root.join("link");
        symlink(&real, &link).unwrap();
        assert!(stat_file(&link).is_none());
    }
}
