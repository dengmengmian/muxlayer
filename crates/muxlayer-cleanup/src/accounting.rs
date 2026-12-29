//! Disk accounting primitives (allocated blocks, hardlink dedupe, symlink 0).
//!
//! All display sizes are `st_blocks * 512` (allocated), never logical size.
//! APFS clones/snapshots cannot be distinguished from stat alone and are
//! documented as an estimation boundary (`clone_uncertain`).

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use walkdir::WalkDir;

use crate::platform::{meta_blocks, meta_dev, meta_ino, meta_mtime_ms, meta_nlink};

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

/// Summarize a directory tree with an optional cancellation check. When
/// cancelled, `error` is set to `Some("已取消")` and a partial summary is
/// returned; callers must treat it as aborted, never as a complete size.
pub fn summarize_dir_cancellable(
    path: &Path,
    skip: &dyn Fn(&Path) -> bool,
    cancel: Option<&dyn Fn() -> bool>,
) -> DirSummary {
    let mut acc = SizeAccumulator::new();
    let mut newest_mtime_ms: Option<i64> = None;
    let mut error: Option<String> = None;
    let mut first_error: Option<String> = None;
    let walker = WalkDir::new(path)
        .follow_links(false)
        .same_file_system(true)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            !skip(entry.path())
        });
    for entry in walker {
        if cancel.map(|f| f()).unwrap_or(false) {
            error = Some("已取消".to_string());
            break;
        }
        match entry {
            Ok(entry) => {
                if entry.depth() == 0 {
                    continue;
                }
                let file_type = entry.file_type();
                if file_type.is_symlink() {
                    acc.add_symlink();
                } else if file_type.is_file() {
                    match entry.metadata() {
                        Ok(meta) => {
                            acc.add_file(&meta);
                            let ms = meta_mtime_ms(&meta);
                            newest_mtime_ms = Some(newest_mtime_ms.map_or(ms, |cur| cur.max(ms)));
                        }
                        Err(e) => {
                            if first_error.is_none() {
                                first_error = Some(format!("{}: {e}", entry.path().display()));
                            }
                            error = first_error.clone();
                        }
                    }
                }
            }
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(format!("{}: {e}", e));
                }
                error = first_error.clone();
            }
        }
    }
    DirSummary {
        size: acc.summary,
        newest_mtime_ms,
        newest_source_mtime_ms: None,
        error,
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

        let summary = summarize_dir(&dir, &|_| false);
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
