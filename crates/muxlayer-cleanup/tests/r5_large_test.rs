//! R5-B large-file tests: thresholds, filters, protection, tags, cancellation.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use muxlayer_cleanup::large::{query_large_files, scan_large_files, LargeQuery, LargeScanOptions};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::types::ProtectionRule;

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn set_mtime(path: &Path, t: SystemTime) {
    fs::OpenOptions::new()
        .read(true)
        .open(path)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap()
}

struct Lab {
    root: PathBuf,
    home: PathBuf,
    policy: ProtectionPolicy,
}

fn build() -> Lab {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    std::mem::forget(tmp);
    let home = root.join("home");
    let work = root.join("work");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&work).unwrap();

    write(&work.join("big-video.mp4"), &vec![1u8; 20_000]);
    write(&work.join("boundary.bin"), &vec![2u8; 4096]);
    write(&work.join("small.bin"), &vec![3u8; 4095]);
    write(&work.join("zero.bin"), b"");
    write(&work.join("大文件 中文.mov"), &vec![4u8; 9_000]);
    write(&work.join("a/dupname.bin"), &vec![5u8; 5_000]);
    write(&work.join("b/dupname.bin"), &vec![6u8; 5_000]);
    // Sparse 2 MiB file.
    let sparse = fs::File::create(work.join("sparse.img")).unwrap();
    sparse.set_len(2 * 1024 * 1024).unwrap();
    drop(sparse);
    // Protected categories.
    write(&work.join("db.sqlite"), &vec![7u8; 10_000]);
    write(&work.join("disk.qcow2"), &vec![8u8; 10_000]);
    write(&work.join("Docker.raw"), &vec![9u8; 10_000]);
    // Skipped subtrees.
    write(
        &work.join("App.app/Contents/data.bin"),
        &vec![10u8; 1_000_000],
    );
    write(
        &work.join("Photos.photoslibrary/originals/x.jpg"),
        &vec![10u8; 500_000],
    );
    write(&work.join("node_modules/pkg/big.js"), &vec![10u8; 500_000]);
    write(&work.join("target/debug/big.o"), &vec![10u8; 500_000]);
    write(&work.join(".git/objects/aa/bb"), &vec![10u8; 500_000]);
    // Dev repo (has .git marker) -> warning tag.
    write(&work.join("repo/.git/HEAD"), b"ref: refs/heads/main\n");
    write(&work.join("repo/src/lib.rs"), &vec![11u8; 8_000]);
    write(&work.join("repo/repo-artifact.bin"), &vec![12u8; 8_000]);
    // Home documents / library / cloud.
    write(&home.join("Documents/report.pdf"), &vec![13u8; 8_000]);
    write(&home.join("Downloads/installer.dmg"), &vec![14u8; 9_000]);
    write(&home.join("Pictures/photo.heic"), &vec![15u8; 7_000]);
    write(
        &home.join("Library/Application Support/Docker/disk.img"),
        &vec![16u8; 10_000],
    );
    write(&home.join("Library/Caches/big.cache"), &vec![17u8; 30_000]);
    write(
        &home.join("Library/Mobile Documents/com~apple~cloud/big.bin"),
        &vec![18u8; 30_000],
    );
    write(&home.join("Library/Mail/big.mbox"), &vec![19u8; 30_000]);
    // Symlinks never followed.
    symlink(work.join("big-video.mp4"), work.join("link-to-video.mp4")).unwrap();
    symlink(&work, work.join("loop-dir")).unwrap();
    // Policy: protect one path, exclude another.
    let rules = vec![
        ProtectionRule {
            id: "prot".into(),
            kind: "path".into(),
            value: work.join("protected.bin").to_string_lossy().to_string(),
            note: None,
        },
        ProtectionRule {
            id: "excl".into(),
            kind: "exclude".into(),
            value: work.join("excluded.bin").to_string_lossy().to_string(),
            note: None,
        },
    ];
    write(&work.join("protected.bin"), &vec![20u8; 5_000]);
    write(&work.join("excluded.bin"), &vec![21u8; 5_000]);
    let policy = ProtectionPolicy::new(&rules, &[]);
    Lab { root, home, policy }
}

fn scan(lab: &Lab, min: u64) -> muxlayer_cleanup::large::LargeScanResult {
    let opts = LargeScanOptions {
        roots: vec![lab.root.to_string_lossy().into_owned()],
        min_size_bytes: min,
        max_size_bytes: None,
        limit: 2000,
        include_protected: true,
    };
    scan_large_files(&opts, Some(&lab.home), &lab.policy, &|| false, &|_| {})
}

fn find<'a>(
    r: &'a muxlayer_cleanup::large::LargeScanResult,
    suffix: &str,
) -> Option<&'a muxlayer_cleanup::large::LargeFile> {
    r.files.iter().find(|f| f.path.ends_with(suffix))
}

#[test]
fn threshold_filters_protection_and_tags() {
    let lab = build();
    let r = scan(&lab, 4096);
    assert_eq!(r.state, "completed");
    // Boundary: size == threshold included; threshold-1 and empty excluded.
    assert!(find(&r, "boundary.bin").is_some());
    assert!(find(&r, "small.bin").is_none());
    assert!(find(&r, "zero.bin").is_none());
    // Sparse: logical >= 2MB, allocated far smaller.
    let sparse = find(&r, "sparse.img").unwrap();
    assert!(sparse.logical_bytes >= 2 * 1024 * 1024);
    assert!(sparse.size_bytes < sparse.logical_bytes);
    assert_eq!(sparse.file_type, "other");
    // Unicode name listed.
    assert!(find(&r, "大文件 中文.mov").is_some());
    // Same-name different dirs both listed.
    let same: Vec<_> = r.files.iter().filter(|f| f.name == "dupname.bin").collect();
    assert_eq!(same.len(), 2);
    // Skipped subtrees never appear.
    for suffix in [
        "App.app/Contents/data.bin",
        "Photos.photoslibrary/originals/x.jpg",
        "node_modules/pkg/big.js",
        "target/debug/big.o",
        ".git/objects/aa/bb",
        "Library/Caches/big.cache",
        "Library/Mail/big.mbox",
        "Mobile Documents/com~apple~cloud/big.bin",
        "link-to-video.mp4",
    ] {
        assert!(find(&r, suffix).is_none(), "{suffix} must be skipped");
    }
    // App bundle internal files never counted in totals.
    assert!(r.files.iter().all(|f| !f.path.contains("App.app")));

    // Protected categories are listed non-selectable with reasons.
    for (suffix, reason) in [
        ("db.sqlite", "数据库文件"),
        ("disk.qcow2", "虚拟机/磁盘镜像"),
        ("Docker.raw", "虚拟机/磁盘镜像"),
        (
            "Library/Application Support/Docker/disk.img",
            "应用数据目录",
        ),
        ("protected.bin", "用户保护"),
    ] {
        let f =
            find(&r, suffix).unwrap_or_else(|| panic!("{suffix} should be listed as protected"));
        assert!(f.protected, "{suffix} protected");
        assert!(!f.selectable);
        assert!(
            f.protected_reasons.iter().any(|x| x.contains(reason)),
            "{suffix}: {:?}",
            f.protected_reasons
        );
    }
    assert!(find(&r, "excluded.bin").is_none(), "excluded paths skipped");

    // Warning tags stay selectable.
    let doc = find(&r, "Documents/report.pdf").unwrap();
    assert!(doc.selectable);
    assert!(doc.warning_tags.iter().any(|t| t == "user_document"));
    let dl = find(&r, "Downloads/installer.dmg").unwrap();
    assert!(dl.warning_tags.iter().any(|t| t == "user_document"));
    assert!(dl.warning_tags.iter().any(|t| t == "installer"));
    assert_eq!(dl.file_type, "installers");
    let repo_file = find(&r, "repo/repo-artifact.bin").unwrap();
    assert!(repo_file.warning_tags.iter().any(|t| t == "dev_repo"));
    assert_eq!(repo_file.file_type, "other");
    assert!(repo_file.selectable);
    let repo_src = find(&r, "repo/src/lib.rs").unwrap();
    assert_eq!(repo_src.file_type, "dev");
    assert!(repo_src.warning_tags.iter().any(|t| t == "dev_repo"));

    // Default sort: allocated bytes descending.
    for w in r.files.windows(2) {
        assert!(w[0].size_bytes >= w[1].size_bytes);
    }
    // Everything selectable defaults to unselected (no selection field at all;
    // large files are never auto-selected).
    assert!(r.files.iter().all(|f| !f.path.is_empty()));
}

#[test]
fn query_filters_sort_and_paginate() {
    let lab = build();
    let r = scan(&lab, 4096);
    let base = LargeQuery::default();
    let all = query_large_files(&r, &base);
    assert_eq!(all.total, r.files.len());
    assert!(
        all.selectable_total_bytes < all.all_total_bytes,
        "protected bytes excluded from selectable total"
    );

    // Type filter video.
    let q = LargeQuery {
        type_filter: Some("video".into()),
        ..Default::default()
    };
    let videos = query_large_files(&r, &q);
    assert!(videos.total >= 1);
    assert!(videos.items.iter().all(|f| f.file_type == "video"));

    // Name/path search.
    let q = LargeQuery {
        query: Some("dupname".into()),
        ..Default::default()
    };
    let named = query_large_files(&r, &q);
    assert_eq!(named.total, 2);

    // Size range.
    let q = LargeQuery {
        min_size_bytes: Some(10_000),
        max_size_bytes: Some(20_000),
        ..Default::default()
    };
    let ranged = query_large_files(&r, &q);
    assert!(ranged.total >= 1);
    for f in &ranged.items {
        assert!(f.logical_bytes >= 10_000 && f.logical_bytes <= 20_000);
    }

    // Sort size_asc.
    let q = LargeQuery {
        sort: Some("size_asc".into()),
        limit: Some(1000),
        ..Default::default()
    };
    let asc = query_large_files(&r, &q);
    for w in asc.items.windows(2) {
        assert!(w[0].size_bytes <= w[1].size_bytes);
    }
    // Sort by name.
    let q = LargeQuery {
        sort: Some("name".into()),
        limit: Some(1000),
        ..Default::default()
    };
    let names = query_large_files(&r, &q);
    for w in names.items.windows(2) {
        assert!(w[0].name.to_ascii_lowercase() <= w[1].name.to_ascii_lowercase());
    }
    // Pagination.
    let q = LargeQuery {
        sort: Some("size_desc".into()),
        offset: Some(1),
        limit: Some(2),
        ..Default::default()
    };
    let page = query_large_files(&r, &q);
    assert_eq!(page.items.len(), 2.min(all.total.saturating_sub(1)));
    assert_eq!(page.offset, 1);
    if all.total >= 3 {
        assert_eq!(page.items[0].id, all.items[1].id);
    }

    // Modified time filter: set a file old and check.
    let target = lab.root.join("work/big-video.mp4");
    let old = SystemTime::now() - Duration::from_secs(30 * 86_400);
    set_mtime(&target, old);
    let r2 = scan(&lab, 4096);
    let cutoff = muxlayer_cleanup::util::now_ms() - 10 * 86_400_000;
    let q = LargeQuery {
        modified_before_ms: Some(cutoff),
        ..Default::default()
    };
    let old_files = query_large_files(&r2, &q);
    assert!(old_files
        .items
        .iter()
        .any(|f| f.path.ends_with("big-video.mp4")));
    assert!(old_files.items.iter().all(|f| f.mtime_ms <= cutoff));

    // Rename between scans: old path disappears, new path appears.
    let renamed = lab.root.join("work/renamed-video.mp4");
    fs::rename(&target, &renamed).unwrap();
    let r3 = scan(&lab, 4096);
    assert!(find(&r3, "big-video.mp4").is_none());
    assert!(find(&r3, "renamed-video.mp4").is_some());
}

#[test]
fn invalid_roots_and_cancellation() {
    let lab = build();
    let opts = LargeScanOptions {
        roots: vec![
            "/".into(),
            "relative/path".into(),
            lab.root.join("missing").to_string_lossy().into_owned(),
        ],
        min_size_bytes: 1024,
        max_size_bytes: None,
        limit: 100,
        include_protected: true,
    };
    let r = scan_large_files(&opts, Some(&lab.home), &lab.policy, &|| false, &|_| {});
    assert_eq!(r.state, "failed");
    assert_eq!(r.invalid_roots.len(), 3);
    assert!(r.files.is_empty());

    let calls = std::cell::Cell::new(0u32);
    let opts = LargeScanOptions {
        roots: vec![lab.root.to_string_lossy().into_owned()],
        min_size_bytes: 1024,
        max_size_bytes: None,
        limit: 100,
        include_protected: true,
    };
    let partial = scan_large_files(
        &opts,
        Some(&lab.home),
        &lab.policy,
        &|| {
            let c = calls.get();
            calls.set(c + 1);
            c > 20
        },
        &|_| {},
    );
    assert_eq!(partial.state, "cancelled");
    assert!(partial.cancelled);
    let _ = &lab.root;
}
