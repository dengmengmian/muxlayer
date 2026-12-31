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

#[test]
fn cross_module_access_metrics_track_sessions_and_reenumeration() {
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
