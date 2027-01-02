//! R7 desktop adapter: large-file scan job, scope resolution, shared
//! snapshot reuse, paged query view and quarantine plan.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::AppError;

use muxlayer_cleanup::large::{
    large_size_presets, large_type_keys, query_large_files, scan_large_from_snapshot,
    scan_large_resolved_roots, LargeErrorCounts, LargeProgress, LargeQuery, LargeQueryResult,
    LargeScanOptions, LargeScanResult,
};
use muxlayer_cleanup::scope::{ResolvedScope, ScanScope};
use muxlayer_cleanup::types::ScanIdentity;
use muxlayer_cleanup::snapshot::{ScanCounters, ScanCoverage};

use super::fileplans::{create_file_plan, FilePlanItemSpec, FilePlanView};
use super::manager::CleanupManager;
use super::scope_api;
use super::shared::{CleanupShared, JobSlot, JobView};

#[derive(Default)]
pub struct LargeCache {
    pub slot: JobSlot<Arc<LargeScanCache>>,
    pub scope: std::sync::Mutex<Option<ResolvedScope>>,
}

#[derive(Debug, Clone)]
pub struct LargeScanCache {
    pub result: LargeScanResult,
    pub generation: u64,
    pub options: LargeScanOptions,
    pub protection_revision: u64,
    pub configuration_revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeView {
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
    pub scanned_files: u64,
    pub total_found: u32,
    pub truncated: bool,
    pub warnings: Vec<String>,
    pub invalid_roots: Vec<String>,
    pub errors: LargeErrorCounts,
    pub query: LargeQueryResult,
    pub type_keys: Vec<String>,
    pub size_presets: Vec<u64>,
    pub max_candidates: usize,
    #[serde(default)]
    pub coverage: Option<ScanCoverage>,
    #[serde(default)]
    pub counters: ScanCounters,
    #[serde(default)]
    pub scope: Option<ResolvedScope>,
}

fn get_cache(shared: &CleanupShared) -> Result<Option<Arc<LargeCache>>, AppError> {
    let guard = shared
        .large
        .lock()
        .map_err(|_| AppError::internal("大文件状态不可用"))?;
    Ok(guard.as_ref().cloned())
}

fn ensure_cache(shared: &CleanupShared) -> Result<Arc<LargeCache>, AppError> {
    let mut guard = shared
        .large
        .lock()
        .map_err(|_| AppError::internal("大文件状态不可用"))?;
    if guard.is_none() {
        *guard = Some(Arc::new(LargeCache::default()));
    }
    Ok(guard.as_ref().expect("large cache").clone())
}

pub fn start_large_scan(
    manager: &Arc<CleanupManager>,
    roots: Vec<String>,
    min_size_mb: Option<u32>,
    scope_json: Option<String>,
) -> Result<JobView, AppError> {
    start_large_scan_inner(manager, roots, min_size_mb, scope_json, false)
}

/// Coordinator entry: results must be derived from the shared inventory
/// snapshot. Never falls back to an independent filesystem traversal.
pub fn start_large_scan_from_inventory(
    manager: &Arc<CleanupManager>,
    min_size_mb: Option<u32>,
    scope_json: Option<String>,
) -> Result<JobView, AppError> {
    start_large_scan_inner(manager, Vec::new(), min_size_mb, scope_json, true)
}

fn start_large_scan_inner(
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
    let mb = min_size_mb.unwrap_or(settings.large_file_threshold_mb);
    if !(1..=102400).contains(&mb) {
        return Err(AppError::new(
            "INVALID_INPUT",
            "大文件阈值必须在 1–102400 MB 之间",
        ));
    }
    let min_size_bytes = u64::from(mb) * 1024 * 1024;
    let options = LargeScanOptions {
        roots: resolved.roots.clone(),
        min_size_bytes,
        max_size_bytes: None,
        limit: 2000,
        include_protected: true,
    };
    let generation = shared.generation();
    let protection_revision = super::unified::current_protection_revision(shared)?;
    let configuration_revision = super::unified::large_configuration_revision(shared)?;
    let scan_id = Uuid::new_v4().to_string();
    let cache = ensure_cache(shared)?;
    let Some(cancel) = cache.slot.try_begin(Some(scan_id.clone()), generation) else {
        return Err(AppError::new(
            "CLEANUP_SCAN_IN_PROGRESS",
            "大文件扫描正在进行中，请稍候",
        ));
    };
    // Reuse the shared disk snapshot when scope, exclusions, generation,
    // coverage floor, volumes and permissions still match.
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
        let progress = |p: LargeProgress| {
            let now = chrono::Utc::now().timestamp_millis();
            if now - last.get() < 100 && !p.scanned_files.is_multiple_of(256) {
                return;
            }
            last.set(now);
            job_cache.slot.update_progress(|v| {
                v.phase = "scanning".to_string();
                v.scanned = p.scanned_files;
                v.matched = p.matched;
            });
        };
        let cancel_fn = || cancel.load(Ordering::SeqCst);
        let mut result = if let Some(snap) = shared_snap.as_ref() {
            snap.with_snapshot(|s| {
                scan_large_from_snapshot(
                    s,
                    &options_clone,
                    Some(&shared.home),
                    &policy,
                    &cancel_fn,
                    &progress,
                )
            })
        } else {
            let mut r = scan_large_resolved_roots(
                &resolved_clone.roots,
                min_size_bytes,
                Some(&shared.home),
                &policy,
                &cancel_fn,
                &progress,
            );
            r.counters.snapshot_reused = false;
            r.counters.snapshot_reuse_reason = reuse_reason.clone();
            r.counters.full_rescan_count = 1;
            r
        };
        if let Some(cov) = result.coverage.as_mut() {
            scope_api::coverage_apply_scope(cov, &resolved_clone);
            cov.counters = result.counters.clone();
            if shared_snap.is_none() {
                cov.snapshot_id = None;
            }
        }
        result.roots = resolved_clone.roots.clone();
        let cache_result = Arc::new(LargeScanCache {
            result,
            generation,
            options: options_clone,
            protection_revision,
            configuration_revision,
        });
        let snapshot_for_job = cache_result.result.clone();
        if let Ok(mut r) = cache_clone.slot.result.lock() {
            *r = Some(cache_result);
        }
        cache_clone.slot.update_progress(|v| {
            v.scanned = snapshot_for_job.scanned_files;
            v.matched = snapshot_for_job.files.len() as u64;
            v.bytes = snapshot_for_job.files.iter().map(|f| f.size_bytes).sum();
            v.warnings = snapshot_for_job.warnings.len() as u32;
        });
        match snapshot_for_job.state.as_str() {
            "completed" => cache_clone.slot.finish("completed", "done", None),
            "cancelled" => cache_clone.slot.finish(
                "cancelled",
                "cancelled",
                Some("扫描已取消，已保留部分结果".to_string()),
            ),
            _ => {
                let msg = snapshot_for_job
                    .invalid_roots
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "扫描失败".to_string());
                cache_clone.slot.finish("failed", "failed", Some(msg));
            }
        }
    });
    large_job(shared)
}

/// True when the cached large-file result was produced for the same resolved
/// scope, threshold and configuration/protection revisions. Does not require
/// the shared generation to match (the coordinator may have advanced it for an
/// unrelated file change).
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

/// Mark an unaffected cached result as valid for a newer business
/// generation without rescanning.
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

fn large_job(shared: &CleanupShared) -> Result<JobView, AppError> {
    let cache = get_cache(shared)?;
    let mut job = cache
        .as_ref()
        .map(|c| c.slot.view_snapshot())
        .unwrap_or_else(JobView::idle);
    job.stale = job.generation != 0 && shared.is_stale(job.generation);
    Ok(job)
}

/// All large-file results from the last completed scan (for global registry).
pub fn all_files(shared: &CleanupShared) -> Option<Vec<muxlayer_cleanup::large::LargeFile>> {
    let cache = get_cache(shared).ok().flatten()?;
    let guard = cache.slot.result.lock().ok()?;
    let cached = guard.as_ref()?;
    if cached.result.state != "completed" || cache.slot.view_snapshot().state != "completed" {
        return None;
    }
    if cached.generation != 0 && shared.is_stale(cached.generation) {
        return None;
    }
    Some(cached.result.files.clone())
}

pub fn large_status(shared: &CleanupShared) -> Result<JobView, AppError> {
    large_job(shared)
}

pub fn cancel_large_scan(shared: &CleanupShared) -> Result<bool, AppError> {
    let cache = get_cache(shared)?;
    Ok(cache.map(|c| c.slot.request_cancel()).unwrap_or(false))
}

pub fn large_view(
    shared: &CleanupShared,
    query_json: Option<String>,
) -> Result<LargeView, AppError> {
    let query: LargeQuery = match query_json.as_deref() {
        Some(raw) if !raw.trim().is_empty() => serde_json::from_str(raw)
            .map_err(|_| AppError::new("INVALID_INPUT", "大文件筛选参数无效"))?,
        _ => LargeQuery::default(),
    };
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
    let type_keys = large_type_keys().iter().map(|s| s.to_string()).collect();
    let size_presets = large_size_presets().to_vec();
    match cached {
        Some(c) => {
            let stale = shared.is_stale(c.generation);
            let qres = query_large_files(&c.result, &query);
            Ok(LargeView {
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
                scanned_files: c.result.scanned_files,
                total_found: c.result.total_found,
                truncated: c.result.truncated,
                warnings: c.result.warnings.clone(),
                invalid_roots: c.result.invalid_roots.clone(),
                errors: c.result.errors.clone(),
                query: qres,
                type_keys,
                size_presets,
                max_candidates: muxlayer_cleanup::large::MAX_LARGE_CANDIDATES,
                coverage: c.result.coverage.clone(),
                counters: c.result.counters.clone(),
                scope,
            })
        }
        None => Ok(LargeView {
            job,
            stale: false,
            generation: shared.generation(),
            loaded: false,
            state: "idle".to_string(),
            cancelled: false,
            duration_ms: 0,
            scanned_at_ms: 0,
            roots: Vec::new(),
            min_size_bytes: 100 * 1024 * 1024,
            scanned_files: 0,
            total_found: 0,
            truncated: false,
            warnings: Vec::new(),
            invalid_roots: Vec::new(),
            errors: LargeErrorCounts::default(),
            query: LargeQueryResult {
                items: Vec::new(),
                total: 0,
                offset: 0,
                limit: 200,
                sort: "size_desc".to_string(),
                selectable_total_bytes: 0,
                all_total_bytes: 0,
            },
            type_keys,
            size_presets,
            max_candidates: muxlayer_cleanup::large::MAX_LARGE_CANDIDATES,
            coverage: None,
            counters: ScanCounters::default(),
            scope,
        }),
    }
}

/// Build a quarantine plan for explicitly selected large files. Large files
/// are never auto-selected; protected items are rejected server-side.
pub fn create_large_plan(
    manager: &Arc<CleanupManager>,
    item_ids: Vec<String>,
) -> Result<FilePlanView, AppError> {
    let shared = &manager.shared;
    if item_ids.is_empty() {
        return Err(AppError::new(
            "INVALID_INPUT",
            "请先选择要移入隔离区的大文件",
        ));
    }
    let cache = get_cache(shared)?.ok_or_else(|| AppError::new("NOT_FOUND", "请先扫描大文件"))?;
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
        .map_err(|_| AppError::internal("大文件状态不可用"))?
        .clone()
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无大文件扫描结果"))?;
    if shared.is_stale(cached.generation) {
        return Err(AppError::new(
            "PLAN_EXPIRED",
            "扫描结果已过期（其他模块已改动文件或保护规则变化），请重新扫描",
        ));
    }
    let mut specs: Vec<FilePlanItemSpec> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in &item_ids {
        if !seen.insert(id.clone()) {
            continue;
        }
        let f = cached
            .result
            .files
            .iter()
            .find(|f| &f.id == id)
            .ok_or_else(|| AppError::new("INVALID_INPUT", "包含未知的大文件项，请重新扫描"))?;
        if f.protected || !f.selectable {
            return Err(AppError::new(
                "PROTECTED",
                format!("所选文件受保护，不可移入隔离区：{}", f.name),
            ));
        }
        specs.push(FilePlanItemSpec {
            id: f.id.clone(),
            title: f.name.clone(),
            path: f.path.clone(),
            source: "large_files".to_string(),
            rule_id: "large.file.v1".to_string(),
            category: f.file_type.clone(),
            risk: "high".to_string(),
            tier: "E".to_string(),
            reason: "cleanup.large.why.selected".to_string(),
            evidence: "large_file_user_selection".to_string(),
            mode: "quarantine".to_string(),
            allow_system_paths: false,
            app_bundle_id: None,
            app_path: None,
            app_must_be_stopped: false,
            group_id: None,
            group_keep: None,
            sha256: None,
            copy_identity: None,
            scan_identity: Some(ScanIdentity {
                dev: f.dev,
                ino: f.ino,
                ino_hi: f.ino_hi,
                size: f.logical_bytes,
                blocks: f.blocks,
                mtime_ms: f.mtime_ms,
                regular: true,
            }),
            entry: None,
            dev_candidate: None,
        });
    }
    let notes = vec![
        "大文件不等于垃圾文件：仅处理你明确选择的文件，均移入隔离区（可恢复，不立即释放空间）"
            .to_string(),
        "移入前会重新校验文件身份；扫描后已变化的文件会被跳过".to_string(),
    ];
    create_file_plan(shared, "large_files", "大文件移入隔离区", specs, notes)
}

/// Add an exclusion/protection path for a large file (user-initiated).
pub fn add_path_protection(
    manager: &Arc<CleanupManager>,
    path: &str,
    note: &str,
) -> Result<muxlayer_cleanup::types::ProtectionRule, AppError> {
    if !scope_api::is_test_build() && scope_api::is_test_lab_path(path) {
        return Err(AppError::new(
            "INVALID_INPUT",
            "不能添加测试临时目录作为保护规则",
        ));
    }
    let norm = muxlayer_cleanup::fs_safety::normalize_absolute(std::path::Path::new(path))
        .map_err(|m| AppError::new("INVALID_INPUT", m))?;
    manager.protections_add("path", &norm.to_string_lossy(), Some(note))
}
