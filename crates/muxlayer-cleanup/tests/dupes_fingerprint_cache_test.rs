//! A3.4 persistent duplicate-content fingerprint cache: reuse, local update,
//! metadata invalidation and algorithm-version invalidation.

use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use muxlayer_cleanup::dupes::{
    scan_duplicates_with_cache, ContentFingerprint, DupFingerprintCache, DupScanOptions,
    CONTENT_FINGERPRINT_VERSION,
};
use muxlayer_cleanup::protection::ProtectionPolicy;

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

struct Fixture {
    _tmp: tempfile::TempDir,
    work: PathBuf,
    policy: ProtectionPolicy,
}

fn setup() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    let pair_a = pattern(64 * 1024, 9);
    let pair_b = pattern(80 * 1024, 21);
    write(&work.join("g1/a.bin"), &pair_a);
    write(&work.join("g1/b.bin"), &pair_a);
    write(&work.join("g2/c.bin"), &pair_b);
    write(&work.join("g2/d.bin"), &pair_b);
    // Same size and same sampled head/tail/middle, different byte outside the
    // sampled ranges: must never be reported as duplicates.
    let mut q1 = vec![5u8; 120_000];
    let mut q2 = q1.clone();
    q1[20_000] = 11;
    q2[20_000] = 12;
    write(&work.join("q/q1.bin"), &q1);
    write(&work.join("q/q2.bin"), &q2);
    Fixture {
        _tmp: tmp,
        work,
        policy: ProtectionPolicy::new(&[], &[]),
    }
}

fn opts(fx: &Fixture) -> DupScanOptions {
    DupScanOptions {
        roots: vec![fx.work.to_string_lossy().into_owned()],
        min_size_bytes: 32 * 1024,
        max_size_bytes: None,
        max_candidates: 1000,
        max_groups: 100,
    }
}

fn scan(fx: &Fixture, cache: &mut DupFingerprintCache) -> muxlayer_cleanup::dupes::DupScanResult {
    scan_duplicates_with_cache(
        &opts(fx),
        Some(&fx.work),
        &fx.policy,
        &|| false,
        &|_| {},
        Some(cache),
    )
}

#[test]
fn cold_scan_populates_cache_and_warm_scan_reuses_everything() {
    let fx = setup();
    let mut cache = DupFingerprintCache::default();
    let cold = scan(&fx, &mut cache);
    assert_eq!(cold.state, "completed");
    assert_eq!(
        cold.groups.len(),
        2,
        "two duplicate groups; sample collision not grouped"
    );
    assert!(cold.fingerprint_stats.cache_used);
    assert_eq!(cold.fingerprint_stats.sample_hits, 0);
    assert_eq!(cold.fingerprint_stats.full_hits, 0);
    assert!(cold.fingerprint_stats.sample_misses >= 6);
    assert!(cold.fingerprint_stats.full_hash_reads >= 6);
    assert!(cold.fingerprint_stats.bytes_hashed > 0);
    assert!(!cache.entries.is_empty());
    assert!(!cache.dirty.is_empty());
    let cold_ids: Vec<String> = cold.groups.iter().map(|g| g.id.clone()).collect();
    let cold_bytes = cold.bytes_hashed;
    assert!(cold_bytes > 0);

    // Warm scan: unchanged metadata => no sample/full content reads at all,
    // same groups, no dirty writes.
    cache.dirty.clear();
    let warm = scan(&fx, &mut cache);
    assert_eq!(warm.state, "completed");
    let warm_ids: Vec<String> = warm.groups.iter().map(|g| g.id.clone()).collect();
    assert_eq!(warm_ids, cold_ids);
    assert_eq!(
        warm.fingerprint_stats.sample_hits,
        cold.fingerprint_stats.sample_misses + cold.fingerprint_stats.sample_hits
    );
    assert_eq!(
        warm.fingerprint_stats.full_hits,
        warm.fingerprint_stats.sample_hits
    );
    assert_eq!(warm.fingerprint_stats.sample_misses, 0);
    assert_eq!(warm.fingerprint_stats.full_misses, 0);
    assert_eq!(warm.fingerprint_stats.full_hash_reads, 0);
    assert_eq!(warm.bytes_hashed, 0);
    assert!(warm.fingerprint_stats.bytes_skipped_compare > 0);
    assert!(
        cache.dirty.is_empty(),
        "warm cache must not rewrite unchanged entries"
    );
}

#[test]
fn single_changed_file_only_rehashes_that_file_and_updates_its_group() {
    let fx = setup();
    let mut cache = DupFingerprintCache::default();
    let cold = scan(&fx, &mut cache);
    assert_eq!(cold.groups.len(), 2);

    // Wait so ctime_ms definitely advances, then modify only g2/c.bin in place
    // (same size, same path) at a byte outside the sampled head/mid/tail so
    // the quick fingerprint still collides and the full hash must re-read it.
    std::thread::sleep(Duration::from_millis(15));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .open(fx.work.join("g2/c.bin"))
        .unwrap();
    f.seek(SeekFrom::Start(10_000)).unwrap();
    f.write_all(&[0xA5]).unwrap();
    f.sync_all().unwrap();
    drop(f);
    cache.dirty.clear();

    let warm = scan(&fx, &mut cache);
    assert_eq!(warm.state, "completed");
    // g1 remains a duplicate group; g2 no longer has two equal files.
    assert_eq!(warm.groups.len(), 1);
    assert!(warm.groups[0]
        .copies
        .iter()
        .all(|c| c.path.ends_with("g1/a.bin") || c.path.ends_with("g1/b.bin")));
    assert_eq!(
        warm.fingerprint_stats.full_hash_reads, 1,
        "only the changed file is re-read"
    );
    assert_eq!(warm.fingerprint_stats.full_misses, 1);
    assert_eq!(warm.fingerprint_stats.sample_misses, 1);
    assert_eq!(
        warm.fingerprint_stats.full_hits,
        warm.fingerprint_stats.sample_hits
    );
    assert_eq!(warm.bytes_hashed, 80 * 1024);
    assert_eq!(cache.dirty.len(), 1);
    assert!(cache
        .entries
        .values()
        .any(|e| e.full_hash.is_some() && e.logical_size == 80 * 1024));
}

#[test]
fn restored_mtime_does_not_validate_stale_cache() {
    let fx = setup();
    let mut cache = DupFingerprintCache::default();
    scan(&fx, &mut cache);
    let target = fx.work.join("g1/b.bin");
    let meta = fs::metadata(&target).unwrap();
    let original_mtime = meta.modified().unwrap();

    std::thread::sleep(Duration::from_millis(15));
    // Change b.bin at a non-sampled offset (same size, same quick sample) and
    // restore the old mtime. ctime must still force a re-read/full hash.
    let mut f = fs::OpenOptions::new().write(true).open(&target).unwrap();
    f.seek(SeekFrom::Start(10_000)).unwrap();
    f.write_all(&[0x5A]).unwrap();
    f.sync_all().unwrap();
    f.set_modified(original_mtime).unwrap();
    drop(f);
    cache.dirty.clear();

    let warm = scan(&fx, &mut cache);
    assert_eq!(warm.state, "completed");
    assert!(warm.fingerprint_stats.full_hash_reads >= 1);
    assert!(warm.fingerprint_stats.sample_misses >= 1);
    // g1 must no longer be reported as a duplicate pair.
    assert!(warm
        .groups
        .iter()
        .all(|g| !g.copies.iter().any(|c| c.path.ends_with("g1/a.bin"))));
    assert_eq!(warm.groups.len(), 1);
}

#[test]
fn identity_replacement_same_size_and_mtime_is_a_cache_miss() {
    let fx = setup();
    let mut cache = DupFingerprintCache::default();
    scan(&fx, &mut cache);
    let target = fx.work.join("g2/d.bin");
    let meta = fs::metadata(&target).unwrap();
    let original_mtime = meta.modified().unwrap();
    let len = meta.len() as usize;

    std::thread::sleep(Duration::from_millis(15));
    // Write a new file with a new inode (changed at a non-sampled offset so
    // the quick sample still matches), restore mtime, then rename over target.
    let tmp = fx.work.join("g2/.new-tmp");
    let mut bytes = pattern(len, 21);
    bytes[10_000] = 0xEE;
    fs::write(&tmp, &bytes).unwrap();
    fs::File::options()
        .write(true)
        .open(&tmp)
        .unwrap()
        .set_modified(original_mtime)
        .unwrap();
    fs::rename(&tmp, &target).unwrap();
    cache.dirty.clear();

    let warm = scan(&fx, &mut cache);
    assert_eq!(warm.state, "completed");
    assert!(warm.fingerprint_stats.full_hash_reads >= 1);
    // g2's two files no longer share content.
    assert!(warm
        .groups
        .iter()
        .all(|g| !g.copies.iter().any(|c| c.path.ends_with("g2/c.bin"))));
}

#[test]
fn old_algorithm_version_invalidates_cached_fingerprints() {
    let fx = setup();
    let mut cache = DupFingerprintCache::default();
    scan(&fx, &mut cache);
    for entry in cache.entries.values_mut() {
        entry.algorithm_version = CONTENT_FINGERPRINT_VERSION + 1;
    }
    cache.dirty.clear();
    let warm = scan(&fx, &mut cache);
    assert_eq!(warm.state, "completed");
    assert_eq!(warm.fingerprint_stats.full_hits, 0);
    assert!(warm.fingerprint_stats.full_hash_reads >= 6);
    assert!(warm.fingerprint_stats.bytes_hashed > 0);
    // Re-recorded entries carry the current version again.
    assert!(cache
        .entries
        .values()
        .all(|e| e.algorithm_version == CONTENT_FINGERPRINT_VERSION));
    assert!(matches!(
        cache.entries.values().next(),
        Some(ContentFingerprint { .. })
    ));
}

#[test]
fn sub_millisecond_ctime_change_invalidates_cached_fingerprint() {
    let fx = setup();
    let mut cache = DupFingerprintCache::default();
    let first = scan(&fx, &mut cache);
    assert_eq!(first.state, "completed");
    assert!(first.fingerprint_stats.full_hash_reads >= 1);
    // Perturb one cached entry by a single nanosecond within the same
    // millisecond. Millisecond-precision ctime would have missed this.
    let (key, old_ns) = cache
        .entries
        .iter()
        .map(|(k, e)| (k.clone(), e.ctime_ns))
        .next()
        .unwrap();
    cache.entries.get_mut(&key).unwrap().ctime_ns = old_ns.saturating_add(1);
    let total_entries = cache.entries.len() as u64;
    cache.dirty.clear();

    let second = scan(&fx, &mut cache);
    assert_eq!(second.state, "completed");
    assert_eq!(
        second.fingerprint_stats.full_hits,
        total_entries - 1,
        "only the nanosecond-mismatched object must re-hash"
    );
    assert!(second.fingerprint_stats.full_hash_reads >= 1);
    // Re-recorded entry is back to the real nanosecond ctime.
    assert_eq!(cache.entries.get(&key).unwrap().ctime_ns, old_ns);
}
