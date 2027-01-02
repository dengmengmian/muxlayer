//! R7 desktop adapter: duplicate scan job with scope resolution and shared
//! snapshot reuse, paged grouped view and quarantine plan with last-valid-copy
//! protection built into plan creation/execution.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::AppError;

use muxlayer_cleanup::dupes::{
    scan_duplicates_from_snapshot_with_cache, scan_duplicates_resolved_roots_with_cache,
    DupErrorCounts, DupFingerprintStats, DupGroup, DupHardlinkGroup, DupKeepRef, DupProgress,
    DupScanOptions, DupScanResult,
};
use muxlayer_cleanup::scope::{ResolvedScope, ScanScope};
use muxlayer_cleanup::snapshot::{ScanCounters, ScanCoverage};
use muxlayer_cleanup::types::ScanIdentity;

use super::fileplans::{create_file_plan, FilePlanItemSpec, FilePlanView};
use super::manager::CleanupManager;
use super::scope_api;
use super::shared::{CleanupShared, JobSlot, JobView};

#[derive(Default)]
pub struct DupesCache {
    pub slot: JobSlot<Arc<DupesScanCache>>,
    pub scope: std::sync::Mutex<Option<ResolvedScope>>,
}

#[derive(Debug, Clone)]
pub struct DupesScanCache {
    pub result: DupScanResult,
    pub generation: u64,
    pub options: DupScanOptions,
    pub protection_revision: u64,
    pub configuration_revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupesView {
    pub job: JobView,
    pub stale: bool,
    pub generation: u64,
    pub loaded: bool,
    pub state: String,
    pub cancelled: bool,
    pub duration_ms: i64,
    pub scanned_at_ms: i64,
    pub roots: Vec<String>,
    pub min_size_bytes: u64,
    pub total_groups: usize,
    pub duplicate_file_count: u32,
    pub reclaimable_estimated_bytes: u64,
    pub total_hardlink_groups: usize,
    pub candidates_scanned: u64,
    pub unconfirmed_count: u64,
    pub bytes_hashed: u64,
    pub truncated: bool,
    pub max_groups: usize,
    pub warnings: Vec<String>,
    pub invalid_roots: Vec<String>,
    pub errors: DupErrorCounts,
    pub clone_uncertain: bool,
    pub groups: Vec<DupGroup>,
    pub hardlink_groups: Vec<DupHardlinkGroup>,
    pub offset: usize,
    pub limit: usize,
    pub query: String,
    #[serde(default)]
    pub coverage: Option<ScanCoverage>,
    #[serde(default)]
    pub counters: ScanCounters,
    #[serde(default)]
    pub scope: Option<ResolvedScope>,
    #[serde(default)]
    pub fingerprint_stats: DupFingerprintStats,
}

fn get_cache(shared: &CleanupShared) -> Result<Option<Arc<DupesCache>>, AppError> {
    let guard = shared
        .dupes
        .lock()
        .map_err(|_| AppError::internal("重复文件状态不可用"))?;
    Ok(guard.as_ref().cloned())
}

fn ensure_cache(shared: &CleanupShared) -> Result<Arc<DupesCache>, AppError> {
    let mut guard = shared
        .dupes
        .lock()
        .map_err(|_| AppError::internal("重复文件状态不可用"))?;
    if guard.is_none() {
        *guard = Some(Arc::new(DupesCache::default()));
    }
    Ok(guard.as_ref().expect("dupes cache").clone())
}

pub fn start_dupes_scan(
    manager: &Arc<CleanupManager>,
    roots: Vec<String>,
    min_size_mb: Option<u32>,
    scope_json: Option<String>,
) -> Result<JobView, AppError> {
    start_dupes_scan_inner(manager, roots, min_size_mb, scope_json, false)
}

/// Coordinator entry: candidates must come from the shared inventory
/// snapshot; never falls back to an independent filesystem traversal.
pub fn start_dupes_scan_from_inventory(
    manager: &Arc<CleanupManager>,
    min_size_mb: Option<u32>,
    scope_json: Option<String>,
) -> Result<JobView, AppError> {
    start_dupes_scan_inner(manager, Vec::new(), min_size_mb, scope_json, true)
}

fn start_dupes_scan_inner(
    manager: &Arc<CleanupManager>,
    roots: Vec<String>,
    min_size_mb: Option<u32>,
    scope_json: Option<String>,
    derived_only: bool,
) -> Result<JobView, AppError> {
    let shared = &manager.shared;
    if shared.op_running.load(Ordering::SeqCst) {
        return Err(AppError::new(
            "CLEANUP_PLAN_ALREADY_STARTED",
            "清理执行中，请等待完成后再开始扫描",
        ));
    }
    let scope = if let Some(raw) = scope_json.as_deref().filter(|s| !s.trim().is_empty()) {
        scope_api::parse_scope(raw)?
    } else {
        let cleaned: Vec<String> = roots
            .into_iter()
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty())
            .collect();
        if cleaned.is_empty() || (cleaned.len() == 1 && cleaned[0] == "/") {
            ScanScope::entire_mac()
        } else {
            ScanScope::directories(cleaned)
        }
    };
    let resolved = scope_api::resolve_for_shared(shared, &scope)?;
    if resolved.roots.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "请先选择要扫描的范围"));
    }
    let settings = shared.load_settings()?;
    let mb = min_size_mb.unwrap_or(settings.duplicate_min_size_mb);
    if mb > 102400 {
        return Err(AppError::new(
            "INVALID_INPUT",
            "重复文件最小大小必须在 0–102400 MB 之间",
        ));
    }
    let min_size_bytes = u64::from(mb) * 1024 * 1024;
    let options = DupScanOptions {
        roots: resolved.roots.clone(),
        min_size_bytes,
        max_size_bytes: None,
        max_candidates: 500_000,
        max_groups: 2000,
    };
    let generation = shared.generation();
    let protection_revision = super::unified::current_protection_revision(shared)?;
    let configuration_revision = super::unified::dupes_configuration_revision(shared)?;
    let scan_id = Uuid::new_v4().to_string();
    let cache = ensure_cache(shared)?;
    let Some(cancel) = cache.slot.try_begin(Some(scan_id.clone()), generation) else {
        return Err(AppError::new(
            "CLEANUP_SCAN_IN_PROGRESS",
            "重复文件扫描正在进行中，请稍候",
        ));
    };
    let (shared_snap, reuse_reason) =
        match scope_api::reusable_snapshot(shared, &resolved, generation, min_size_bytes) {
            Ok(Some(s)) => (Some(s), None),
            Ok(None) => (None, Some("NO_SNAPSHOT".to_string())),
            Err(reason) => (None, Some(reason.to_string())),
        };
    if derived_only && shared_snap.is_none() {
        cache.slot.finish("failed", "failed", Some("共享清单快照不可用".to_string()));
        return Err(AppError::new(
            "INVENTORY_SNAPSHOT_UNAVAILABLE",
            format!(
                "共享清单快照不可用，拒绝重新遍历磁盘：{}",
                reuse_reason.unwrap_or_else(|| "NO_SNAPSHOT".to_string())
            ),
        ));
    }
    if let Ok(mut g) = cache.scope.lock() {
        *g = Some(resolved.clone());
    }
    let manager_clone = manager.clone();
    let cache_clone = cache.clone();
    let options_clone = options.clone();
    let resolved_clone = resolved.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let shared = &manager_clone.shared;
        let policy = match scope_api::policy_with_scope(shared, &resolved_clone) {
            Ok(p) => p,
            Err(e) => {
                cache_clone.slot.finish(
                    "failed",
                    "failed",
                    Some(format!("保护规则不可用，已中止扫描：{}", e.message)),
                );
                return;
            }
        };
        let last = std::cell::Cell::new(0i64);
        let job_cache = cache_clone.clone();
        let progress = |p: DupProgress| {
            let now = chrono::Utc::now().timestamp_millis();
            if now - last.get() < 100 && !p.files_done.is_multiple_of(64) && p.phase != "done" {
                return;
            }
            last.set(now);
            job_cache.slot.update_progress(|v| {
                v.phase = p.phase.clone();
                v.scanned = p.files_done;
                v.total = p.files_total;
                v.bytes = p.bytes_hashed;
            });
        };
        let cancel_fn = || cancel.load(Ordering::SeqCst);
        // Persistent content fingerprint cache (A3.4): loaded from the
        // rebuildable index database, reused only for entries whose identity,
        // size, mtime, ctime and algorithm version still match, and written
        // back after the scan. A failure to open/save the cache only costs
        // extra reads; it never changes scan results or authorizes cleanup.
        let mut fp_db = {
            let path = super::unified::index_db_path(shared);
            match muxlayer_index::db::IndexDb::open(&path) {
                Ok(db) => match muxlayer_index::fingerprints::load(&db.conn) {
                    Ok(cache) => Some((db, cache)),
                    Err(_) => None,
                },
                Err(_) => None,
            }
        };
        let mut result = muxlayer_cleanup::access::with_consumer(
            muxlayer_cleanup::access::ScanConsumer::Duplicates,
            || {
                let cache_ref = fp_db.as_mut().map(|(_, c)| &mut *c);
                if let Some(snap) = shared_snap.as_ref() {
                    snap.with_snapshot(|s| {
                        scan_duplicates_from_snapshot_with_cache(
                            s,
                            &options_clone,
                            Some(&shared.home),
                            &policy,
                            &cancel_fn,
                            &progress,
                            cache_ref,
                        )
                    })
                } else {
                    let mut r = scan_duplicates_resolved_roots_with_cache(
                        &resolved_clone.roots,
                        min_size_bytes,
                        options_clone.max_groups,
                        Some(&shared.home),
                        &policy,
                        &cancel_fn,
                        &progress,
                        cache_ref,
                    );
                    r.counters.snapshot_reused = false;
                    r.counters.snapshot_reuse_reason = reuse_reason.clone();
                    r.counters.full_rescan_count = 1;
                    r
                }
            },
        );
        if let Some((db, ref mut cache)) = fp_db {
            if cache.dirty.is_empty() {
                cache.prune(muxlayer_index::fingerprints::MAX_FINGERPRINT_ENTRIES);
            } else if let Err(e) = muxlayer_index::fingerprints::save(&db.conn, cache) {
                eprintln!("[cleanup] duplicate fingerprint cache save failed: {e}");
            }
        }
        if let Some(cov) = result.coverage.as_mut() {
            scope_api::coverage_apply_scope(cov, &resolved_clone);
            cov.counters = result.counters.clone();
            if shared_snap.is_none() {
                cov.snapshot_id = None;
            }
        }
        result.roots = resolved_clone.roots.clone();
        let cache_result = Arc::new(DupesScanCache {
            result,
            generation,
            options: options_clone,
            protection_revision,
            configuration_revision,
        });
        let job_result = cache_result.result.clone();
        if let Ok(mut r) = cache_clone.slot.result.lock() {
            *r = Some(cache_result);
        }
        cache_clone.slot.update_progress(|v| {
            v.scanned = job_result.candidates_scanned;
            v.matched = job_result.groups.len() as u64;
            v.bytes = job_result.bytes_hashed;
            v.warnings = job_result.warnings.len() as u32;
        });
        match job_result.state.as_str() {
            "completed" => cache_clone.slot.finish("completed", "done", None),
            "cancelled" => cache_clone.slot.finish(
                "cancelled",
                "cancelled",
                Some("扫描已取消，已保留已校验的分组".to_string()),
            ),
            _ => {
                let msg = job_result
                    .invalid_roots
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "扫描失败".to_string());
                cache_clone.slot.finish("failed", "failed", Some(msg));
            }
        }
    });
    let mut job = cache.slot.view_snapshot();
    job.stale = job.generation != 0 && shared.is_stale(job.generation);
    Ok(job)
}

/// True when the cached duplicate result matches the resolved scope,
/// threshold and configuration/protection revisions (generation may differ).
pub fn cache_matches_scope(
    shared: &CleanupShared,
    resolved: &ResolvedScope,
    min_size_bytes: u64,
    protection_revision: u64,
    configuration_revision: u64,
) -> bool {
    let Ok(Some(cache)) = get_cache(shared) else {
        return false;
    };
    if cache.slot.view_snapshot().state != "completed" {
        return false;
    }
    let scope_ok = cache
        .scope
        .lock()
        .ok()
        .and_then(|s| s.as_ref().map(|s| s.fingerprint == resolved.fingerprint))
        .unwrap_or(false);
    if !scope_ok {
        return false;
    }
    cache
        .slot
        .result
        .lock()
        .ok()
        .and_then(|r| r.clone())
        .map(|r| {
            r.result.state == "completed"
                && r.options.min_size_bytes == min_size_bytes
                && r.protection_revision == protection_revision
                && r.configuration_revision == configuration_revision
        })
        .unwrap_or(false)
}

pub fn rebase_generation(shared: &CleanupShared, generation: u64) -> bool {
    let Ok(Some(cache)) = get_cache(shared) else {
        return false;
    };
    let Ok(mut guard) = cache.slot.result.lock() else {
        return false;
    };
    let Some(old) = guard.as_ref().cloned() else {
        return false;
    };
    let mut inner = (*old).clone();
    inner.generation = generation;
    *guard = Some(Arc::new(inner));
    cache.slot.update_progress(|v| {
        v.generation = generation;
        v.stale = false;
    });
    true
}

/// All duplicate groups from the last completed scan (for global registry).
pub fn all_groups(shared: &CleanupShared) -> Option<Vec<DupGroup>> {
    let cache = get_cache(shared).ok().flatten()?;
    let guard = cache.slot.result.lock().ok()?;
    let cached = guard.as_ref()?;
    if cached.result.state != "completed" || cache.slot.view_snapshot().state != "completed" {
        return None;
    }
    if cached.generation != 0 && shared.is_stale(cached.generation) {
        return None;
    }
    Some(cached.result.groups.clone())
}

pub fn dupes_status(shared: &CleanupShared) -> Result<JobView, AppError> {
    let cache = get_cache(shared)?;
    let mut job = cache
        .as_ref()
        .map(|c| c.slot.view_snapshot())
        .unwrap_or_else(JobView::idle);
    job.stale = job.generation != 0 && shared.is_stale(job.generation);
    Ok(job)
}

pub fn cancel_dupes_scan(shared: &CleanupShared) -> Result<bool, AppError> {
    let cache = get_cache(shared)?;
    Ok(cache.map(|c| c.slot.request_cancel()).unwrap_or(false))
}

pub fn dupes_view(
    shared: &CleanupShared,
    offset: usize,
    limit: usize,
    query: Option<String>,
) -> Result<DupesView, AppError> {
    let query = query.unwrap_or_default();
    let q = query.trim().to_ascii_lowercase();
    let cache = get_cache(shared)?;
    let mut job = cache
        .as_ref()
        .map(|c| c.slot.view_snapshot())
        .unwrap_or_else(JobView::idle);
    job.stale = job.generation != 0 && shared.is_stale(job.generation);
    let cached = cache
        .as_ref()
        .and_then(|c| c.slot.result.lock().ok().and_then(|r| r.clone()));
    let scope = cache
        .as_ref()
        .and_then(|c| c.scope.lock().ok().and_then(|g| g.clone()));
    let limit = limit.clamp(1, 200);
    match cached {
        Some(c) => {
            let stale = shared.is_stale(c.generation);
            let matching = c.result.groups.iter().filter(|g| {
                q.is_empty()
                    || g.copies
                        .iter()
                        .any(|cp| cp.path.to_ascii_lowercase().contains(&q))
                    || g.sha256.starts_with(&q)
            });
            let total_groups = matching.clone().count();
            let filtered: Vec<DupGroup> = if offset >= total_groups {
                Vec::new()
            } else {
                matching.skip(offset).take(limit).cloned().collect()
            };
            let hardlinks: Vec<DupHardlinkGroup> =
                c.result.hardlink_groups.iter().take(200).cloned().collect();
            Ok(DupesView {
                job,
                stale,
                generation: shared.generation(),
                loaded: true,
                state: c.result.state.clone(),
                cancelled: c.result.cancelled,
                duration_ms: c.result.duration_ms,
                scanned_at_ms: c.result.scanned_at_ms,
                roots: c.result.roots.clone(),
                min_size_bytes: c.result.min_size_bytes,
                total_groups,
                duplicate_file_count: c.result.duplicate_file_count,
                reclaimable_estimated_bytes: c.result.reclaimable_estimated_bytes,
                total_hardlink_groups: c.result.hardlink_groups.len(),
                candidates_scanned: c.result.candidates_scanned,
                unconfirmed_count: c.result.unconfirmed_count,
                bytes_hashed: c.result.bytes_hashed,
                truncated: c.result.truncated,
                max_groups: c.result.max_groups,
                warnings: c.result.warnings.clone(),
                invalid_roots: c.result.invalid_roots.clone(),
                errors: c.result.errors.clone(),
                clone_uncertain: c.result.clone_uncertain,
                groups: filtered,
                hardlink_groups: hardlinks,
                offset,
                limit,
                query,
                coverage: c.result.coverage.clone(),
                counters: c.result.counters.clone(),
                scope,
                fingerprint_stats: c.result.fingerprint_stats.clone(),
            })
        }
        None => Ok(DupesView {
            job,
            stale: false,
            generation: shared.generation(),
            loaded: false,
            state: "idle".to_string(),
            cancelled: false,
            duration_ms: 0,
            scanned_at_ms: 0,
            roots: Vec::new(),
            min_size_bytes: 4 * 1024 * 1024,
            total_groups: 0,
            duplicate_file_count: 0,
            reclaimable_estimated_bytes: 0,
            total_hardlink_groups: 0,
            candidates_scanned: 0,
            unconfirmed_count: 0,
            bytes_hashed: 0,
            truncated: false,
            max_groups: 2000,
            warnings: Vec::new(),
            invalid_roots: Vec::new(),
            errors: DupErrorCounts::default(),
            clone_uncertain: true,
            groups: Vec::new(),
            hardlink_groups: Vec::new(),
            offset,
            limit,
            query,
            coverage: None,
            counters: ScanCounters::default(),
            scope,
            fingerprint_stats: DupFingerprintStats::default(),
        }),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupRemovalRequest {
    pub group_id: String,
    pub keep_path: String,
    pub remove_paths: Vec<String>,
}

/// Build a quarantine plan for duplicate copies. Every group keeps one
/// verified copy; selecting all copies or removing the keep copy is rejected.
pub fn create_dupes_plan(
    manager: &Arc<CleanupManager>,
    removals: Vec<DupRemovalRequest>,
) -> Result<FilePlanView, AppError> {
    let shared = &manager.shared;
    if removals.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "请先选择要清理的重复副本"));
    }
    let cache = get_cache(shared)?.ok_or_else(|| AppError::new("NOT_FOUND", "请先扫描重复文件"))?;
    if cache.slot.is_running() {
        return Err(AppError::new(
            "CLEANUP_SCAN_IN_PROGRESS",
            "扫描进行中，请等待完成",
        ));
    }
    let cached = cache
        .slot
        .result
        .lock()
        .map_err(|_| AppError::internal("重复文件状态不可用"))?
        .clone()
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无重复文件扫描结果"))?;
    if shared.is_stale(cached.generation) {
        return Err(AppError::new(
            "PLAN_EXPIRED",
            "扫描结果已过期（其他模块已改动文件或保护规则变化），请重新扫描",
        ));
    }
    let mut specs: Vec<FilePlanItemSpec> = Vec::new();
    let mut seen_groups = std::collections::HashSet::new();
    let mut seen_paths = std::collections::HashSet::new();
    for req in removals {
        if !seen_groups.insert(req.group_id.clone()) {
            return Err(AppError::new("INVALID_INPUT", "同一重复组不能重复提交"));
        }
        let group = cached
            .result
            .groups
            .iter()
            .find(|g| g.id == req.group_id)
            .ok_or_else(|| AppError::new("INVALID_INPUT", "包含未知的重复文件分组，请重新扫描"))?;
        let keep_copy = group
            .copies
            .iter()
            .find(|c| c.path == req.keep_path)
            .ok_or_else(|| AppError::new("INVALID_INPUT", "保留副本不属于该分组"))?;
        if req.remove_paths.is_empty() {
            return Err(AppError::new(
                "INVALID_INPUT",
                "每个分组至少需要选择一个待清理副本",
            ));
        }
        let mut unique = std::collections::HashSet::new();
        for rp in &req.remove_paths {
            if !unique.insert(rp.clone()) {
                continue;
            }
            if rp == &req.keep_path {
                return Err(AppError::new("INVALID_INPUT", "不能清理所选的保留副本"));
            }
            if seen_paths.contains(rp) {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    "同一文件不能出现在多个分组中",
                ));
            }
            let copy = group
                .copies
                .iter()
                .find(|c| &c.path == rp)
                .ok_or_else(|| AppError::new("INVALID_INPUT", "待清理副本不属于该分组"))?;
            if !copy.selectable {
                return Err(AppError::new("PROTECTED", "待清理副本受保护，未生成计划"));
            }
            seen_paths.insert(rp.clone());
            let keep_ref = DupKeepRef {
                path: keep_copy.path.clone(),
                identity: keep_copy.identity.clone(),
                sha256: group.sha256.clone(),
                size_bytes: keep_copy.size_bytes,
            };
            specs.push(FilePlanItemSpec {
                id: format!(
                    "dup:{}:{}",
                    group.id,
                    muxlayer_cleanup::util::fnv1a_hex(&[rp])
                ),
                title: copy.name.clone(),
                path: copy.path.clone(),
                source: "duplicates".to_string(),
                rule_id: "duplicate.file.v1".to_string(),
                category: "duplicates".to_string(),
                risk: "high".to_string(),
                tier: "E".to_string(),
                reason: "cleanup.duplicates.why.copy".to_string(),
                evidence: "full_sha256_content_match".to_string(),
                mode: "quarantine".to_string(),
                allow_system_paths: false,
                app_bundle_id: None,
                app_path: None,
                app_must_be_stopped: false,
                group_id: Some(group.id.clone()),
                group_keep: Some(keep_ref),
                sha256: Some(group.sha256.clone()),
                copy_identity: Some(copy.identity.clone()),
                scan_identity: Some(ScanIdentity {
                    dev: copy.identity.dev,
                    ino: copy.identity.ino,
                    ino_hi: copy.identity.ino_hi,
                    size: copy.identity.size,
                    blocks: copy.identity.blocks,
                    mtime_ms: copy.identity.mtime_ns.div_euclid(1_000_000),
                    regular: copy.identity.regular,
                }),
                entry: None,
                dev_candidate: None,
            });
        }
    }
    let notes = vec![
        "每个重复组都会保留一份经重新校验的副本；若保留副本在执行前被修改、移动或删除，整组会停止处理".to_string(),
        "副本将移入隔离区（可恢复，不立即释放空间）；APFS 克隆/快照可能使实际释放空间小于估算".to_string(),
        "硬链接不是重复副本，不会进入清理计划".to_string(),
    ];
    create_file_plan(shared, "duplicates", "重复文件副本移入隔离区", specs, notes)
}
