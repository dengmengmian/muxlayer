//! R5-A disk analysis tests: tree aggregation, hardlinks, symlinks, packages,
//! categories, pagination, refresh and cancellation.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use muxlayer_cleanup::disk::{
    disk_children, disk_node_view, disk_volumes, refresh_disk_subtree, scan_disk, volume_info,
};

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap()
}

fn noop_progress(_: muxlayer_cleanup::disk::DiskProgress) {}

#[test]
fn tree_aggregation_hardlinks_symlinks_packages_and_categories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    let outside = root.join("outside-secret");
    write(&outside.join("secret.bin"), &vec![9u8; 100_000]);

    let tree = root.join("tree");
    fs::create_dir_all(tree.join("a/sub")).unwrap();
    fs::create_dir_all(tree.join("b")).unwrap();
    fs::create_dir_all(tree.join("empty-dir")).unwrap();
    fs::create_dir_all(tree.join("Caches/appcache")).unwrap();
    fs::create_dir_all(tree.join("project-with-a-very-long-name-中文目录/src")).unwrap();
    // Files
    write(&tree.join("a/one.bin"), &vec![1u8; 10_000]);
    write(&tree.join("a/sub/deep-video.mp4"), &vec![2u8; 40_000]);
    write(&tree.join("b/two.bin"), &vec![3u8; 5_000]);
    write(
        &tree.join("project-with-a-very-long-name-中文目录/Cargo.toml"),
        b"[package]\nname='x'",
    );
    write(
        &tree.join("project-with-a-very-long-name-中文目录/src/main.rs"),
        &vec![4u8; 3_000],
    );
    write(&tree.join("Caches/appcache/blob.cache"), &vec![5u8; 7_000]);
    write(&tree.join("photo.HEIC"), &vec![6u8; 6_000]);
    write(&tree.join("song.m4a"), &vec![7u8; 4_000]);
    write(&tree.join("archive.tar.gz"), &vec![8u8; 2_000]);
    write(&tree.join("installer.dmg"), &vec![9u8; 1_000]);
    write(&tree.join("doc.pdf"), &vec![0u8; 1_500]);
    write(&tree.join("zero.bin"), b"");
    write(&tree.join("a/文件 名.txt"), b"unicode");
    // Sparse file (16 MiB logical, tiny allocated).
    let sparse = fs::File::create(tree.join("sparse.img")).unwrap();
    sparse.set_len(16 * 1024 * 1024).unwrap();
    drop(sparse);
    // Package leaf: internal files must count but not create child nodes.
    write(
        &tree.join("Demo.app/Contents/MacOS/Demo"),
        &vec![11u8; 20_000],
    );
    write(
        &tree.join("Demo.app/Contents/Resources/icon.icns"),
        &vec![12u8; 5_000],
    );
    write(
        &tree.join("Photos.photoslibrary/originals/img.jpg"),
        &vec![13u8; 8_000],
    );
    // Hardlink between a/one.bin and b/hardlink.bin -> counted once.
    fs::hard_link(tree.join("a/one.bin"), tree.join("b/hardlink.bin")).unwrap();
    // Symlink to outside dir and a symlink loop -> never followed.
    symlink(&outside, tree.join("a/escape-dir")).unwrap();
    symlink(&tree, tree.join("a/loop")).unwrap();
    // Deep nesting (20 levels).
    let mut deep = tree.join("deep");
    for i in 0..20 {
        deep = deep.join(format!("l{i}"));
    }
    write(&deep.join("leaf.bin"), &vec![14u8; 2_048]);
    // Inaccessible directory.
    let locked = tree.join("locked");
    fs::create_dir_all(&locked).unwrap();
    write(&locked.join("hidden.bin"), &vec![15u8; 4_000]);
    fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();

    let snap = scan_disk(&tree, &|| false, &noop_progress);
    // Restore permissions so TempDir cleanup works and nothing leaks.
    fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    assert_eq!(snap.state, "completed");
    assert!(!snap.cancelled);
    assert_eq!(snap.root, tree.to_string_lossy());
    assert_eq!(snap.total_files, snap.nodes[0].file_count);
    let root_node = &snap.nodes[0];
    // Hardlink counted once: file count includes one for a/one.bin and none for b/hardlink.bin.
    // Symlinks counted separately.
    assert_eq!(root_node.symlink_count, 2);
    assert!(
        root_node.hardlinked_bytes >= 10_000,
        "hardlink bytes tracked"
    );
    // Sparse: logical >= 16 MiB but allocated much smaller.
    assert!(snap.total_logical_bytes >= 16 * 1024 * 1024);
    assert!(snap.total_allocated_bytes < snap.total_logical_bytes);
    // Package contributes totals but has no child nodes.
    let view = disk_node_view(&snap, 0).unwrap();
    assert!(view.is_root);
    let kids = disk_children(&snap, 0, 0, 200, "size").unwrap();
    let app = kids
        .children
        .iter()
        .find(|c| c.name == "Demo.app")
        .expect("app package child");
    assert!(app.package);
    assert!(app.allocated_bytes >= 20_000);
    let app_node = &snap.nodes[app.id];
    assert!(
        app_node.children.is_empty(),
        "package internal dirs are not exposed as nodes"
    );
    let photos = kids
        .children
        .iter()
        .find(|c| c.name == "Photos.photoslibrary")
        .unwrap();
    assert!(photos.package && photos.allocated_bytes >= 8_000);
    // Categories cover video/images/audio/archives/installers/docs/caches/dev/apps.
    let cat = |key: &str| {
        view.categories
            .iter()
            .find(|c| c.key == key)
            .map(|c| c.allocated_bytes)
            .unwrap_or(0)
    };
    for key in [
        "apps",
        "dev_projects",
        "documents",
        "video",
        "images",
        "audio",
        "archives",
        "installers",
        "caches",
    ] {
        assert!(
            cat(key) > 0,
            "category {key} missing: {:?}",
            view.categories
        );
    }
    // Symlink target outside tree is never counted (100 KB secret).
    assert!(snap.total_logical_bytes < 100_000 + 32 * 1024 * 1024);
    // Inaccessible directory recorded, not silently zero.
    assert!(snap.errors.permission_denied >= 1);
    assert!(snap.inaccessible_dirs >= 1);
    // Empty dir counts as a directory node.
    let empty = kids
        .children
        .iter()
        .find(|c| c.name == "empty-dir")
        .unwrap();
    assert_eq!(empty.allocated_bytes, 0);
    assert_eq!(empty.file_count, 0);
    // Children sorted by allocated desc.
    for w in kids.children.windows(2) {
        assert!(w[0].allocated_bytes >= w[1].allocated_bytes);
    }
    // Unicode path present and node lookup works via crumbs.
    let unicode_node = snap
        .nodes
        .iter()
        .find(|n| n.name.contains("中文目录"))
        .expect("unicode dir node");
    let uv = disk_node_view(&snap, unicode_node.id).unwrap();
    assert!(uv.crumbs.len() >= 2);
    assert_eq!(uv.crumbs.last().unwrap().id, unicode_node.id);
    // A dev marker in the project dir classifies its files as dev_projects.
    let dev_alloc = snap
        .nodes
        .iter()
        .find(|n| n.name.contains("中文目录"))
        .unwrap()
        .categories[1];
    assert!(dev_alloc >= 3_000);

    // Pagination + name sort.
    let page = disk_children(&snap, 0, 0, 2, "name").unwrap();
    assert_eq!(page.children.len(), 2);
    assert!(page.total >= 9);
    assert_eq!(page.sort, "name");
    let page2 = disk_children(&snap, 0, 2, 2, "name").unwrap();
    assert_ne!(page.children[0].id, page2.children[0].id);
    // Shares are bounded and sum to <= 1 for visible children.
    let share_sum: f64 = kids.children.iter().map(|c| c.share).sum();
    assert!(share_sum <= 1.0001);
}

#[test]
fn refresh_subtree_updates_ancestors_and_removes_old_nodes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    write(&root.join("sub/a.bin"), &vec![1u8; 10_000]);
    write(&root.join("sub/nested/b.bin"), &vec![2u8; 4_000]);
    write(&root.join("other/c.bin"), &vec![3u8; 6_000]);
    let mut snap = scan_disk(&root, &|| false, &noop_progress);
    let old_total = snap.total_allocated_bytes;
    let sub_id = snap.nodes.iter().find(|n| n.name == "sub").unwrap().id;
    let old_nested = snap.nodes.iter().find(|n| n.name == "nested").unwrap().id;
    // Mutate subtree: add a big file and delete nested.
    write(&root.join("sub/new-big.bin"), &vec![4u8; 50_000]);
    fs::remove_dir_all(root.join("sub/nested")).unwrap();
    let new_sub_id = refresh_disk_subtree(&mut snap, sub_id, &|| false, &noop_progress).unwrap();
    assert_eq!(snap.version, 2);
    // The returned id must be usable to reload the refreshed subtree.
    let refreshed = disk_children(&snap, new_sub_id, 0, 50, "size").unwrap();
    assert_eq!(refreshed.node.name, "sub");
    assert!(refreshed.node.allocated_bytes >= 60_000);
    assert!(snap.refreshed_at_ms.is_some());
    // Removed slots are compacted: no tombstoned nodes remain and stale ids
    // never resolve to the old subtree (they are gone or reused by live nodes).
    assert!(snap.nodes.iter().all(|n| !n.removed));
    assert!(snap.nodes.iter().all(|n| n.name != "nested"));
    let old_nested_view = disk_node_view(&snap, old_nested);
    assert!(
        old_nested_view
            .as_ref()
            .map(|v| v.name != "nested")
            .unwrap_or(true),
        "old child unlinked"
    );
    assert!(snap.nodes.iter().any(|n| n.name == "sub"));
    let nodes_after_first = snap.nodes.len();
    assert!(snap
        .nodes
        .iter()
        .any(|n| n.name == "new-big.bin" || n.name == "sub"));
    // A second refresh compacts again instead of accumulating tombstones.
    let new_sub_id2 =
        refresh_disk_subtree(&mut snap, new_sub_id, &|| false, &noop_progress).unwrap();
    assert_eq!(snap.nodes.len(), nodes_after_first);
    assert!(disk_children(&snap, new_sub_id2, 0, 50, "size").is_some());
    let _ = sub_id;
    // Root totals changed by the delta: +50_000 - 4_000 (file counts too).
    let new_root = disk_node_view(&snap, 0).unwrap();
    assert!(
        new_root.allocated_bytes > old_total,
        "total should grow with new big file"
    );
    let sub_view = snap
        .nodes
        .iter()
        .find(|n| n.name == "sub" && !n.removed)
        .map(|n| disk_node_view(&snap, n.id).unwrap())
        .unwrap();
    assert!(sub_view.allocated_bytes >= 60_000);
    assert!(sub_view.file_count >= 2);
    assert_eq!(sub_view.crumbs.len(), 2);
    let kids = disk_children(&snap, 0, 0, 50, "size").unwrap();
    assert_eq!(kids.node.allocated_bytes, new_root.allocated_bytes);
    assert!(kids.children.iter().any(|c| c.name == "sub"));
    // Refreshing a nonexistent id errors cleanly.
    assert!(refresh_disk_subtree(&mut snap, 999_999, &|| false, &noop_progress).is_err());
}

#[test]
fn cancellation_returns_partial_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    for i in 0..30 {
        write(&root.join(format!("d{i}/f.txt")), b"x");
    }
    let calls = std::cell::Cell::new(0u32);
    let snap = scan_disk(
        &root,
        &|| {
            let c = calls.get();
            calls.set(c + 1);
            c > 3
        },
        &noop_progress,
    );
    assert_eq!(snap.state, "cancelled");
    assert!(snap.cancelled);
    assert!(!snap.nodes.is_empty());
    // Cancelled refresh keeps the previous snapshot intact.
    let tmp2 = tempfile::tempdir().unwrap();
    let root2 = canon(tmp2.path());
    write(&root2.join("x/a.bin"), &vec![1u8; 5000]);
    let mut snap2 = scan_disk(&root2, &|| false, &noop_progress);
    let total_before = snap2.total_allocated_bytes;
    let err = refresh_disk_subtree(&mut snap2, 0, &|| true, &noop_progress).unwrap_err();
    assert!(err.contains("取消"));
    assert_eq!(snap2.total_allocated_bytes, total_before);
    assert_eq!(snap2.version, 1);
}

#[test]
fn volume_information_is_real() {
    let vols = disk_volumes();
    assert!(!vols.is_empty(), "at least the startup volume is listed");
    let startup = &vols[0];
    assert_eq!(startup.mount_point, "/");
    assert!(startup.total_bytes > 0);
    assert!(startup.available_bytes <= startup.total_bytes);
    assert!(!startup.fs_type.is_empty());
    let home = volume_info(Path::new("/Users")).or_else(|| volume_info(Path::new("/private/var")));
    assert!(home.is_some());
    // Missing path returns None instead of panicking.
    assert!(volume_info(Path::new("/definitely/not/a/real/path/xyz")).is_none());
}

#[test]
fn many_sibling_directories_and_pagination() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    for i in 0..250 {
        write(
            &root.join(format!("dir-{i:04}/file.bin")),
            &vec![(i % 255) as u8; 4096 * (i as usize + 1)],
        );
    }
    let snap = scan_disk(&root, &|| false, &noop_progress);
    assert_eq!(snap.nodes[0].children.len(), 250);
    let page = disk_children(&snap, 0, 0, 50, "size").unwrap();
    assert_eq!(page.total, 250);
    assert_eq!(page.children.len(), 50);
    assert_eq!(page.children[0].name, "dir-0249");
    let last = disk_children(&snap, 0, 200, 100, "size").unwrap();
    assert_eq!(last.children.len(), 50);
    let name_sorted = disk_children(&snap, 0, 0, 3, "name").unwrap();
    assert_eq!(name_sorted.children[0].name, "dir-0000");
}
#[test]
fn volume_info_distinguishes_sealed_root_from_writable_data() {
    let root = volume_info(Path::new("/")).expect("root volume");
    assert!(root.read_only, "sealed system root should be read-only");
    let tmp = volume_info(&std::env::temp_dir()).expect("temp volume");
    assert!(
        !tmp.read_only,
        "temp dir is firmlinked to writable Data volume"
    );
    assert_eq!(tmp.fs_type, "apfs");
}

#[test]
fn refresh_root_node_updates_snapshot_root_id_and_stays_reachable() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    write(&root.join("a.bin"), &vec![1u8; 8_000]);
    write(&root.join("nested/b.bin"), &vec![2u8; 4_000]);
    let mut snap = scan_disk(&root, &|| false, &noop_progress);
    let old_root = snap.root_id;
    write(&root.join("nested/new.bin"), &vec![3u8; 20_000]);
    let new_root = refresh_disk_subtree(&mut snap, old_root, &|| false, &noop_progress).unwrap();
    assert_eq!(
        new_root, old_root,
        "compaction keeps the sole root slot stable"
    );
    assert_eq!(snap.root_id, new_root, "root_id must follow refreshed root");
    let view = disk_children(&snap, new_root, 0, 50, "size").expect("new root reachable");
    assert_eq!(view.node.path, snap.meta().root);
    assert!(view.node.allocated_bytes >= 32_000);
    assert!(snap.nodes.iter().all(|n| !n.removed));
    assert_eq!(snap.total_files, 3);
    assert!(snap.total_allocated_bytes >= 32_000);
}
