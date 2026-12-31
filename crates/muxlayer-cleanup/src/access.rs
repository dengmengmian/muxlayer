//! Cross-module filesystem access instrumentation (Batch A.1.1).
//!
//! Cheap atomic counters are always available for production code; full
//! directory-identity deduplication (unique directories, re-enumeration) only
//! runs when diagnostic mode is enabled (environment `MUXLAYER_SCAN_DIAG=1`
//! or `set_diagnostic(true)` in tests/benchmarks), so production never keeps a
//! multi-million path set in memory just for metrics.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanConsumer {
    Inventory,
    Disk,
    Large,
    Duplicates,
    Developer,
    Smart,
    Application,
    Accounting,
    Snapshot,
    Verification,
    IndexRead,
}

impl ScanConsumer {
    pub fn key(self) -> &'static str {
        match self {
            Self::Inventory => "inventory",
            Self::Disk => "disk",
            Self::Large => "large",
            Self::Duplicates => "dupes",
            Self::Developer => "developer",
            Self::Smart => "smart",
            Self::Application => "application",
            Self::Accounting => "accounting",
            Self::Snapshot => "snapshot",
            Self::Verification => "verification",
            Self::IndexRead => "index_read",
        }
    }
    fn idx(self) -> usize {
        self as usize
    }
    const COUNT: usize = 11;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessKind {
    DirectoryEnumeration,
    NativeBulkEnumeration,
    FileMetadata,
    MetadataFallback,
    ManifestRead,
    ContentRead,
    ContentHash,
    SecurityVerification,
    ExternalProbe,
    IndexRead,
    IndexWrite,
}

impl AccessKind {
    fn idx(self) -> usize {
        self as usize
    }
    const COUNT: usize = 11;
}

const COUNTER_SLOTS: usize = ScanConsumer::COUNT * AccessKind::COUNT;
static COUNTERS: [AtomicU64; COUNTER_SLOTS] =
    [const { AtomicU64::new(0) }; COUNTER_SLOTS];
static DIAGNOSTIC: AtomicBool = AtomicBool::new(false);
static DIAG_INIT: OnceLock<()> = OnceLock::new();

fn ensure_diag_env() {
    DIAG_INIT.get_or_init(|| {
        if let Ok(v) = std::env::var("MUXLAYER_SCAN_DIAG") {
            if matches!(v.as_str(), "1" | "true" | "yes") {
                DIAGNOSTIC.store(true, Ordering::Relaxed);
            }
        }
    });
}

pub fn set_diagnostic(on: bool) {
    DIAGNOSTIC.store(on, Ordering::Relaxed);
}

pub fn diagnostic_enabled() -> bool {
    ensure_diag_env();
    DIAGNOSTIC.load(Ordering::Relaxed)
}

thread_local! {
    static CURRENT_CONSUMER: Cell<Option<ScanConsumer>> = const { Cell::new(None) };
}

pub fn current_consumer() -> ScanConsumer {
    CURRENT_CONSUMER.with(|c| c.get().unwrap_or(ScanConsumer::Inventory))
}

pub fn with_consumer<R>(consumer: ScanConsumer, f: impl FnOnce() -> R) -> R {
    let prev = CURRENT_CONSUMER.with(|c| c.replace(Some(consumer)));
    let out = f();
    CURRENT_CONSUMER.with(|c| c.set(prev));
    out
}

fn bump(consumer: ScanConsumer, kind: AccessKind, n: u64) {
    if n == 0 {
        return;
    }
    COUNTERS[consumer.idx() * AccessKind::COUNT + kind.idx()].fetch_add(n, Ordering::Relaxed);
}

pub fn record(kind: AccessKind, n: u64) {
    bump(current_consumer(), kind, n);
}

pub fn record_for(consumer: ScanConsumer, kind: AccessKind, n: u64) {
    bump(consumer, kind, n);
}

fn diag_visits() -> &'static Mutex<HashMap<PathBuf, HashMap<ScanConsumer, u64>>> {
    static MAP: OnceLock<Mutex<HashMap<PathBuf, HashMap<ScanConsumer, u64>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Record one complete directory enumeration session (not an individual bulk
/// API buffer call) for the current consumer.
pub fn record_directory_enumeration(path: &Path) {
    record_directory_enumeration_for(current_consumer(), path);
}

pub fn record_directory_enumeration_for(consumer: ScanConsumer, path: &Path) {
    bump(consumer, AccessKind::DirectoryEnumeration, 1);
    if diagnostic_enabled() {
        if let Ok(mut map) = diag_visits().lock() {
            let entry = map.entry(path.to_path_buf()).or_default();
            *entry.entry(consumer).or_insert(0) += 1;
        }
    }
}

/// Record one directory enumeration session without diagnostic path tracking
/// (used by the index-derived consumers which never touch the filesystem).
pub fn record_derived_directory(consumer: ScanConsumer, n: u64) {
    bump(consumer, AccessKind::IndexRead, n);
}

static PROCESS_KINDS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();

fn process_kinds() -> &'static Mutex<HashMap<String, u64>> {
    PROCESS_KINDS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn record_process(program: &str) {
    bump(current_consumer(), AccessKind::ExternalProbe, 1);
    let lower = program.to_ascii_lowercase();
    let key = if lower.contains("cargo") {
        "cargo"
    } else if lower.contains("git") {
        "git"
    } else {
        "other"
    };
    if let Ok(mut m) = process_kinds().lock() {
        *m.entry(key.to_string()).or_insert(0) += 1;
    }
}

static INDEX_QUERIES: AtomicU64 = AtomicU64::new(0);
static INDEX_ROWS: AtomicU64 = AtomicU64::new(0);

pub fn record_index_read(queries: u64, rows: u64) {
    INDEX_QUERIES.fetch_add(queries, Ordering::Relaxed);
    INDEX_ROWS.fetch_add(rows, Ordering::Relaxed);
    bump(ScanConsumer::IndexRead, AccessKind::IndexRead, queries);
}

/// Counted directory listing wrapper: records one complete directory
/// enumeration only after the OS open succeeds.
pub fn read_dir_counted(path: &Path) -> std::io::Result<std::fs::ReadDir> {
    let res = std::fs::read_dir(path);
    if res.is_ok() {
        record_directory_enumeration(path);
    }
    res
}

pub fn reset() {
    for k in &COUNTERS {
        k.store(0, Ordering::Relaxed);
    }
    if let Ok(mut m) = diag_visits().lock() {
        m.clear();
    }
    INDEX_QUERIES.store(0, Ordering::Relaxed);
    INDEX_ROWS.store(0, Ordering::Relaxed);
    if let Ok(mut m) = process_kinds().lock() {
        m.clear();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessSnapshot {
    pub unique_directory_objects: u64,
    pub directory_enumeration_sessions: u64,
    pub directory_reenumeration_sessions: u64,
    pub directory_first_visit_count: u64,
    pub base_enumeration_factor: f64,
    pub metadata_lookups: u64,
    pub metadata_fallback_lookups: u64,
    pub content_reads: u64,
    pub content_hashes: u64,
    pub manifest_reads: u64,
    pub index_queries: u64,
    pub index_rows_read: u64,
    pub external_processes: u64,
    pub cargo_processes: u64,
    pub git_processes: u64,
    pub other_processes: u64,
    pub consumer_directory_visits: BTreeMap<String, u64>,
    pub consumer_metadata_lookups: BTreeMap<String, u64>,
    pub consumer_native_bulk: BTreeMap<String, u64>,
}

pub fn snapshot() -> AccessSnapshot {
    let mut out = AccessSnapshot::default();
    let mut total_dir = 0u64;
    for (ci, consumer) in [
        ScanConsumer::Inventory,
        ScanConsumer::Disk,
        ScanConsumer::Large,
        ScanConsumer::Duplicates,
        ScanConsumer::Developer,
        ScanConsumer::Smart,
        ScanConsumer::Application,
        ScanConsumer::Accounting,
        ScanConsumer::Snapshot,
        ScanConsumer::Verification,
        ScanConsumer::IndexRead,
    ]
    .into_iter()
    .enumerate()
    {
        let get = |k: AccessKind| COUNTERS[ci * AccessKind::COUNT + k.idx()].load(Ordering::Relaxed);
        let dir = get(AccessKind::DirectoryEnumeration);
        let bulk = get(AccessKind::NativeBulkEnumeration);
        let meta = get(AccessKind::FileMetadata);
        let fallback = get(AccessKind::MetadataFallback);
        total_dir += dir;
        out.consumer_directory_visits.insert(consumer.key().to_string(), dir);
        out.consumer_metadata_lookups.insert(consumer.key().to_string(), meta);
        out.consumer_native_bulk.insert(consumer.key().to_string(), bulk);
        out.metadata_lookups += meta;
        out.metadata_fallback_lookups += fallback;
        out.content_reads += get(AccessKind::ContentRead);
        out.content_hashes += get(AccessKind::ContentHash);
        out.manifest_reads += get(AccessKind::ManifestRead);
        out.external_processes += get(AccessKind::ExternalProbe);
    }
    out.directory_enumeration_sessions = total_dir;
    if let Ok(map) = diag_visits().lock() {
        let mut unique = 0u64;
        let mut re = 0u64;
        for visits in map.values() {
            let total: u64 = visits.values().sum();
            if total > 0 {
                unique += 1;
                re += total.saturating_sub(1);
            }
        }
        out.unique_directory_objects = unique;
        out.directory_first_visit_count = unique;
        out.directory_reenumeration_sessions = re;
    }
    out.base_enumeration_factor = if out.unique_directory_objects > 0 {
        out.directory_enumeration_sessions as f64 / out.unique_directory_objects as f64
    } else {
        0.0
    };
    out.index_queries = INDEX_QUERIES.load(Ordering::Relaxed);
    out.index_rows_read = INDEX_ROWS.load(Ordering::Relaxed);
    if let Ok(m) = process_kinds().lock() {
        out.cargo_processes = *m.get("cargo").unwrap_or(&0);
        out.git_processes = *m.get("git").unwrap_or(&0);
        out.other_processes = *m.get("other").unwrap_or(&0);
    }
    out
}
