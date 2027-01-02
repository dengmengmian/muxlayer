//! Persistent duplicate-content fingerprint cache (R9 Batch A Final v2 /
//! A3.4).
//!
//! The cache is a disposable rebuildable hint keyed by physical object
//! identity and validated by every caller against volume, identity, size,
//! mtime, ctime and algorithm version. It never authorizes cleanup on its own:
//! keep-copy and copy verification at plan/execution time still re-hash the
//! live files. Rows live in the index database so corruption recovery or
//! index reset discards them together with the rest of the rebuildable cache.

use rusqlite::{params, Connection};

use muxlayer_cleanup::dupes::{
    ContentFingerprint, DupFingerprintCache, CONTENT_FINGERPRINT_VERSION,
};

use crate::Result;

pub const MAX_FINGERPRINT_ENTRIES: usize = 200_000;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn load(conn: &Connection) -> Result<DupFingerprintCache> {
    let mut cache = DupFingerprintCache::default();
    let mut stmt = conn.prepare(
        "SELECT object_key, dev, ino_hi, ino, logical_size, mtime_ns, ctime_ns,
                sample_hash, full_hash, algorithm_version, observed_revision
         FROM index_content_fingerprints",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, Option<String>>(7)?,
            r.get::<_, Option<String>>(8)?,
            r.get::<_, i64>(9)?,
            r.get::<_, i64>(10)?,
        ))
    })?;
    for row in rows {
        let (
            key,
            dev,
            ino_hi,
            ino,
            logical_size,
            mtime_ns,
            ctime_ns,
            sample_hash,
            full_hash,
            algorithm_version,
            observed_revision,
        ) = row?;
        if algorithm_version as u32 != CONTENT_FINGERPRINT_VERSION {
            continue;
        }
        cache.revision = cache.revision.max(observed_revision.max(0) as u64);
        cache.entries.insert(
            key,
            ContentFingerprint {
                dev: dev as u64,
                ino_hi: ino_hi as u64,
                ino: ino as u64,
                logical_size: logical_size as u64,
                mtime_ns,
                ctime_ns,
                sample_hash,
                full_hash,
                algorithm_version: algorithm_version as u32,
                observed_revision: observed_revision.max(0) as u64,
            },
        );
    }
    Ok(cache)
}

/// Persist only the entries created or changed since the cache was loaded.
/// Returns the number of rows written. Bounded to `MAX_FINGERPRINT_ENTRIES`
/// by dropping the oldest rows after upsert.
pub fn save(conn: &Connection, cache: &mut DupFingerprintCache) -> Result<usize> {
    cache.prune(MAX_FINGERPRINT_ENTRIES);
    if cache.dirty.is_empty() {
        return Ok(0);
    }
    let updated_ms = now_ms();
    let tx = conn.unchecked_transaction()?;
    let mut written = 0usize;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO index_content_fingerprints(
                object_key, dev, ino_hi, ino, logical_size, mtime_ns, ctime_ns,
                sample_hash, full_hash, algorithm_version, observed_revision, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(object_key) DO UPDATE SET
                dev = excluded.dev,
                ino_hi = excluded.ino_hi,
                ino = excluded.ino,
                logical_size = excluded.logical_size,
                mtime_ns = excluded.mtime_ns,
                ctime_ns = excluded.ctime_ns,
                sample_hash = excluded.sample_hash,
                full_hash = excluded.full_hash,
                algorithm_version = excluded.algorithm_version,
                observed_revision = excluded.observed_revision,
                updated_ms = excluded.updated_ms",
        )?;
        for key in cache.dirty.iter() {
            let Some(e) = cache.entries.get(key) else {
                continue;
            };
            stmt.execute(params![
                key,
                e.dev as i64,
                e.ino_hi as i64,
                e.ino as i64,
                e.logical_size as i64,
                e.mtime_ns,
                e.ctime_ns,
                e.sample_hash,
                e.full_hash,
                e.algorithm_version as i64,
                e.observed_revision as i64,
                updated_ms
            ])?;
            written += 1;
        }
    }
    // Bound the persisted table: remove rows with the oldest revisions once
    // the row count exceeds the cap.
    let total: i64 = tx.query_row("SELECT COUNT(*) FROM index_content_fingerprints", [], |r| {
        r.get(0)
    })?;
    if total as usize > MAX_FINGERPRINT_ENTRIES {
        let excess = total as usize - MAX_FINGERPRINT_ENTRIES;
        tx.execute(
            "DELETE FROM index_content_fingerprints WHERE object_key IN (
                SELECT object_key FROM index_content_fingerprints
                ORDER BY observed_revision ASC LIMIT ?1
             )",
            [excess as i64],
        )?;
    }
    tx.commit()?;
    cache.dirty.clear();
    Ok(written)
}

/// Remove every cached fingerprint (used by explicit cache invalidation /
/// diagnostics; full index reset drops the table through schema reset).
pub fn clear(conn: &Connection) -> Result<usize> {
    Ok(conn.execute("DELETE FROM index_content_fingerprints", [])?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::IndexDb;

    #[test]
    fn save_and_load_roundtrip_preserves_entries_and_bounds_dirty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut db = IndexDb::open(&tmp.path().join("index.sqlite")).unwrap();
        let mut cache = DupFingerprintCache::default();
        cache.entries.insert(
            "1:0:42".to_string(),
            ContentFingerprint {
                dev: 1,
                ino_hi: 0,
                ino: 42,
                logical_size: 1024,
                mtime_ns: 123,
                ctime_ns: 456,
                sample_hash: Some("aa".into()),
                full_hash: Some("bb".into()),
                algorithm_version: CONTENT_FINGERPRINT_VERSION,
                observed_revision: 1,
            },
        );
        cache.dirty.insert("1:0:42".to_string());
        cache.revision = 1;
        assert_eq!(save(&db.conn, &mut cache).unwrap(), 1);
        assert!(cache.dirty.is_empty());
        assert_eq!(save(&db.conn, &mut cache).unwrap(), 0);
        // A second connection (production reader/writer path) sees the entry.
        let loaded = load(&db.conn).unwrap();
        assert_eq!(loaded.entries.len(), 1);
        let e = loaded.entries.get("1:0:42").unwrap();
        assert_eq!(e.full_hash.as_deref(), Some("bb"));
        assert_eq!(e.ctime_ns, 456);
        assert_eq!(loaded.revision, 1);
        assert_eq!(clear(&db.conn).unwrap(), 1);
        assert!(load(&db.conn).unwrap().entries.is_empty());
    }

    #[test]
    fn old_algorithm_version_is_not_loaded() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = IndexDb::open(&tmp.path().join("index.sqlite")).unwrap();
        db.conn
            .execute(
                "INSERT INTO index_content_fingerprints(object_key, dev, ino_hi, ino, logical_size,
                    mtime_ns, ctime_ns, sample_hash, full_hash, algorithm_version, observed_revision, updated_ms)
                 VALUES ('1:0:7', 1, 0, 7, 10, 1, 2, 'aa', 'bb', ?1, 1, 0)",
                [CONTENT_FINGERPRINT_VERSION as i64 + 1],
            )
            .unwrap();
        assert!(load(&db.conn).unwrap().entries.is_empty());
    }
}
