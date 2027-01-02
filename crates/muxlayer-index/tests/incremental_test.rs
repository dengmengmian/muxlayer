use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use muxlayer_index::db::IndexDb;
use muxlayer_index::incremental::DirtyDir;
use muxlayer_index::query::{dump_entries, summary, top_directories};
use muxlayer_index::sync::{build_full_index, sync_scope, SyncOutcome, SyncRequest};
use muxlayer_index::writer::ScopeSpec;
use tempfile::TempDir;

struct Harness {
    tmp: TempDir,
    base: PathBuf,
    root: PathBuf,
    spec: ScopeSpec,
    db: IndexDb,
}

static PARITY_SEQ: AtomicU64 = AtomicU64::new(0);

fn setup(extra: impl FnOnce(&Path)) -> Harness {
    let tmp = TempDir::new().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let root = base.join("root");
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::create_dir_all(root.join("c")).unwrap();
    fs::write(root.join("a/one.bin"), vec![1u8; 64 * 1024]).unwrap();
    fs::write(root.join("a/b/two.bin"), vec![2u8; 128 * 1024]).unwrap();
    fs::write(root.join("c/three.bin"), vec![3u8; 32 * 1024]).unwrap();
    extra(&root);
    let db_path = base.join("index.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    build_full_index(&mut db, &spec, 4, None, "{}", None).unwrap();
    Harness {
        tmp,
        base,
        root,
        spec,
        db,
    }
}

impl Harness {
    fn refresh(&mut self, paths: &[PathBuf]) -> SyncOutcome {
        let dirty: Vec<DirtyDir> = paths
            .iter()
            .map(|p| DirtyDir::new(p.clone(), "test"))
            .collect();
        sync_scope(
            &mut self.db,
            &SyncRequest {
                scope: self.spec.clone(),
                full_rebuild: false,
                dirty,
                events_lost: false,
                coverage_json: "{}".into(),
                cursor: None,
                concurrency: 4,
                exclude_paths: Vec::new(),
                coverage_context: Default::default(),
            },
            None,
        )
        .unwrap()
    }

    fn refresh_recursive(&mut self, path: &Path, reason: &str) -> SyncOutcome {
        sync_scope(
            &mut self.db,
            &SyncRequest {
                scope: self.spec.clone(),
                full_rebuild: false,
                dirty: vec![DirtyDir::recursive(path.to_path_buf(), reason)],
                events_lost: false,
                coverage_json: "{}".into(),
                cursor: None,
                concurrency: 4,
                exclude_paths: Vec::new(),
                coverage_context: Default::default(),
            },
            None,
        )
        .unwrap()
    }

    fn assert_parity(&self) {
        let seq = PARITY_SEQ.fetch_add(1, Ordering::SeqCst);
        let fresh_path = self.base.join(format!("parity-{seq}.sqlite"));
        let mut fresh = IndexDb::open(&fresh_path).unwrap();
        build_full_index(&mut fresh, &self.spec, 4, None, "{}", None).unwrap();
        let a = dump_entries(&self.db.conn, &self.spec.scope_fingerprint).unwrap();
        let b = dump_entries(&fresh.conn, &self.spec.scope_fingerprint).unwrap();
        if a != b {
            let pa: Vec<&str> = a.iter().map(|e| e.path.as_str()).collect();
            let pb: Vec<&str> = b.iter().map(|e| e.path.as_str()).collect();
            panic!(
                "incremental result differs from full scan\nonly incremental: {:?}\nonly full: {:?}",
                pa.iter().filter(|p| !pb.contains(p)).collect::<Vec<_>>(),
                pb.iter().filter(|p| !pa.contains(p)).collect::<Vec<_>>()
            );
        }
        let sa = summary(&self.db.conn, &self.spec.scope_fingerprint)
            .unwrap()
            .unwrap();
        let sb = summary(&fresh.conn, &self.spec.scope_fingerprint)
            .unwrap()
            .unwrap();
        assert_eq!(sa.files, sb.files, "files parity");
        assert_eq!(sa.dirs, sb.dirs, "dirs parity");
        assert_eq!(sa.symlinks, sb.symlinks, "symlinks parity");
        assert_eq!(sa.logical_bytes, sb.logical_bytes, "logical parity");
        assert_eq!(sa.allocated_bytes, sb.allocated_bytes, "allocated parity");
        assert_eq!(sa.shared_bytes, sb.shared_bytes, "shared parity");
        assert_eq!(sa.unknown_bytes, sb.unknown_bytes, "unknown parity");
        assert_eq!(
            sa.estimated_physical_releasable_bytes, sb.estimated_physical_releasable_bytes,
            "reclaimable parity"
        );
        assert_eq!(sa.hardlinks_deduped, sb.hardlinks_deduped, "hardlink parity");
        let simplify = |rows: Vec<muxlayer_index::query::IndexedDirRow>| {
            let mut v: Vec<(String, u64, u64, u64, u64)> = rows
                .into_iter()
                .map(|r| {
                    (
                        r.path,
                        r.total_allocated,
                        r.total_logical,
                        r.file_count,
                        r.dir_count,
                    )
                })
                .collect();
            v.sort();
            v
        };
        let da = simplify(top_directories(&self.db.conn, &self.spec.scope_fingerprint, 200).unwrap());
        let dbb = simplify(top_directories(&fresh.conn, &self.spec.scope_fingerprint, 200).unwrap());
        assert_eq!(da, dbb, "directory aggregate parity");
    }
}

// 01 no change recheck
#[test]
fn scenario_01_no_change_recheck() {
    let mut h = setup(|_| {});
    let before = summary(&h.db.conn, &h.spec.scope_fingerprint).unwrap().unwrap();
    let out = h.refresh(&[]);
    assert_eq!(out.mode, "incremental");
    let rep = out.incremental.unwrap();
    assert_eq!(rep.entries_added, 0);
    assert_eq!(rep.entries_updated, 0);
    assert_eq!(rep.entries_removed, 0);
    assert_eq!(rep.accounting_mode, "reused");
    let after = summary(&h.db.conn, &h.spec.scope_fingerprint).unwrap().unwrap();
    assert_eq!(before.files, after.files);
    assert_eq!(before.allocated_bytes, after.allocated_bytes);
    h.assert_parity();
}

// 02 add single file
#[test]
fn scenario_02_add_single_file() {
    let mut h = setup(|_| {});
    fs::write(h.root.join("a/new.bin"), vec![4u8; 16 * 1024]).unwrap();
    let out = h.refresh(&[h.root.join("a")]);
    let rep = out.incremental.unwrap();
    assert!(rep.entries_added >= 1);
    assert_eq!(rep.accounting_mode, "incremental_delta", "plain file add uses delta accounting");
    assert!(!rep.changes.truncated);
    assert!(rep.changes.added_entries.iter().any(|e| e.path.ends_with("a/new.bin") && e.kind == "file"));
    assert!(rep.changes.changed_directories.iter().any(|p| p.ends_with("a")));
    assert!(rep.changes.previous_generation > 0);
    assert_eq!(rep.changes.new_generation, rep.generation);
    h.assert_parity();
}

// 03 delete single file
#[test]
fn scenario_03_delete_single_file() {
    let mut h = setup(|_| {});
    fs::remove_file(h.root.join("a/one.bin")).unwrap();
    let out = h.refresh(&[h.root.join("a")]);
    let rep = out.incremental.unwrap();
    assert!(rep.entries_removed >= 1);
    assert!(rep.changes.removed_entries.iter().any(|e| e.path.ends_with("a/one.bin")));
    h.assert_parity();
}

// 04 modify file size
#[test]
fn scenario_04_modify_file_size() {
    let mut h = setup(|_| {});
    fs::write(h.root.join("a/one.bin"), vec![9u8; 200 * 1024]).unwrap();
    let out = h.refresh(&[h.root.join("a")]);
    let rep = out.incremental.unwrap();
    assert!(rep.entries_updated >= 1);
    assert_eq!(rep.accounting_mode, "incremental_delta", "size update uses delta accounting");
    let updated = rep
        .changes
        .updated_entries
        .iter()
        .find(|e| e.path.ends_with("a/one.bin"))
        .expect("updated file recorded in ChangeSet");
    assert_eq!(updated.old_size, Some(64 * 1024));
    assert_eq!(updated.new_size, Some(200 * 1024));
    h.assert_parity();
}

// 05 content change with same size
#[test]
fn scenario_05_content_change_same_size() {
    let mut h = setup(|_| {});
    let p = h.root.join("a/one.bin");
    let mut bytes = vec![8u8; 64 * 1024];
    fs::write(&p, &bytes).unwrap();
    h.refresh(&[h.root.join("a")]);
    let before = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    bytes[0] = 1;
    fs::write(&p, &bytes).unwrap();
    let out = h.refresh(&[h.root.join("a")]);
    assert!(out.incremental.unwrap().entries_updated >= 1);
    let after = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    let e0 = before.iter().find(|e| e.path.ends_with("a/one.bin")).unwrap();
    let e1 = after.iter().find(|e| e.path.ends_with("a/one.bin")).unwrap();
    assert_eq!(e0.logical_bytes, e1.logical_bytes);
    assert_ne!(e0.ctime_ns, e1.ctime_ns, "ctime must change");
    h.assert_parity();
}

// 06 mtime restored after content change
#[test]
fn scenario_06_restored_mtime() {
    let mut h = setup(|_| {});
    let p = h.root.join("a/one.bin");
    let original = fs::metadata(&p).unwrap().modified().unwrap();
    let len = fs::metadata(&p).unwrap().len();
    let mut data = vec![6u8; len as usize];
    data[0] = 7;
    fs::write(&p, &data).unwrap();
    fs::OpenOptions::new().write(true).open(&p).unwrap().set_modified(original).unwrap();
    assert_eq!(fs::metadata(&p).unwrap().modified().unwrap(), original);
    let out = h.refresh(&[h.root.join("a")]);
    assert!(out.incremental.unwrap().entries_updated >= 1);
    let dump = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    let entry = dump.iter().find(|e| e.path.ends_with("a/one.bin")).unwrap();
    assert_eq!(entry.mtime_ns, fs_meta_mtime_ns(&p));
    assert_ne!(entry.ctime_ns, None);
    h.assert_parity();
}

fn fs_meta_mtime_ns(p: &Path) -> Option<i64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata(p).ok()?;
        Some(m.mtime() * 1_000_000_000 + m.mtime_nsec())
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        None
    }
}

// 07 move directory (whole subtree)
#[test]
fn scenario_07_directory_move() {
    let mut h = setup(|root| {
        fs::create_dir_all(root.join("move/me")).unwrap();
        fs::write(root.join("move/me/f.bin"), vec![1u8; 4096]).unwrap();
    });
    fs::rename(h.root.join("move"), h.root.join("moved")).unwrap();
    let out = h.refresh(&[h.root.clone(), h.root.join("moved")]);
    assert_eq!(out.mode, "incremental");
    h.assert_parity();
    let dump = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(dump.iter().any(|e| e.path.ends_with("moved/me/f.bin")));
    assert!(!dump.iter().any(|e| e.path.ends_with("move/me/f.bin")));
}

// 08 large directory rename
#[test]
fn scenario_08_large_directory_rename() {
    let mut h = setup(|root| {
        let dir = root.join("big");
        fs::create_dir_all(&dir).unwrap();
        for i in 0..200 {
            fs::write(dir.join(format!("f{i}.bin")), vec![(i % 255) as u8; 1024]).unwrap();
        }
    });
    let before_id = muxlayer_index::query::resolve_dir_path(
        &h.db.conn,
        &h.spec.scope_fingerprint,
        &h.root.join("big"),
    )
    .unwrap()
    .unwrap();
    fs::rename(h.root.join("big"), h.root.join("big-renamed")).unwrap();
    let out = h.refresh(&[h.root.clone()]);
    assert_eq!(out.mode, "incremental");
    let after_id = muxlayer_index::query::resolve_dir_path(
        &h.db.conn,
        &h.spec.scope_fingerprint,
        &h.root.join("big-renamed"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(before_id, after_id, "directory id and subtree rows must be reused");
    h.assert_parity();
}

// 09 move across scope/volume boundary (simulated as two separate roots on the
// same volume; real cross-volume semantics are identical at the index level:
// source scope sees removal, destination scope only indexes it after its own
// event/scan).
#[test]
fn scenario_09_cross_boundary_move() {
    let mut h = setup(|root| {
        fs::create_dir_all(root.join("pkg/sub")).unwrap();
        fs::write(root.join("pkg/sub/x.bin"), vec![2u8; 8192]).unwrap();
    });
    let outside = h.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::rename(h.root.join("pkg"), outside.join("pkg")).unwrap();
    let out = h.refresh(&[h.root.clone()]);
    assert_eq!(out.mode, "incremental");
    h.assert_parity();
    let dump = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(!dump.iter().any(|e| e.path.contains("pkg")));
    // Move it back in: destination scope must pick it up with its identity.
    fs::rename(outside.join("pkg"), h.root.join("pkg")).unwrap();
    h.refresh(&[h.root.clone(), h.root.join("pkg")]);
    h.assert_parity();
    let dump2 = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(dump2.iter().any(|e| e.path.ends_with("pkg/sub/x.bin")));
}

// 10 delete then recreate same name
#[test]
fn scenario_10_delete_and_recreate_same_name() {
    let mut h = setup(|root| {
        fs::write(root.join("a/same.bin"), vec![1u8; 4096]).unwrap();
    });
    let before = dump_entries(&h.db.conn, &h.spec.scope_fingerprint)
        .unwrap()
        .into_iter()
        .find(|e| e.path.ends_with("a/same.bin"))
        .unwrap();
    fs::remove_file(h.root.join("a/same.bin")).unwrap();
    h.refresh(&[h.root.join("a")]);
    fs::write(h.root.join("a/same.bin"), vec![5u8; 12288]).unwrap();
    h.refresh(&[h.root.join("a")]);
    let after = dump_entries(&h.db.conn, &h.spec.scope_fingerprint)
        .unwrap()
        .into_iter()
        .find(|e| e.path.ends_with("a/same.bin"))
        .unwrap();
    assert_ne!(before.identity, after.identity, "new file must not reuse old identity");
    assert_eq!(after.logical_bytes, 12288);
    h.assert_parity();
}

// 11 hardlink add and remove
#[test]
fn scenario_11_hardlink_add_remove() {
    let mut h = setup(|_| {});
    let src = h.root.join("a/one.bin");
    let link = h.root.join("c/one-link.bin");
    fs::hard_link(&src, &link).unwrap();
    h.refresh(&[h.root.join("c")]);
    let s = summary(&h.db.conn, &h.spec.scope_fingerprint).unwrap().unwrap();
    assert!(s.shared_bytes > 0);
    assert!(s.hardlinks_deduped >= 1);
    h.assert_parity();
    fs::remove_file(&link).unwrap();
    h.refresh(&[h.root.join("c")]);
    let s2 = summary(&h.db.conn, &h.spec.scope_fingerprint).unwrap().unwrap();
    assert_eq!(s2.hardlinks_deduped, 0);
    assert_eq!(s2.shared_bytes, 0);
    h.assert_parity();
}

// 12 bulk build file churn
#[test]
fn scenario_12_bulk_changes() {
    let mut h = setup(|root| {
        let dir = root.join("build");
        fs::create_dir_all(&dir).unwrap();
        for i in 0..150 {
            fs::write(dir.join(format!("o{i}.o")), vec![0u8; 512]).unwrap();
        }
    });
    let build = h.root.join("build");
    for i in 0..100 {
        let _ = fs::remove_file(build.join(format!("o{i}.o")));
    }
    for i in 150..280 {
        fs::write(build.join(format!("o{i}.o")), vec![1u8; 1024]).unwrap();
    }
    let start = std::time::Instant::now();
    let out = h.refresh_recursive(&build, "bulk");
    assert_eq!(out.mode, "incremental");
    assert!(start.elapsed().as_secs() < 10);
    h.assert_parity();
}

// 13 index write interrupted (cancellation mid-refresh rolls back)
#[test]
fn scenario_13_write_interrupted_rolls_back() {
    let mut h = setup(|root| {
        fs::write(root.join("c/extra.bin"), vec![1u8; 2048]).unwrap();
    });
    let before = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    fs::write(h.root.join("a/one.bin"), vec![9u8; 300 * 1024]).unwrap();
    fs::write(h.root.join("c/three.bin"), vec![8u8; 50 * 1024]).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = Arc::clone(&calls);
    // Cancel immediately after the first cancel check inside the transaction.
    let cancel = move || calls_c.fetch_add(1, Ordering::SeqCst) >= 1;
    let dirty = vec![
        DirtyDir::new(h.root.join("a"), "t"),
        DirtyDir::new(h.root.join("c"), "t"),
    ];
    let err = sync_scope(
        &mut h.db,
        &SyncRequest {
            scope: h.spec.clone(),
            full_rebuild: false,
            dirty,
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        Some(&cancel),
    );
    assert!(err.is_err(), "cancelled incremental must return an error");
    let after = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert_eq!(before, after, "rolled-back incremental must not change visible index");
    // Retry without cancellation succeeds and converges to full scan.
    h.refresh(&[h.root.join("a"), h.root.join("c")]);
    h.assert_parity();
}

// 14 changes during a scan are reconciled by post-scan dirty replay
#[test]
fn scenario_14_changes_during_scan() {
    let mut h = setup(|root| {
        for i in 0..300 {
            fs::write(root.join(format!("c/pre{i}.bin")), vec![1u8; 1024]).unwrap();
        }
    });
    // Simulate files written while a scan was running (after it enumerated
    // their directories) and events returning afterwards.
    for i in 0..20 {
        fs::write(h.root.join(format!("c/during{i}.bin")), vec![2u8; 2048]).unwrap();
    }
    let _ = fs::remove_file(h.root.join("c/pre0.bin"));
    let out = h.refresh(&[h.root.join("c")]);
    assert_eq!(out.mode, "incremental");
    h.assert_parity();
}

// 15 dropped events / buffer overflow -> full rebuild + parity
#[test]
fn scenario_15_event_loss_full_recalibration() {
    let mut h = setup(|_| {});
    fs::create_dir_all(h.root.join("c/sub")).unwrap();
    fs::write(h.root.join("c/sub/dropped.bin"), vec![3u8; 4096]).unwrap();
    let out = sync_scope(
        &mut h.db,
        &SyncRequest {
            scope: h.spec.clone(),
            full_rebuild: false,
            dirty: vec![DirtyDir::new(h.root.clone(), "fsevents_dropped")],
            events_lost: true,
            coverage_json: "{\"eventsLost\":true}".into(),
            cursor: None,
            concurrency: 4,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    assert_eq!(out.mode, "full");
    assert!(out.fell_back_to_full);
    assert!(out.fallback_reason.unwrap().contains("events_lost"));
    h.assert_parity();
    let dump = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(dump.iter().any(|e| e.path.ends_with("c/sub/dropped.bin")));
}

// 16 permission change: unreadable dir must not be wiped; restored later
#[cfg(unix)]
#[test]
fn scenario_16_permission_change() {
    use std::os::unix::fs::PermissionsExt;
    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
    }
    let mut h = setup(|root| {
        fs::create_dir_all(root.join("locked")).unwrap();
        fs::write(root.join("locked/keep.bin"), vec![1u8; 4096]).unwrap();
    });
    let locked = h.root.join("locked");
    let _guard = Restore(locked.clone());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&locked).is_ok() {
        return; // privileged environment bypasses permissions
    }
    let out = h.refresh(&[locked.clone()]);
    let rep = out.incremental.unwrap();
    assert!(rep.unreadable_dirs >= 1);
    let dump = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(dump.iter().any(|e| e.path.ends_with("locked/keep.bin")));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(locked.join("new.bin"), vec![2u8; 4096]).unwrap();
    h.refresh(&[locked.clone()]);
    h.assert_parity();
    let dump2 = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(dump2.iter().any(|e| e.path.ends_with("locked/new.bin")));
}

// 17 volume/root identity change (remount) -> full rebuild
#[test]
fn scenario_17_remount_identity_change() {
    let mut h = setup(|_| {});
    // Tamper the stored volume id to simulate a changed volume identity.
    h.db.conn
        .execute(
            "UPDATE index_scopes SET volume_id = 'dev:99999999' WHERE scope_fingerprint = ?1",
            [&h.spec.scope_fingerprint],
        )
        .unwrap();
    let out = h.refresh(&[h.root.clone()]);
    assert_eq!(out.mode, "full");
    assert!(out.fell_back_to_full);
    h.assert_parity();

    // Replace the root directory itself (same path, new inode) -> must not
    // reuse the old root identity; incremental falls back to full.
    let mut h2 = setup(|_| {});
    let backup = h2.base.join("root-old");
    fs::rename(&h2.root, &backup).unwrap();
    fs::create_dir_all(&h2.root).unwrap();
    fs::write(h2.root.join("fresh.bin"), vec![4u8; 4096]).unwrap();
    let out2 = h2.refresh(&[h2.root.clone()]);
    assert_eq!(out2.mode, "full");
    assert!(out2.fell_back_to_full);
    h2.assert_parity();
    let dump = dump_entries(&h2.db.conn, &h2.spec.scope_fingerprint).unwrap();
    assert!(dump.iter().any(|e| e.path.ends_with("fresh.bin")));
    assert!(!dump.iter().any(|e| e.path.ends_with("a/one.bin")));
}

// 18 quarantine restore
#[test]
fn scenario_18_quarantine_restore() {
    let mut h = setup(|root| {
        fs::create_dir_all(root.join("q")).unwrap();
        fs::write(root.join("q/restorable.bin"), vec![7u8; 20 * 1024]).unwrap();
    });
    let quarantine = h.base.join("quarantine");
    fs::create_dir_all(&quarantine).unwrap();
    let original = h.root.join("q/restorable.bin");
    let held = quarantine.join("restorable.bin");
    fs::rename(&original, &held).unwrap();
    h.refresh(&[h.root.join("q")]);
    let dump = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(!dump.iter().any(|e| e.path.ends_with("q/restorable.bin")));
    // Restore from quarantine.
    fs::rename(&held, &original).unwrap();
    h.refresh(&[h.root.join("q")]);
    h.assert_parity();
    let dump2 = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(dump2.iter().any(|e| e.path.ends_with("q/restorable.bin")));
}

// 19 external program restores a deleted file
#[test]
fn scenario_19_external_restore() {
    let mut h = setup(|root| {
        fs::write(root.join("c/restore.bin"), vec![5u8; 6000]).unwrap();
    });
    let original = h.root.join("c/restore.bin");
    let old_identity = dump_entries(&h.db.conn, &h.spec.scope_fingerprint)
        .unwrap()
        .into_iter()
        .find(|e| e.path.ends_with("c/restore.bin"))
        .unwrap()
        .identity;
    fs::remove_file(&original).unwrap();
    h.refresh(&[h.root.join("c")]);
    fs::write(&original, vec![5u8; 6000]).unwrap();
    h.refresh(&[h.root.join("c")]);
    let new_identity = dump_entries(&h.db.conn, &h.spec.scope_fingerprint)
        .unwrap()
        .into_iter()
        .find(|e| e.path.ends_with("c/restore.bin"))
        .unwrap()
        .identity;
    assert_ne!(old_identity, new_identity);
    h.assert_parity();
}

// 20 cursor continuity cannot be proven -> explicit full calibration
#[test]
fn scenario_20_cursor_unproven_full_rescan() {
    let mut h = setup(|_| {});
    fs::write(h.root.join("a/after-wrap.bin"), vec![6u8; 12 * 1024]).unwrap();
    let out = sync_scope(
        &mut h.db,
        &SyncRequest {
            scope: h.spec.clone(),
            full_rebuild: false,
            dirty: vec![DirtyDir::new(h.root.join("a"), "usn_journal_wrap")],
            events_lost: true,
            coverage_json: "{\"cursorContinuity\":\"unproven\"}".into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    assert_eq!(out.mode, "full");
    assert!(out.fell_back_to_full);
    establish_cursor_semantics(&h);
    h.assert_parity();
}

fn establish_cursor_semantics(h: &Harness) {
    let stored = muxlayer_index::incremental::load_cursor(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(stored.is_none() || stored.unwrap().journal_kind != "unknown");
}

// Prevent unused warning for tmp field retention.
#[test]
fn harness_keeps_tmp_alive() {
    let h = setup(|_| {});
    assert!(h.tmp.path().exists());
    assert!(h.root.exists());
}

#[test]
fn review_cross_parent_directory_move_keeps_subtree() {
    let mut h = setup(|root| {
        fs::create_dir_all(root.join("from/pkg/sub")).unwrap();
        fs::write(root.join("from/pkg/sub/keep.bin"), vec![1u8; 8192]).unwrap();
        fs::create_dir_all(root.join("to")).unwrap();
    });
    fs::rename(h.root.join("from/pkg"), h.root.join("to/pkg")).unwrap();
    let _ = h.refresh(&[h.root.clone(), h.root.join("from"), h.root.join("to"), h.root.join("to/pkg")]);
    h.assert_parity();
    let dump = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(dump.iter().any(|e| e.path.ends_with("to/pkg/sub/keep.bin")));
    assert!(!dump.iter().any(|e| e.path.contains("from/pkg")));
}

#[test]
fn review_replaced_directory_and_file_dir_type_swaps_leave_no_orphans() {
    let mut h = setup(|root| {
        fs::create_dir_all(root.join("a/swapdir")).unwrap();
        fs::write(root.join("a/swapdir/old.bin"), vec![1u8; 4096]).unwrap();
        fs::write(root.join("a/swapfile"), vec![2u8; 4096]).unwrap();
    });
    // dir replaced by a fresh directory (new inode) at the same path
    fs::remove_dir_all(h.root.join("a/swapdir")).unwrap();
    fs::create_dir_all(h.root.join("a/swapdir")).unwrap();
    fs::write(h.root.join("a/swapdir/new.bin"), vec![3u8; 2048]).unwrap();
    // file -> directory
    fs::remove_file(h.root.join("a/swapfile")).unwrap();
    fs::create_dir_all(h.root.join("a/swapfile")).unwrap();
    fs::write(h.root.join("a/swapfile/inner.bin"), vec![4u8; 1024]).unwrap();
    let _ = h.refresh(&[h.root.join("a"), h.root.join("a/swapfile")]);
    h.assert_parity();
    // directory -> file
    fs::remove_dir_all(h.root.join("a/swapfile")).unwrap();
    fs::write(h.root.join("a/swapfile"), vec![5u8; 3000]).unwrap();
    let _ = h.refresh(&[h.root.join("a")]);
    h.assert_parity();
    // No orphan file objects: every listed object has an entry and top_files works.
    let top = muxlayer_index::query::top_files(&h.db.conn, &h.spec.scope_fingerprint, 100).unwrap();
    assert!(!top.is_empty());
    let orphans: i64 = h
        .db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM index_file_objects f WHERE NOT EXISTS (SELECT 1 FROM index_directory_entries e WHERE e.file_object_id = f.id)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(orphans, 0, "no orphan file objects after type swaps");
    let dump = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(dump.iter().any(|e| e.path.ends_with("a/swapdir/new.bin")));
    assert!(!dump.iter().any(|e| e.path.contains("old.bin")));
    assert!(!dump.iter().any(|e| e.path.contains("inner.bin")));
}

#[test]
fn review_same_root_basename_in_two_scopes() {
    let tmp = TempDir::new().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let r1 = base.join("one/root");
    let r2 = base.join("two/root");
    fs::create_dir_all(&r1).unwrap();
    fs::create_dir_all(&r2).unwrap();
    fs::write(r1.join("a.bin"), vec![1u8; 1024]).unwrap();
    fs::write(r2.join("b.bin"), vec![2u8; 2048]).unwrap();
    let db_path = base.join("multi.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let s1 = ScopeSpec::for_root(&r1);
    let s2 = ScopeSpec {
        root: r2.clone(),
        scope_fingerprint: "scope-two".into(),
    };
    build_full_index(&mut db, &s1, 2, None, "{}", None).unwrap();
    build_full_index(&mut db, &s2, 2, None, "{}", None).unwrap();
    assert_eq!(summary(&db.conn, &s1.scope_fingerprint).unwrap().unwrap().files, 1);
    assert_eq!(summary(&db.conn, &s2.scope_fingerprint).unwrap().unwrap().files, 1);
}

// 21 single root-level file modification refreshes only the root directory
// (R9-086/R9-087): no recursive walk of unrelated subtrees.
#[test]
fn scenario_21_root_file_event_does_not_rewalk_home_tree() {
    let mut h = setup(|root| {
        for i in 0..40 {
            let dir = root.join(format!("tree/d{i}/nested"));
            fs::create_dir_all(&dir).unwrap();
            for f in 0..10 {
                fs::write(dir.join(format!("f{f}.bin")), vec![(i % 250) as u8; 512]).unwrap();
            }
        }
        fs::write(root.join(".zsh_history"), b"old").unwrap();
    });
    let history = h.root.join(".zsh_history");
    fs::write(&history, b"new line").unwrap();
    let mut q = muxlayer_index::watcher::EventQueue::new(
        64,
        std::time::Duration::from_millis(1),
        std::time::Duration::from_millis(1),
        true,
    );
    q.push(&muxlayer_index::watcher::WatchEvent::platform(
        history,
        muxlayer_index::watcher::WatchEventKind::Modified,
        muxlayer_index::watcher::EntryKind::File,
        1,
    ));
    let batch = q.take();
    assert_eq!(batch.events.len(), 1);
    let dirty: Vec<DirtyDir> = batch
        .events
        .iter()
        .map(|e| DirtyDir::with_intent(e.path.clone(), "test", e.refresh_intent))
        .collect();
    let out = sync_scope(
        &mut h.db,
        &SyncRequest {
            scope: h.spec.clone(),
            full_rebuild: false,
            dirty,
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 4,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    let rep = out.incremental.unwrap();
    assert_eq!(rep.dirs_refreshed, 1, "only the root directory is re-enumerated");
    assert_eq!(rep.subtree_refreshes, 0);
    assert_eq!(rep.direct_refreshes, 1);
    assert_eq!(rep.entries_observed, 4, "root has .zsh_history + tree + a + c");
    h.assert_parity();
}

// 22 a parent direct refresh must not swallow an explicit child subtree
// request (R9-089).
#[test]
fn scenario_22_parent_direct_and_child_subtree_both_apply() {
    let mut h = setup(|root| {
        fs::create_dir_all(root.join("a/b/c")).unwrap();
        fs::write(root.join("a/b/c/target.bin"), vec![1u8; 4096]).unwrap();
        fs::write(root.join("a/b/sibling.bin"), vec![2u8; 2048]).unwrap();
    });
    // Add a new file deep in the subtree and touch a direct child of `a`.
    fs::write(h.root.join("a/b/c/new.bin"), vec![3u8; 1024]).unwrap();
    fs::write(h.root.join("a/direct.bin"), vec![4u8; 1024]).unwrap();
    let dirty = vec![
        DirtyDir::new(h.root.join("a"), "direct"),
        DirtyDir::recursive(h.root.join("a/b/c"), "subtree"),
    ];
    let out = sync_scope(
        &mut h.db,
        &SyncRequest {
            scope: h.spec.clone(),
            full_rebuild: false,
            dirty,
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 4,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    let rep = out.incremental.unwrap();
    assert_eq!(rep.direct_refreshes, 1);
    assert_eq!(rep.subtree_refreshes, 1);
    assert!(rep.dirs_refreshed >= 2);
    h.assert_parity();
    let dump = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(dump.iter().any(|e| e.path.ends_with("a/b/c/new.bin")));
    assert!(dump.iter().any(|e| e.path.ends_with("a/direct.bin")));
}

// 23 ChangeSet bounded boundary: actual changed entries are recorded up to the
// limit; overflow marks truncated while the index itself still applies every
// change (no silent index loss).
#[test]
fn scenario_23_change_set_boundaries_and_truncation() {
    for (n, expect_truncated, expect_recorded) in [
        (4095usize, false, 4095usize),
        (4096usize, false, 4096usize),
        (4097usize, true, 4096usize),
        (10_000usize, true, 4096usize),
    ] {
        let mut h = setup(|_| {});
        for i in 0..n {
            fs::write(h.root.join(format!("bulk-{i:05}.bin")), b"x").unwrap();
        }
        let out = h.refresh(&[h.root.clone()]);
        let rep = out.incremental.unwrap();
        assert_eq!(rep.entries_added, n as u64, "index must apply all {n} additions");
        assert_eq!(
            rep.changes.added_entries.len(),
            expect_recorded,
            "recorded bounded change entries for {n}"
        );
        assert_eq!(rep.changes.truncated, expect_truncated, "truncated flag for {n}");
        assert_eq!(rep.changes.changed_directories.len(), 1);
        // Full-index parity still holds after an over-limit ChangeSet.
        h.assert_parity();
    }
}

#[test]
fn change_set_merge_100k_entries_stays_bounded_and_keeps_subtree_facts() {
    use muxlayer_index::incremental::{ChangeEntry, ChangeSet};
    let mut source = ChangeSet {
        added_entries: (0..100_000)
            .map(|i| ChangeEntry {
                path: format!("/root/large/{i}"),
                kind: "file".into(),
                change: "added".into(),
                old_size: None,
                new_size: Some(1),
                old_allocated: None,
                new_allocated: Some(4096),
                identity: None,
            })
            .collect(),
        changed_directories: (0..100_000).map(|i| PathBuf::from(format!("/root/d{i}"))).collect(),
        invalidated_subtrees: (0..5000).map(|i| PathBuf::from(format!("/root/t{i}"))).collect(),
        invalidated_subtree_files: 123,
        invalidated_subtree_max_file_bytes: 9_000_000,
        invalidated_subtree_unknown_size: true,
        truncated: false,
        ..Default::default()
    };
    source.previous_generation = 7;
    source.new_generation = 8;
    let mut target = ChangeSet { new_generation: 6, ..Default::default() };
    target.merge_bounded(&source, 4096);
    assert_eq!(target.added_entries.len(), 4096);
    assert_eq!(target.changed_directories.len(), 4096);
    assert_eq!(target.invalidated_subtrees.len(), 4096);
    assert!(target.truncated, "overflow must mark merged set truncated");
    assert_eq!(target.previous_generation, 7);
    assert_eq!(target.new_generation, 8);
    assert_eq!(target.invalidated_subtree_files, 123);
    assert_eq!(target.invalidated_subtree_max_file_bytes, 9_000_000);
    assert!(target.invalidated_subtree_unknown_size);
    // Merging a second observation aggregates max file bytes and sums counts.
    let mut second = ChangeSet {
        invalidated_subtree_files: 2,
        invalidated_subtree_max_file_bytes: 12_000_000,
        ..Default::default()
    };
    second.invalidated_subtree_unknown_size = false;
    target.merge_bounded(&second, 4096);
    assert_eq!(target.invalidated_subtree_files, 125);
    assert_eq!(target.invalidated_subtree_max_file_bytes, 12_000_000);
    assert!(target.invalidated_subtree_unknown_size);
}

// 24 single-link rename/move to a lexicographically larger name must not
// delete the still-referenced object (review finding regression).
#[test]
fn scenario_24_single_link_rename_and_move_preserve_object() {
    let mut h = setup(|_| {});
    fs::rename(h.root.join("a/one.bin"), h.root.join("a/zzz-one.bin")).unwrap();
    let out = h.refresh(&[h.root.join("a")]);
    assert_eq!(out.mode, "incremental");
    let entries = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(entries.iter().any(|e| e.path.ends_with("a/zzz-one.bin")));
    assert!(!entries.iter().any(|e| e.path.ends_with("a/one.bin")));
    let files = muxlayer_index::query::top_files(&h.db.conn, &h.spec.scope_fingerprint, 50).unwrap();
    assert!(files.iter().any(|f| f.path.ends_with("a/zzz-one.bin")));
    h.assert_parity();

    fs::rename(h.root.join("a/zzz-one.bin"), h.root.join("c/zzz-one.bin")).unwrap();
    let out = h.refresh(&[h.root.join("a"), h.root.join("c")]);
    assert_eq!(out.mode, "incremental");
    let entries = dump_entries(&h.db.conn, &h.spec.scope_fingerprint).unwrap();
    assert!(entries.iter().any(|e| e.path.ends_with("c/zzz-one.bin")));
    assert!(!entries.iter().any(|e| e.path.ends_with("zzz-one.bin") && e.path.contains("/a/")));
    h.assert_parity();
}
