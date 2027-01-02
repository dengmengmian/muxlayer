//! Real SQLite index benchmark (100k / 1M / 5M synthetic file entries).
//!
//! Each scale runs in a fresh child process so peak RSS and WAL sizes are
//! measured per scale. Synthetic data includes deep directories, long and
//! Unicode names, hard links, APFS-style full clone groups, sparse attributes
//! and directory aggregates.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use muxlayer_index::db::IndexDb;
use muxlayer_index::query;
use muxlayer_index::writer::{FullScanWriter, ScopeSpec};
use muxlayer_cleanup::inventory::{DirScanEntry, EntryKind};
use serde_json::json;

fn peak_rss_kb() -> u64 {
    #[cfg(unix)]
    {
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        if rc == 0 {
            let raw = usage.ru_maxrss as u64;
            #[cfg(target_os = "macos")]
            {
                return raw / 1024;
            }
            #[cfg(not(target_os = "macos"))]
            {
                return raw;
            }
        }
        0
    }
    #[cfg(not(unix))]
    {
        0
    }
}

fn median_ms(mut samples: Vec<f64>) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    samples[samples.len() / 2]
}

struct Generator {
    target_files: u64,
    target_dirs: u64,
    dirs_created: u64,
    files_emitted: u64,
    next_ino: u64,
    next_dir_ino: u64,
    seq: u64,
    last_file: Option<(u64, u64, u64)>,
    clone_pending: Option<(u64, u64, u64)>,
    wal_peak: u64,
    wal_path: Option<PathBuf>,
}

const BRANCH: usize = 16;
const FILES_PER_DIR: u64 = 8;

impl Generator {
    fn new(target_files: u64, wal_path: Option<PathBuf>) -> Self {
        let target_dirs = (target_files + FILES_PER_DIR - 1).max(1) / FILES_PER_DIR;
        Self {
            target_files,
            target_dirs: target_dirs.max(1),
            dirs_created: 0,
            files_emitted: 0,
            next_ino: 100,
            next_dir_ino: 1_000_000_000,
            seq: 0,
            last_file: None,
            clone_pending: None,
            wal_peak: 0,
            wal_path,
        }
    }

    fn sample_wal(&mut self) {
        if let Some(path) = &self.wal_path {
            if let Ok(meta) = fs::metadata(path) {
                self.wal_peak = self.wal_peak.max(meta.len());
            }
        }
    }

    fn file_entry(&mut self, logical: u64, allocated: u64) -> DirScanEntry {
        self.seq += 1;
        let seq = self.seq;
        let name = if seq % 100 == 0 {
            format!("中文_文件_{seq:08}.bin")
        } else if seq % 37 == 0 {
            format!("long_file_name_with_extra_context_for_path_depth_{seq:010}_payload.dat")
        } else {
            format!("f_{seq:09}.bin")
        };
        let ino = self.next_ino;
        self.next_ino += 1;
        let (clone_id, clone_known, clone_ref, ext_flags) = if seq % 500 == 1 {
            // start a clone pair: both files share data stream blocks
            let alloc = 1024 * 1024;
            self.clone_pending = Some((ino, alloc, seq));
            let _ = alloc;
            (ino, true, 2, 0x41)
        } else if let Some((clone_id, _alloc, _)) = self.clone_pending.take() {
            (clone_id, true, 2, 0x41)
        } else {
            (0, false, 0, 0)
        };
        let logical = if clone_known && ext_flags == 0x41 {
            1024 * 1024
        } else {
            logical
        };
        let allocated = if clone_known && ext_flags == 0x41 {
            1024 * 1024
        } else {
            allocated
        };
        let entry = DirScanEntry {
            name: name.into(),
            kind: EntryKind::File,
            dev: 1,
            ino,
            ino_hi: 0,
            identity_known: true,
            nlink: 1,
            nlink_known: true,
            logical_bytes: logical,
            allocated_bytes: allocated,
            allocated_known: true,
            mtime_ns: Some(1_700_000_000_000_000_000 + seq as i64 * 1000),
            ctime_ns: Some(1_700_000_000_000_000_000 + seq as i64 * 1000),
            flags: if seq % 97 == 0 { 0x20 } else { 0 },
            dataless: false,
            clone_id,
            clone_known,
            clone_ref_count: clone_ref,
            ext_flags,
        };
        self.last_file = Some((ino, logical, allocated));
        entry
    }

    fn hardlink_entry(&mut self) -> Option<DirScanEntry> {
        let (ino, logical, allocated) = self.last_file?;
        self.seq += 1;
        Some(DirScanEntry {
            name: format!("hardlink_{:09}.bin", self.seq).into(),
            kind: EntryKind::File,
            dev: 1,
            ino,
            ino_hi: 0,
            identity_known: true,
            nlink: 2,
            nlink_known: true,
            logical_bytes: logical,
            allocated_bytes: allocated,
            allocated_known: true,
            mtime_ns: Some(1_700_000_000_000_000_000),
            ctime_ns: Some(1_700_000_000_000_000_000),
            flags: 0,
            dataless: false,
            clone_id: 0,
            clone_known: false,
            clone_ref_count: 0,
            ext_flags: 0,
        })
    }

    fn dir_entry(&mut self, index: usize) -> DirScanEntry {
        let ino = self.next_dir_ino;
        self.next_dir_ino += 1;
        DirScanEntry {
            name: format!("dir_{index:04}").into(),
            kind: EntryKind::Dir,
            dev: 1,
            ino,
            ino_hi: 0,
            identity_known: true,
            nlink: 2,
            nlink_known: true,
            logical_bytes: 0,
            allocated_bytes: 0,
            allocated_known: true,
            mtime_ns: Some(1_700_000_000_000_000_000),
            ctime_ns: Some(1_700_000_000_000_000_000),
            flags: 0,
            dataless: false,
            clone_id: 0,
            clone_known: false,
            clone_ref_count: 0,
            ext_flags: 0,
        }
    }
}

fn emit_dir(
    writer: &mut FullScanWriter<'_>,
    gen: &mut Generator,
    path: &Path,
    depth: usize,
    children_budget: &mut usize,
) -> Result<(), String> {
    // Files for this directory.
    let remaining_dirs = gen.target_dirs.saturating_sub(gen.dirs_created);
    let remaining_files = gen.target_files.saturating_sub(gen.files_emitted);
    let files_here = if remaining_dirs <= 1 {
        remaining_files
    } else {
        let reserve = (remaining_dirs - 1).saturating_mul(FILES_PER_DIR);
        FILES_PER_DIR.min(remaining_files.saturating_sub(reserve))
    };
    let mut batch: Vec<DirScanEntry> = Vec::with_capacity(files_here as usize + BRANCH);
    for i in 0..files_here {
        let emitted_idx = gen.files_emitted;
        if emitted_idx > 0 && emitted_idx % 2000 == 0 && i == 0 {
            if let Some(link) = gen.hardlink_entry() {
                batch.push(link);
            }
        }
        let size = 4096 + ((emitted_idx % 32) * 4096);
        batch.push(gen.file_entry(size, size));
        gen.files_emitted += 1;
    }
    writer
        .ingest_batch(path, &batch)
        .map_err(|e| e.to_string())?;
    gen.dirs_created += 1;

    // Child directories (branching, bounded depth).
    let mut child_paths: Vec<PathBuf> = Vec::new();
    let mut children = 0usize;
    while children < BRANCH
        && gen.dirs_created < gen.target_dirs
        && depth < 12
        && *children_budget > 0
    {
        let entry = gen.dir_entry(children);
        let child_path = path.join(&entry.name);
        writer
            .ingest(path, &entry)
            .map_err(|e| e.to_string())?;
        child_paths.push(child_path);
        children += 1;
        *children_budget -= 1;
    }
    for child in child_paths {
        emit_dir(writer, gen, &child, depth + 1, children_budget)?;
    }
    if gen.dirs_created % 500 == 0 {
        gen.sample_wal();
    }
    Ok(())
}

fn run_crash_phase_child(
    db_path: &Path,
    scope: &str,
    root: &Path,
    scale: u64,
    phase: &str,
) -> Result<(), String> {
    use std::io::Write;
    let mut db = IndexDb::open(db_path).map_err(|e| e.to_string())?;
    let spec = ScopeSpec {
        root: root.to_path_buf(),
        scope_fingerprint: scope.to_string(),
    };
    let mut writer = FullScanWriter::begin(&mut db, &spec).map_err(|e| e.to_string())?;
    let target = match phase {
        "write_1" => (scale / 100).max(1),
        "write_25" => (scale * 25 / 100).max(1),
        "write_50" => (scale * 50 / 100).max(1),
        "write_90" => (scale * 90 / 100).max(1),
        "staging_complete" => scale,
        other => return Err(format!("unknown crash phase {other}")),
    };
    let mut gen = Generator::new(target, None);
    let mut budget = usize::MAX;
    emit_dir(&mut writer, &mut gen, &spec.root, 0, &mut budget)?;
    let counters = writer.counters.clone();
    let db_bytes = fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    let wal_bytes = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    let record = json!({
        "phase": phase,
        "requested_records": scale,
        "target_records": target,
        "generated_records": gen.files_emitted,
        "entries_ingested": counters.entries,
        "files_ingested": counters.files,
        "dirs_ingested": counters.dirs,
        "database_bytes": db_bytes,
        "wal_bytes": wal_bytes,
        "crash_phase": phase,
    });
    println!("CRASH_CHILD_JSON:{record}");
    let _ = std::io::stdout().flush();
    std::process::exit(99);
}

fn run_child(scale: u64, work_dir: &Path, crash_child: bool) -> Result<(), String> {
    if crash_child {
        // Invoked as: --crash-child <db> <scope> <root>
        let db_path = PathBuf::from(std::env::var("BENCH_CRASH_DB").map_err(|e| e.to_string())?);
        let scope = std::env::var("BENCH_CRASH_SCOPE").map_err(|e| e.to_string())?;
        let root = PathBuf::from(std::env::var("BENCH_CRASH_ROOT").map_err(|e| e.to_string())?);
        let mut db = IndexDb::open(&db_path).map_err(|e| e.to_string())?;
        let spec = ScopeSpec {
            root,
            scope_fingerprint: scope,
        };
        let mut writer = FullScanWriter::begin(&mut db, &spec).map_err(|e| e.to_string())?;
        let mut gen = Generator::new(2000, None);
        let mut budget = 100;
        let _ = emit_dir(&mut writer, &mut gen, &spec.root, 0, &mut budget);
        // Simulate abrupt process crash before commit: no Drop, no rollback.
        eprintln!("crash child exiting without commit");
        std::process::exit(99);
    }
    let scale_dir = work_dir.join(format!("scale-{scale}"));
    let _ = fs::remove_dir_all(&scale_dir);
    fs::create_dir_all(&scale_dir).map_err(|e| e.to_string())?;
    let db_path = scale_dir.join("index.sqlite");
    let root = scale_dir.join("root");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let spec = ScopeSpec::for_root(&root);

    let t_init = Instant::now();
    let mut db = IndexDb::open(&db_path).map_err(|e| e.to_string())?;
    let mut writer = FullScanWriter::begin(&mut db, &spec).map_err(|e| e.to_string())?;
    let init_ms = t_init.elapsed().as_secs_f64() * 1000.0;

    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    let mut gen = Generator::new(scale, Some(wal_path));
    let mut budget = usize::MAX;
    let t_write = Instant::now();
    emit_dir(&mut writer, &mut gen, &root, 0, &mut budget)?;
    let write_ms = t_write.elapsed().as_secs_f64() * 1000.0;
    gen.sample_wal();

    let t_finish = Instant::now();
    let report = writer.finish("{}", None).map_err(|e| e.to_string())?;
    let finish_ms = t_finish.elapsed().as_secs_f64() * 1000.0;
    let write_total_ms = write_ms + finish_ms;
    let throughput = scale as f64 / (write_total_ms / 1000.0).max(0.001);

    // Flush WAL for stable on-disk size measurement.
    let _ = db.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    let db_bytes = db.size_on_disk();

    // Query benchmarks.
    let scope = spec.scope_fingerprint.clone();
    let mut summary_samples = Vec::new();
    for _ in 0..7 {
        let t = Instant::now();
        let _ = query::summary(&db.conn, &scope).map_err(|e| e.to_string())?;
        summary_samples.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let summary_ms = median_ms(summary_samples);

    let t = Instant::now();
    let top = query::top_files(&db.conn, &scope, 100).map_err(|e| e.to_string())?;
    let top100_ms = t.elapsed().as_secs_f64() * 1000.0;
    let top100_rows = top.len();

    let t = Instant::now();
    let page = query::page_files(&db.conn, &scope, 10_000, 50, 0).map_err(|e| e.to_string())?;
    let page_ms = t.elapsed().as_secs_f64() * 1000.0;
    let page_total = page.total;

    let lookup_lo: i64 = 100 + (scale / 2) as i64;
    let mut identity_samples = Vec::new();
    for _ in 0..9 {
        let t = Instant::now();
        let found = query::lookup_identity(&db.conn, &scope, 0, lookup_lo as u64)
            .map_err(|e| e.to_string())?;
        assert!(found.is_some(), "identity lookup should find indexed file");
        identity_samples.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let identity_ms = median_ms(identity_samples);

    // Single-row update (with transaction commit).
    let mut single_samples = Vec::new();
    for i in 0..9 {
        let t = Instant::now();
        db.conn.execute_batch("BEGIN IMMEDIATE;").map_err(|e| e.to_string())?;
        db.conn
            .execute(
                "UPDATE index_file_objects SET mtime_ns = mtime_ns + 1 WHERE id = (SELECT MIN(id) + ?1 FROM index_file_objects)",
                [i as i64],
            )
            .map_err(|e| e.to_string())?;
        db.conn.execute_batch("COMMIT;").map_err(|e| e.to_string())?;
        single_samples.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let single_update_ms = median_ms(single_samples);

    // Batch update of 1000 rows (incremental-style churn).
    let t = Instant::now();
    db.conn.execute_batch("BEGIN IMMEDIATE;").map_err(|e| e.to_string())?;
    db.conn
        .execute(
            "UPDATE index_file_objects SET mtime_ns = mtime_ns + 1 WHERE id IN (SELECT id FROM index_file_objects ORDER BY id DESC LIMIT 1000)",
            [],
        )
        .map_err(|e| e.to_string())?;
    db.conn.execute_batch("COMMIT;").map_err(|e| e.to_string())?;
    let batch_update_ms = t.elapsed().as_secs_f64() * 1000.0;

    // Large directory rename: update one directory row; descendant paths are
    // derived by parent chain, so no per-child rewrite is needed.
    let dir_id: i64 = db
        .conn
        .query_row(
            "SELECT id FROM index_directories WHERE depth = 1 LIMIT 1",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let deep_id: i64 = db
        .conn
        .query_row(
            "SELECT id FROM index_directories WHERE depth = 4 LIMIT 1",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let t = Instant::now();
    db.conn.execute_batch("BEGIN IMMEDIATE;").map_err(|e| e.to_string())?;
    db.conn
        .execute(
            "UPDATE index_directories SET name = ?1 WHERE id = ?2",
            rusqlite::params![b"renamed_hot_dir".to_vec(), dir_id],
        )
        .map_err(|e| e.to_string())?;
    db.conn.execute_batch("COMMIT;").map_err(|e| e.to_string())?;
    let _ = query::path_for_dir(&db.conn, &scope, deep_id).map_err(|e| e.to_string())?;
    let large_dir_rename_ms = t.elapsed().as_secs_f64() * 1000.0;

    // Crash recovery: copy DB (checkpointed), run child that wipes rows in an
    // uncommitted transaction and exits abruptly; reopen and verify old data.
    let crash_db = scale_dir.join("crash.sqlite");
    let _ = db.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    fs::copy(&db_path, &crash_db).map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let status = Command::new(&exe)
        .args(["--crash-child", &scale.to_string()])
        .env("BENCH_CRASH_DB", &crash_db)
        .env("BENCH_CRASH_SCOPE", &scope)
        .env("BENCH_CRASH_ROOT", &root)
        .status()
        .map_err(|e| e.to_string())?;
    assert_eq!(
        status.code(),
        Some(99),
        "crash child must exit abruptly with the sentinel code 99"
    );
    let t = Instant::now();
    let recovered = IndexDb::open(&crash_db).map_err(|e| e.to_string())?;
    assert!(recovered.verify_healthy().map_err(|e| e.to_string())?);
    let recovered_summary = query::summary(&recovered.conn, &scope)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "missing summary after crash recovery".to_string())?;
    let recovery_ms = t.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(
        recovered_summary.files, report.accounting.files,
        "crash recovery must preserve previous committed generation"
    );
    drop(recovered);
    let _ = fs::remove_file(&crash_db);

    // Large-scale phased interruption matrix: drive the real writer to
    // controlled write fractions (and full staging before publish) in an
    // independent child, terminate with the sentinel exit code, then verify
    // the previous committed generation remains intact.
    let mut crash_matrix: Vec<serde_json::Value> = Vec::new();
    if scale >= 1_000_000 && std::env::var_os("BENCH_SKIP_CRASH").is_none() {
        let _ = db.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        let previous_files = report.accounting.files;
        for phase in ["write_1", "write_25", "write_50", "write_90", "staging_complete"] {
            // Each phase starts from an independent copy of the checkpointed
            // baseline so one phase's uncommitted staging rows cannot slow or
            // contaminate the next phase's cleanup/write timing.
            let phase_db = scale_dir.join(format!("phase-{phase}.sqlite"));
            let _ = fs::remove_file(&phase_db);
            let _ = fs::remove_file(format!("{}-wal", phase_db.display()));
            let _ = fs::remove_file(format!("{}-shm", phase_db.display()));
            fs::copy(&db_path, &phase_db).map_err(|e| e.to_string())?;
            let child = Command::new(&exe)
                .args([
                    "--crash-phase",
                    &phase_db.to_string_lossy(),
                    &scope,
                    &root.to_string_lossy(),
                    &scale.to_string(),
                    phase,
                ])
                .output()
                .map_err(|e| e.to_string())?;
            if child.status.code() != Some(99) {
                return Err(format!(
                    "crash phase {phase} expected exit 99, got {:?}: {}",
                    child.status.code(),
                    String::from_utf8_lossy(&child.stderr)
                ));
            }
            let child_line = String::from_utf8_lossy(&child.stdout)
                .lines()
                .find(|l| l.starts_with("CRASH_CHILD_JSON:"))
                .and_then(|l| serde_json::from_str::<serde_json::Value>(l.trim_start_matches("CRASH_CHILD_JSON:")).ok())
                .unwrap_or_else(|| json!({}));
            let t_open = Instant::now();
            let check = IndexDb::open(&phase_db).map_err(|e| e.to_string())?;
            let open_ms = t_open.elapsed().as_secs_f64() * 1000.0;
            let t_summary = Instant::now();
            let active_summary = query::summary(&check.conn, &scope)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "missing active summary after phased crash".to_string())?;
            let first_valid_summary_ms = t_summary.elapsed().as_secs_f64() * 1000.0;
            let t_validate = Instant::now();
            let healthy = check.verify_healthy().map_err(|e| e.to_string())?;
            let full_validation_ms = t_validate.elapsed().as_secs_f64() * 1000.0;
            let staging_generations: i64 = check
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM index_generations WHERE scope_fingerprint = ?1 AND status = 'building'",
                    [&scope],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            assert!(healthy, "index must stay healthy after {phase}");
            assert_eq!(
                active_summary.files, previous_files,
                "previous committed generation must remain complete after {phase}"
            );
            let mut row = child_line;
            if let Some(obj) = row.as_object_mut() {
                obj.insert("open_ms".into(), json!(open_ms));
                obj.insert("first_valid_summary_ms".into(), json!(first_valid_summary_ms));
                obj.insert("full_validation_ms".into(), json!(full_validation_ms));
                obj.insert("previous_generation_available".into(), json!(true));
                obj.insert("previous_files_preserved".into(), json!(active_summary.files == previous_files));
                obj.insert("staging_building_generations".into(), json!(staging_generations));
                obj.insert("expected_exit_code".into(), json!(99));
                obj.insert("actual_exit_code".into(), json!(child.status.code()));
            }
            crash_matrix.push(row);
            drop(check);
            let _ = fs::remove_file(&phase_db);
            let _ = fs::remove_file(format!("{}-wal", phase_db.display()));
            let _ = fs::remove_file(format!("{}-shm", phase_db.display()));
        }
    }

    let peak_rss_kb_val = peak_rss_kb();
    let out = json!({
        "scale": scale,
        "files": report.counters.files,
        "dirs": report.counters.dirs,
        "entries": report.counters.entries,
        "initMs": init_ms,
        "writeMs": write_ms,
        "finishMs": finish_ms,
        "writeTotalMs": write_total_ms,
        "writeThroughputFilesPerSec": throughput,
        "dbBytes": db_bytes,
        "walPeakBytes": gen.wal_peak,
        "peakRssKb": peak_rss_kb_val,
        "summaryMs": summary_ms,
        "top100Ms": top100_ms,
        "top100Rows": top100_rows,
        "pageMs": page_ms,
        "pageTotal": page_total,
        "identityMs": identity_ms,
        "singleUpdateMs": single_update_ms,
        "batchUpdateMs": batch_update_ms,
        "largeDirRenameMs": large_dir_rename_ms,
        "crashRecoveryMs": recovery_ms,
        "crashMatrix": crash_matrix,
        "accounting": report.accounting,
    });
    println!("{}", out);
    // Clean the large benchmark DB after collecting metrics unless KEEP is set
    // for query-plan inspection.
    drop(db);
    if std::env::var("BENCH_KEEP").is_err() {
        let _ = fs::remove_dir_all(&scale_dir);
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("--crash-phase") {
        let db = PathBuf::from(args.get(2).cloned().unwrap_or_default());
        let scope = args.get(3).cloned().unwrap_or_default();
        let root = PathBuf::from(args.get(4).cloned().unwrap_or_default());
        let scale: u64 = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(0);
        let phase = args.get(6).cloned().unwrap_or_default();
        if let Err(e) = run_crash_phase_child(&db, &scope, &root, scale, &phase) {
            eprintln!("crash phase child error: {e}");
            std::process::exit(2);
        }
        return;
    }
    if args.get(1).map(|s| s.as_str()) == Some("--crash-child") {
        let scale: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
        let work = std::env::temp_dir();
        if let Err(e) = run_child(scale, &work, true) {
            eprintln!("crash child error: {e}");
            std::process::exit(2);
        }
        return;
    }
    if args.get(1).map(|s| s.as_str()) == Some("--child") {
        let scale: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
        let work = args.get(3).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        if let Err(e) = run_child(scale, &work, false) {
            eprintln!("bench child failed: {e}");
            std::process::exit(2);
        }
        return;
    }
    let mut scales: Vec<u64> = vec![100_000, 1_000_000, 5_000_000];
    let mut work_dir = PathBuf::from("/private/tmp/muxlayer-r9-index-bench");
    let mut out_path: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--scales" if i + 1 < args.len() => {
                scales = args[i + 1]
                    .split(',')
                    .filter_map(|s| s.trim().parse().ok())
                    .collect();
                i += 2;
            }
            "--work-dir" if i + 1 < args.len() => {
                work_dir = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--out" if i + 1 < args.len() => {
                out_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            _ => i += 1,
        }
    }
    if let Err(e) = fs::create_dir_all(&work_dir) {
        eprintln!("cannot create work dir: {e}");
        std::process::exit(1);
    }
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("current_exe: {e}");
            std::process::exit(1);
        }
    };
    let mut results = Vec::new();
    for scale in scales {
        let started = Instant::now();
        let output = match Command::new(&exe)
            .args(["--child", &scale.to_string(), work_dir.to_str().unwrap_or("/private/tmp")])
            .output()
        {
            Ok(o) => o,
            Err(e) => {
                eprintln!("failed to spawn scale {scale}: {e}");
                std::process::exit(1);
            }
        };
        if !output.status.success() {
            eprintln!(
                "scale {scale} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            std::process::exit(1);
        }
        let line = String::from_utf8_lossy(&output.stdout);
        let line = line.lines().last().unwrap_or("").trim();
        let value: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("bad bench output for {scale}: {e}\n{line}");
                std::process::exit(1);
            }
        };
        eprintln!(
            "scale {scale} done in {:.1}s wall",
            started.elapsed().as_secs_f64()
        );
        results.push(value);
    }
    let report = json!({
        "generatedAtMs": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0),
        "note": "Synthetic metadata benchmark on local APFS; OS page cache is warm after first scale; no real user files touched.",
        "results": results,
    });
    let text = serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string());
    println!("{text}");
    if let Some(path) = out_path {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, text);
    }
}
