//! Read-only real-directory index benchmark (writes only the index database).
//! Usage: muxlayer-index-real <root> <db-path> [--keep]

use std::time::Instant;

use muxlayer_index::db::IndexDb;
use muxlayer_index::query;
use muxlayer_index::sync::build_full_index;
use muxlayer_index::writer::ScopeSpec;
use serde_json::json;

fn peak_rss_kb() -> u64 {
    #[cfg(unix)]
    {
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } == 0 {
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

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let root = args.get(1).map(std::path::PathBuf::from).unwrap_or_else(|| {
        eprintln!("usage: muxlayer-index-real <root> <db-path> [--keep]");
        std::process::exit(2);
    });
    let db_path = args
        .get(2)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/private/tmp/muxlayer-index-real.sqlite"));
    let keep = args.iter().any(|a| a == "--keep");
    if db_path.exists() {
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
    }
    let started = Instant::now();
    let mut db = match IndexDb::open(&db_path) {
        Ok(db) => db,
        Err(e) => {
            eprintln!("open failed: {e}");
            std::process::exit(1);
        }
    };
    let spec = ScopeSpec::for_root(&root);
    let concurrency = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 8);
    let report = match build_full_index(&mut db, &spec, concurrency, None, "{}", None) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("build failed: {e}");
            std::process::exit(1);
        }
    };
    let wall_ms = started.elapsed().as_millis() as u64;
    let _ = db.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    let db_bytes = db.size_on_disk();
    let scope = spec.scope_fingerprint.clone();
    let t = Instant::now();
    let summary = query::summary(&db.conn, &scope).ok().flatten();
    let summary_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let top = query::top_files(&db.conn, &scope, 100).map(|v| v.len()).unwrap_or(0);
    let top_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let page = query::page_files(&db.conn, &scope, 0, 100, 0).map(|p| p.rows.len()).unwrap_or(0);
    let page_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let dirs = query::top_directories(&db.conn, &scope, 100).map(|v| v.len()).unwrap_or(0);
    let dirs_ms = t.elapsed().as_secs_f64() * 1000.0;
    let out = json!({
        "root": root.to_string_lossy(),
        "wallMs": wall_ms,
        "concurrency": concurrency,
        "files": report.counters.files,
        "dirs": report.counters.dirs,
        "entries": report.counters.entries,
        "symlinks": report.counters.symlinks,
        "errors": report.counters.errors,
        "dbBytes": db_bytes,
        "peakRssKb": peak_rss_kb(),
        "summaryMs": summary_ms,
        "topFilesMs": top_ms,
        "topFiles": top,
        "pageMs": page_ms,
        "pageRows": page,
        "topDirsMs": dirs_ms,
        "topDirs": dirs,
        "accounting": summary,
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    drop(db);
    if !keep {
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
    }
}
