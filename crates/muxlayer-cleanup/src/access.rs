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
    /// Full file content read for duplicate confirmation.
    ContentRead,
    /// Partial content sample read (quick fingerprint).
    ContentSampleRead,
    /// Full SHA-256 content hash.
    ContentHash,
    ContentReadBytes,
    ContentSampleReadBytes,
    ContentHashBytes,
    /// Read performed only to re-verify identity/content safety.
    VerificationRead,
    SecurityVerification,
    HashCacheHit,
    HashCacheMiss,
    ExternalProbe,
    IndexRead,
    IndexWrite,
}

impl AccessKind {
    fn idx(self) -> usize {
        self as usize
    }
    const COUNT: usize = 18;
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

/// Enters a scan consumer for the current thread and restores the previous
/// one on drop (safe for early-return paths and long blocking commands).
pub struct ConsumerGuard {
    prev: Option<ScanConsumer>,
}

impl ConsumerGuard {
    pub fn enter(consumer: ScanConsumer) -> Self {
        let prev = CURRENT_CONSUMER.with(|c| c.replace(Some(consumer)));
        Self { prev }
    }
}

impl Drop for ConsumerGuard {
    fn drop(&mut self) {
        CURRENT_CONSUMER.with(|c| c.set(self.prev));
    }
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

/// Record one full content read of `bytes` (duplicate comparison/confirmation).
pub fn record_content_read(consumer: ScanConsumer, bytes: u64) {
    bump(consumer, AccessKind::ContentRead, 1);
    bump(consumer, AccessKind::ContentReadBytes, bytes);
}

/// Record one partial content sample read (quick fingerprint).
pub fn record_content_sample_read(consumer: ScanConsumer, bytes: u64) {
    bump(consumer, AccessKind::ContentSampleRead, 1);
    bump(consumer, AccessKind::ContentSampleReadBytes, bytes);
}

/// Record one full SHA-256 hash pass of `bytes`.
pub fn record_content_hash(consumer: ScanConsumer, bytes: u64) {
    bump(consumer, AccessKind::ContentHash, 1);
    bump(consumer, AccessKind::ContentHashBytes, bytes);
}

/// Record one manifest/config content read.
pub fn record_manifest_read(consumer: ScanConsumer, bytes: u64) {
    bump(consumer, AccessKind::ManifestRead, 1);
    bump(consumer, AccessKind::ContentReadBytes, bytes);
}

/// Record one read performed for safety/identity re-verification.
pub fn record_verification_read(consumer: ScanConsumer, bytes: u64) {
    bump(consumer, AccessKind::VerificationRead, 1);
    bump(consumer, AccessKind::ContentReadBytes, bytes);
}

pub fn record_security_verification(consumer: ScanConsumer) {
    bump(consumer, AccessKind::SecurityVerification, 1);
}

pub fn record_hash_cache(consumer: ScanConsumer, hit: bool) {
    bump(
        consumer,
        if hit {
            AccessKind::HashCacheHit
        } else {
            AccessKind::HashCacheMiss
        },
        1,
    );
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
static PROCESS_NAMES: OnceLock<Mutex<BTreeMap<String, u64>>> = OnceLock::new();

fn process_kinds() -> &'static Mutex<HashMap<String, u64>> {
    PROCESS_KINDS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn process_names() -> &'static Mutex<BTreeMap<String, u64>> {
    PROCESS_NAMES.get_or_init(|| Mutex::new(BTreeMap::new()))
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
    let name = std::path::Path::new(&lower)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| lower.clone());
    if let Ok(mut names) = process_names().lock() {
        *names.entry(name).or_insert(0) += 1;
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
    if let Ok(mut m) = process_names().lock() {
        m.clear();
    }
    crate::proc::reset_process_records();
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
    /// Full content reads + sample reads (total file-content reads).
    pub content_reads: u64,
    pub file_content_reads: u64,
    pub content_sample_reads: u64,
    /// Full SHA-256 hashes.
    pub content_hashes: u64,
    pub full_content_hashes: u64,
    pub bytes_read: u64,
    pub bytes_hashed: u64,
    pub manifest_reads: u64,
    pub verification_reads: u64,
    pub security_revalidation_reads: u64,
    pub hash_cache_hits: u64,
    pub hash_cache_misses: u64,
    pub consumer_content_reads: BTreeMap<String, u64>,
    pub consumer_content_hashes: BTreeMap<String, u64>,
    pub index_queries: u64,
    pub index_rows_read: u64,
    pub external_processes: u64,
    pub cargo_processes: u64,
    pub git_processes: u64,
    pub other_processes: u64,
    pub process_names: BTreeMap<String, u64>,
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
        let full_reads = get(AccessKind::ContentRead);
        let sample_reads = get(AccessKind::ContentSampleRead);
        let full_hashes = get(AccessKind::ContentHash);
        out.file_content_reads += full_reads;
        out.content_sample_reads += sample_reads;
        out.content_reads += full_reads + sample_reads;
        out.full_content_hashes += full_hashes;
        out.content_hashes += full_hashes;
        out.bytes_read += get(AccessKind::ContentReadBytes)
            + get(AccessKind::ContentSampleReadBytes)
            + get(AccessKind::ContentHashBytes);
        out.bytes_hashed += get(AccessKind::ContentHashBytes);
        out.manifest_reads += get(AccessKind::ManifestRead);
        out.verification_reads += get(AccessKind::VerificationRead);
        out.security_revalidation_reads += get(AccessKind::SecurityVerification);
        out.hash_cache_hits += get(AccessKind::HashCacheHit);
        out.hash_cache_misses += get(AccessKind::HashCacheMiss);
        out.consumer_content_reads
            .insert(consumer.key().to_string(), full_reads + sample_reads);
        out.consumer_content_hashes
            .insert(consumer.key().to_string(), full_hashes);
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
    if let Ok(m) = process_names().lock() {
        out.process_names = m.clone();
    }
    out
}
