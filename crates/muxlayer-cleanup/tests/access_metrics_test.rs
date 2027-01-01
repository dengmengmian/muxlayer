use std::fs;

use muxlayer_cleanup::access::{self, AccessKind, ScanConsumer};
use muxlayer_cleanup::inventory::{
    walk_inventory, InventoryEntry, InventoryErrorKind, InventoryOptions, InventorySink,
};

#[derive(Default)]
struct NoopSink;
impl InventorySink for NoopSink {
    fn record(&mut self, _parent: &std::path::Path, _entry: &InventoryEntry<'_>) {}
    fn record_error(&mut self, _path: &std::path::Path, _kind: InventoryErrorKind, _message: &str) {}
    fn merge(&mut self, _other: Self) {}
}

static ACCESS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn cross_module_access_metrics_track_sessions_and_reenumeration() {
    let _guard = ACCESS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap().join("root");
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::write(root.join("a/one.bin"), b"x").unwrap();
    fs::write(root.join("a/b/two.bin"), b"y").unwrap();

    access::set_diagnostic(true);
    access::reset();
    let opts = InventoryOptions {
        root: &root,
        concurrency: 1,
        same_device: true,
        skip: None,
        cancel: None,
        disable_dataless_materialization: true,
        entries_counter: None,
        consumer: ScanConsumer::Inventory,
    };
    let walk = walk_inventory::<NoopSink>(&opts);
    let _ = walk;
    let first = access::snapshot();
    assert_eq!(first.unique_directory_objects, 3, "root + a + a/b");
    assert_eq!(first.directory_enumeration_sessions, 3);
    assert_eq!(
        first.consumer_directory_visits.get("inventory").copied(),
        Some(3)
    );
    assert!(first.metadata_lookups >= 4, "entries observed as metadata");
    assert!((first.base_enumeration_factor - 1.0).abs() < 1e-9);

    // A second consumer re-enumerating the same tree must be visible as
    // re-enumeration (this is what the single-pass migration eliminates).
    access::reset();
    access::with_consumer(ScanConsumer::Disk, || {
        let res = access::read_dir_counted(&root);
        assert!(res.is_ok());
        access::record_for(ScanConsumer::Disk, AccessKind::FileMetadata, 2);
    });
    let second = access::snapshot();
    assert_eq!(
        second.consumer_directory_visits.get("disk").copied(),
        Some(1)
    );
    assert_eq!(second.directory_enumeration_sessions, 1);
    assert_eq!(second.unique_directory_objects, 1);

    access::set_diagnostic(false);
}

#[test]
fn content_reads_samples_and_hashes_are_counted_per_consumer() {
    let _guard = ACCESS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("data.bin");
    let data = vec![7u8; 64 * 1024];
    fs::write(&file, &data).unwrap();
    access::set_diagnostic(true);
    access::reset();
    let fp = muxlayer_cleanup::dupes::quick_fingerprint(&file).unwrap();
    assert_eq!(fp.len(), 64);
    let (hash, _identity) =
        muxlayer_cleanup::dupes::hash_file_verified(&file, &|| false).unwrap();
    assert_eq!(hash.len(), 64);
    let snap = access::snapshot();
    assert_eq!(snap.content_sample_reads, 1);
    assert_eq!(snap.file_content_reads, 0);
    assert_eq!(snap.full_content_hashes, 1);
    assert_eq!(snap.content_hashes, 1);
    assert_eq!(snap.bytes_hashed, 64 * 1024);
    assert!(snap.bytes_read >= 64 * 1024);
    assert_eq!(snap.consumer_content_hashes.get("dupes").copied(), Some(1));
    assert_eq!(snap.consumer_content_reads.get("dupes").copied(), Some(1));
    access::set_diagnostic(false);
}
