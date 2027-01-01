//! R7 — unified scan scope IPC: volume discovery, scope resolution/persistence,
//! shared snapshot status and incremental refresh. All validation is
//! backend-authoritative; the frontend never passes raw roots as authorization.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, TryLockError};

use serde::{Deserialize, Serialize};

use crate::errors::AppError;

use muxlayer_cleanup::scope::{
    discover_volumes, resolve_scope, ResolvedScope, ScanScope, ScanScopeKind, VolumeView,
};
use muxlayer_cleanup::snapshot::{
    apply_incremental_refresh, plan_incremental_refresh, validate_snapshot,
    IncrementalRefreshStats, ScanCounters, ScanCoverage, ScanSnapshotMeta,
};

use super::manager::CleanupManager;
use super::shared::{CleanupShared, SharedScanSnapshot};
use super::store::CleanupSettings;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeInfoView {
    pub scope: ScanScope,
    pub resolved: ResolvedScope,
    /// True when a saved scope was unusable (deleted dirs/volumes) and the
    /// backend fell back to Entire Mac.
    pub fallback_used: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotStatusView {
    pub loaded: bool,
    pub meta: Option<ScanSnapshotMeta>,
    pub valid: bool,
    pub invalid_reason: Option<String>,
    pub counters: Option<ScanCounters>,
    pub resolved: Option<ResolvedScope>,
    pub record_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncrementalRefreshResult {
    pub stats: IncrementalRefreshStats,
    pub meta: ScanSnapshotMeta,
}

pub fn kind_key(kind: ScanScopeKind) -> &'static str {
    match kind {
        ScanScopeKind::EntireMac => "entireMac",
        ScanScopeKind::Home => "home",
        ScanScopeKind::Volumes => "volumes",
        ScanScopeKind::Directories => "directories",
    }
}

/// True when this binary was built for isolated acceptance (data dir id set).
pub fn is_test_build() -> bool {
    option_env!("MUXLAYER_DATA_DIR_ID")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
}

/// Historical / temporary acceptance lab prefixes that must never survive into
/// a production user profile.
pub fn is_test_lab_path(value: &str) -> bool {
    let v = value.trim();
    v.starts_with("/private/tmp/muxlayer-cleanup-")
        || v.starts_with("/tmp/muxlayer-cleanup-")
        || v.starts_with("/tmp/r3-")
        || v.starts_with("/private/tmp/r3-")
}

fn valid_existing_dir(value: &str) -> bool {
    let p = std::path::Path::new(value);
    p.is_absolute() && p != std::path::Path::new("/") && !is_test_lab_path(value) && p.is_dir()
}

/// Production-only migration: drop known test-lab / nonexistent entries from
/// settings in memory. Valid user entries are preserved; isolated test builds
/// keep their lab paths untouched.
pub fn sanitize_settings(settings: &mut CleanupSettings) {
    sanitize_settings_for(settings, is_test_build());
}

fn sanitize_settings_for(settings: &mut CleanupSettings, test_build: bool) {
    if test_build {
        return;
    }
    settings.dev_roots.retain(|r| valid_existing_dir(r));
    settings.app_extra_dirs.retain(|r| valid_existing_dir(r));
    if settings.scan_scope_json.len() > 100_000 {
        settings.scan_scope_json.clear();
    } else if !settings.scan_scope_json.trim().is_empty() {
        // Only strip known test-lab contamination; missing/unmounted user
        // directories must reach resolve_scope so it reports not_found /
        // fallback_used instead of silently widening to Entire Mac.
        match serde_json::from_str::<muxlayer_cleanup::scope::ScanScope>(&settings.scan_scope_json)
        {
            Ok(mut sc) => {
                let before_dirs = sc.directories.len();
                sc.directories.retain(|d| !is_test_lab_path(d));
                let before_exclusions = sc.exclusions.len();
                sc.exclusions.retain(|e| !is_test_lab_path(e));
                if sc.directories.len() != before_dirs || sc.exclusions.len() != before_exclusions {
                    if let Ok(serialized) = serde_json::to_string(&sc) {
                        settings.scan_scope_json = serialized;
                    } else {
                        settings.scan_scope_json.clear();
                    }
                }
            }
            Err(_) => settings.scan_scope_json.clear(),
        }
    }
}

/// Production-only migration for user path/exclude protection rules that
/// reference a deleted test lab. Other kinds (pattern/app) are untouched.
pub fn sanitize_rules(
    rules: Vec<muxlayer_cleanup::types::ProtectionRule>,
) -> Vec<muxlayer_cleanup::types::ProtectionRule> {
    sanitize_rules_for(rules, is_test_build())
}

fn sanitize_rules_for(
    rules: Vec<muxlayer_cleanup::types::ProtectionRule>,
    test_build: bool,
) -> Vec<muxlayer_cleanup::types::ProtectionRule> {
    if test_build {
        return rules;
    }
    rules
        .into_iter()
        .filter(|r| {
            if matches!(r.kind.as_str(), "path" | "exclude") {
                !is_test_lab_path(&r.value)
            } else {
                true
            }
        })
        .collect()
}

pub fn parse_scope(scope_json: &str) -> Result<ScanScope, AppError> {
    let raw = scope_json.trim();
    if raw.is_empty() {
        return Ok(ScanScope::entire_mac());
    }
    serde_json::from_str::<ScanScope>(raw)
        .map_err(|_| AppError::new("INVALID_INPUT", "扫描范围参数无效"))
}

pub fn request_scope(
    scope_json: Option<&str>,
    legacy_root: Option<&str>,
) -> Result<ScanScope, AppError> {
    if let Some(raw) = scope_json {
        if !raw.trim().is_empty() {
            return parse_scope(raw);
        }
    }
    if let Some(root) = legacy_root {
        let r = root.trim();
        if !r.is_empty() {
            if r == "/" {
                return Ok(ScanScope::entire_mac());
            }
            return Ok(ScanScope::directories(vec![r.to_string()]));
        }
    }
    Ok(ScanScope::entire_mac())
}

/// Protection policy augmented with the resolved scope exclusions so direct
/// large/duplicate scans honor the same exclusion set as the disk snapshot.
pub fn policy_with_scope(
    shared: &CleanupShared,
    resolved: &ResolvedScope,
) -> Result<muxlayer_cleanup::protection::ProtectionPolicy, AppError> {
    let mut rules = shared.load_rules()?;
    for (i, ex) in resolved.exclusions.iter().enumerate() {
        rules.push(muxlayer_cleanup::types::ProtectionRule {
            id: format!("scope-exclude:{i}"),
            kind: "exclude".to_string(),
            value: ex.clone(),
            note: Some("扫描范围排除".to_string()),
        });
    }
    Ok(muxlayer_cleanup::protection::ProtectionPolicy::new(
        &rules,
        &shared.extra_protected,
    ))
}

pub fn resolve_for_shared(
    shared: &CleanupShared,
    scope: &ScanScope,
) -> Result<ResolvedScope, AppError> {
    let rules = shared.load_rules()?;
    let policy =
        muxlayer_cleanup::protection::ProtectionPolicy::new(&rules, &shared.extra_protected);
    resolve_scope(scope, &shared.home, &policy.excluded_paths())
        .map_err(|e| AppError::new(e.code, e.message))
}

fn normalize_scope(scope: ScanScope, resolved: &ResolvedScope, fallback: bool) -> ScopeInfoView {
    let clean_scope = match scope.kind {
        ScanScopeKind::Directories => ScanScope {
            kind: ScanScopeKind::Directories,
            volumes: Vec::new(),
            directories: resolved.roots_display.clone(),
            exclusions: scope.exclusions.clone(),
        },
        ScanScopeKind::Volumes => ScanScope {
            kind: ScanScopeKind::Volumes,
            volumes: resolved.volume_ids.clone(),
            directories: Vec::new(),
            exclusions: scope.exclusions.clone(),
        },
        _ => ScanScope {
            kind: scope.kind,
            volumes: Vec::new(),
            directories: Vec::new(),
            exclusions: scope.exclusions.clone(),
        },
    };
    ScopeInfoView {
        scope: clean_scope,
        resolved: resolved.clone(),
        fallback_used: fallback,
    }
}

/// Load the saved scope, validate it and fall back to Entire Mac when saved
/// custom directories/volumes no longer exist. Valid user configuration is
/// preserved (only invalid entries are dropped from the returned scope).
pub fn scope_get(shared: &CleanupShared) -> Result<ScopeInfoView, AppError> {
    let settings = shared.load_settings()?;
    let scope = if settings.scan_scope_json.trim().is_empty() {
        ScanScope::entire_mac()
    } else {
        match parse_scope(&settings.scan_scope_json) {
            Ok(s) => s,
            Err(_) => ScanScope::entire_mac(),
        }
    };
    match resolve_for_shared(shared, &scope) {
        Ok(resolved) => Ok(normalize_scope(scope, &resolved, false)),
        Err(_) => {
            let fallback = ScanScope::entire_mac();
            let resolved = resolve_for_shared(shared, &fallback)?;
            Ok(normalize_scope(fallback, &resolved, true))
        }
    }
}

pub fn scope_set(
    manager: &Arc<CleanupManager>,
    scope_json: &str,
) -> Result<ScopeInfoView, AppError> {
    let shared = &manager.shared;
    if shared.scope_refresh.is_running() {
        return Err(AppError::new(
            "REFRESH_IN_PROGRESS",
            "扫描快照刷新正在进行中，请稍候",
        ));
    }
    if shared.op_running.load(Ordering::SeqCst) {
        return Err(AppError::new(
            "CLEANUP_PLAN_ALREADY_STARTED",
            "清理执行中，请等待完成后再修改扫描范围",
        ));
    }
    if let Ok(guard) = shared.disk.lock() {
        if let Some(cache) = guard.as_ref() {
            if cache.slot.is_running() || cache.refreshing.load(Ordering::SeqCst) {
                return Err(AppError::new(
                    "CLEANUP_SCAN_IN_PROGRESS",
                    "扫描进行中，请等待完成或取消后再修改扫描范围",
                ));
            }
        }
    }
    let scope = parse_scope(scope_json)?;
    let resolved = resolve_for_shared(shared, &scope)?;
    let view = normalize_scope(scope, &resolved, false);
    let serialized = serde_json::to_string(&view.scope)
        .map_err(|e| AppError::internal(format!("序列化失败：{e}")))?;
    let mut settings = shared.load_settings()?;
    if settings.scan_scope_json != serialized {
        let old_fp = shared
            .scan_snapshot
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|s| s.resolved.fingerprint.clone()));
        settings.scan_scope_json = serialized;
        shared.with_conn(|c| super::store::save_settings(c, &settings))?;
        {
            let publication = shared.publication_guard();
            shared.clear_scan_snapshot();
            if old_fp.as_deref() != Some(resolved.fingerprint.as_str()) {
                shared.bump_generation_locked();
            }
            drop(publication);
        }
        manager.mark_dev_stale();
    }
    Ok(view)
}

pub fn scope_resolve(shared: &CleanupShared, scope_json: &str) -> Result<ResolvedScope, AppError> {
    let scope = parse_scope(scope_json)?;
    resolve_for_shared(shared, &scope)
}

pub fn volumes() -> Vec<VolumeView> {
    discover_volumes()
}

pub fn snapshot_status(shared: &CleanupShared) -> SnapshotStatusView {
    let current = shared.scan_snapshot.lock().ok().and_then(|g| g.clone());
    let Some(cur) = current else {
        return SnapshotStatusView {
            loaded: false,
            meta: None,
            valid: false,
            invalid_reason: Some("no_snapshot".to_string()),
            counters: None,
            resolved: None,
            record_count: 0,
        };
    };
    let gen = shared.generation();
    let Ok(guard) = cur.snapshot.read() else {
        return SnapshotStatusView {
            loaded: true,
            meta: None,
            valid: false,
            invalid_reason: Some("snapshot_unavailable".to_string()),
            counters: None,
            resolved: Some(cur.resolved.clone()),
            record_count: 0,
        };
    };
    let invalid = validate_snapshot(
        &guard,
        &cur.resolved.fingerprint,
        &cur.resolved.roots,
        &cur.resolved.volume_ids,
        gen,
    )
    .err()
    .map(|s| s.to_string());
    let meta = guard.meta.clone();
    let counters = guard.coverage_from_meta().counters;
    let record_count = guard.live_file_count() as u64;
    drop(guard);
    let (valid, invalid_reason) = if cur.generation != gen && invalid.is_none() {
        (false, Some("GENERATION_STALE".to_string()))
    } else {
        (invalid.is_none(), invalid)
    };
    SnapshotStatusView {
        loaded: true,
        meta: Some(meta),
        valid,
        invalid_reason,
        counters: Some(counters),
        resolved: Some(cur.resolved.clone()),
        record_count,
    }
}

pub fn incremental_refresh_scope(
    manager: &Arc<CleanupManager>,
) -> Result<IncrementalRefreshResult, AppError> {
    // Production refresh uses the shared persistent index + derivation path
    // (same as the unified coordinator); the legacy direct-snapshot walker
    // remains only as `incremental_refresh_shared` for historical tests.
    let shared = &manager.shared;
    let gen = shared.generation();
    let cancel = shared
        .scope_refresh
        .try_begin(Some(uuid::Uuid::new_v4().to_string()), gen)
        .ok_or_else(|| AppError::new("REFRESH_IN_PROGRESS", "扫描快照刷新正在进行中，请稍候"))?;
    let cancel_fn = || cancel.load(Ordering::SeqCst);
    let res = super::unified::prepare_shared_inventory_cancellable(
        manager,
        None,
        None,
        None,
        Some(&cancel_fn),
    );
    match res {
        Ok(_) => {
            shared.scope_refresh.finish("completed", "done", None);
            let meta = shared
                .scan_snapshot
                .lock()
                .ok()
                .and_then(|g| g.as_ref().cloned())
                .and_then(|s| s.snapshot.read().ok().map(|snap| snap.meta.clone()))
                .ok_or_else(|| AppError::new("NOT_FOUND", "尚无可用扫描快照"))?;
            let stats = IncrementalRefreshStats {
                dirs_enumerated: 0,
                files_checked: meta.files_total,
                added_files: 0,
                removed_files: 0,
                updated_files: 0,
                added_dirs: 0,
                removed_dirs: 0,
                duration_ms: meta.duration_ms,
                version: meta.version,
            };
            Ok(IncrementalRefreshResult { stats, meta })
        }
        Err(e) => {
            if cancel.load(Ordering::SeqCst) || e.code == "INVENTORY_VERSION_CHANGED" {
                shared.scope_refresh.finish("cancelled", "cancelled", Some(e.message.clone()));
                Err(AppError::new("REFRESH_CANCELLED", "刷新已取消，已保留原有快照"))
            } else {
                shared
                    .scope_refresh
                    .finish("failed", "failed", Some(e.message.clone()));
                Err(e)
            }
        }
    }
}

/// Shared-state entry point (also used directly by integration tests).
pub fn incremental_refresh_shared(
    shared: &Arc<CleanupShared>,
) -> Result<IncrementalRefreshResult, AppError> {
    let cancel = shared
        .scope_refresh
        .try_begin(Some(uuid::Uuid::new_v4().to_string()), shared.generation())
        .ok_or_else(|| AppError::new("REFRESH_IN_PROGRESS", "扫描快照刷新正在进行中，请稍候"))?;
    let res = incremental_refresh_scope_inner(shared, &cancel);
    match &res {
        Ok(_) => shared.scope_refresh.finish("completed", "done", None),
        Err(e) if e.code == "REFRESH_CANCELLED" => shared.scope_refresh.finish(
            "cancelled",
            "cancelled",
            Some(e.message.clone()),
        ),
        Err(e) => shared
            .scope_refresh
            .finish("failed", "failed", Some(e.message.clone())),
    }
    res
}

fn incremental_refresh_scope_inner(
    shared: &Arc<CleanupShared>,
    cancel: &Arc<AtomicBool>,
) -> Result<IncrementalRefreshResult, AppError> {
    let cur = shared
        .scan_snapshot
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无可用扫描快照，请先完成一次磁盘分析"))?;
    if shared.is_stale(cur.generation) {
        return Err(AppError::new("PLAN_EXPIRED", "扫描快照已过期，请重新扫描"));
    }
    let exclusions: Vec<PathBuf> = cur.resolved.exclusions.iter().map(PathBuf::from).collect();
    // Read-only planning pass: holds only a shared read lock, does not clone
    // the snapshot and cancels without touching the previous snapshot.
    let plan = {
        let guard = cur
            .snapshot
            .read()
            .map_err(|_| AppError::internal("扫描快照状态不可用"))?;
        if guard.meta.state != "completed" {
            return Err(AppError::new(
                "REFRESH_FAILED",
                "SNAPSHOT_PARTIAL: 快照不完整，无法增量刷新",
            ));
        }
        plan_incremental_refresh(&guard, &exclusions, Some(shared.home.as_path()), &|| {
            cancel.load(Ordering::SeqCst)
        })
        .map_err(|e| match e {
            "cancelled" => AppError::new("REFRESH_CANCELLED", "刷新已取消，已保留原有快照"),
            "permission_partial" => AppError::new(
                "REFRESH_FAILED",
                "部分目录无权限访问，刷新已中止并保留原有快照",
            ),
            "io_error_partial" => AppError::new(
                "REFRESH_FAILED",
                "部分目录读取失败，刷新已中止并保留原有快照",
            ),
            "special_path" => AppError::new(
                "REFRESH_FAILED",
                "发现无法可靠表示的路径，刷新已中止并保留原有快照",
            ),
            "ROOT_UNAVAILABLE" | "ROOT_CHANGED" => AppError::new(
                "REFRESH_FAILED",
                "扫描根目录不可用或已变化，请重新扫描",
            ),
            "SNAPSHOT_PARTIAL" => AppError::new(
                "REFRESH_FAILED",
                "快照不完整，无法增量刷新，请重新扫描",
            ),
            "SNAPSHOT_RECORD_LIMIT" => AppError::new(
                "REFRESH_FAILED",
                "刷新后记录数将超过快照存储上限，请重新扫描",
            ),
            other => AppError::new("REFRESH_FAILED", other),
        })?
    };
    let cancelled_err = || AppError::new("REFRESH_CANCELLED", "刷新已取消，已保留原有快照");
    let still_current = || {
        shared
            .scan_snapshot
            .lock()
            .ok()
            .map(|g| g.as_ref().is_some_and(|s| Arc::ptr_eq(s, &cur)))
            .unwrap_or(false)
    };
    // Wait for the snapshot write lock WITHOUT holding the scan_snapshot
    // mutex (readers such as large/dupes hashing may hold a read guard for a
    // long time). The wait is cancellable and aborts early if the snapshot
    // was superseded by a scope change or a new full scan.
    let mut guard = loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(cancelled_err());
        }
        if !still_current() {
            return Err(AppError::new("PLAN_EXPIRED", "扫描快照已变化，请重新扫描"));
        }
        match cur.snapshot.try_write() {
            Ok(g) => break g,
            Err(TryLockError::Poisoned(_)) => {
                return Err(AppError::internal("扫描快照状态不可用"))
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(5)),
        }
    };
    // CAS against the exact snapshot we planned from: a concurrent scope
    // change/full scan must not be overwritten by stale results. Lock order is
    // publication -> scan_snapshot, matching the unified publisher (R9-094).
    let publication = shared.publication_guard();
    let mut g = shared
        .scan_snapshot
        .lock()
        .map_err(|_| AppError::internal("扫描快照状态不可用"))?;
    let Some(existing) = g.as_ref() else {
        drop(guard);
        return Err(AppError::new("PLAN_EXPIRED", "扫描快照已变化，请重新扫描"));
    };
    if !Arc::ptr_eq(existing, &cur) {
        drop(guard);
        return Err(AppError::new("PLAN_EXPIRED", "扫描快照已变化，请重新扫描"));
    }
    if cancel.load(Ordering::SeqCst) {
        drop(guard);
        return Err(cancelled_err());
    }
    if cur.generation != shared.generation() || shared.op_running.load(Ordering::SeqCst) {
        // A cleanup/restore/rule change (generation bump) or an active file
        // operation happened while we were planning; never commit stale data.
        drop(guard);
        drop(g);
        return Err(AppError::new("PLAN_EXPIRED", "扫描快照已过期，请重新扫描"));
    }
    let new_generation = shared.bump_generation_locked();
    let stats = apply_incremental_refresh(&mut guard, plan);
    guard.meta.generation = new_generation;
    let meta = guard.meta.clone();
    drop(guard);
    *g = Some(Arc::new(SharedScanSnapshot {
        snapshot: cur.snapshot.clone(),
        resolved: cur.resolved.clone(),
        generation: new_generation,
        inventory_version: None,
    }));
    drop(g);
    drop(publication);
    // Keep the disk page's coverage snapshot-in-sync with the refreshed
    // shared snapshot (recorded-file aggregates and baseline-total basis).
    // The navigation tree and baseline traversal totals stay unchanged.
    if let Ok(disk_guard) = shared.disk.lock() {
        if let Some(cache) = disk_guard.as_ref() {
            if let Ok(slot) = cache.slot.result.lock() {
                if let Some(arc) = slot.as_ref() {
                    if let Ok(mut d) = arc.write() {
                        if sync_refreshed_coverage(&mut d.coverage, &meta) {
                            d.refreshed_at_ms = meta.refreshed_at_ms;
                        }
                    }
                }
            }
        }
    }
    Ok(IncrementalRefreshResult { stats, meta })
}

/// Overlay the refreshed recorded-file aggregates and baseline-total basis
/// onto a disk coverage snapshot when both describe the same scope. Tree
/// truncation counters and baseline traversal totals are intentionally kept.
pub fn sync_refreshed_coverage(cov: &mut ScanCoverage, meta: &ScanSnapshotMeta) -> bool {
    if cov.scope_fingerprint != meta.scope_fingerprint {
        return false;
    }
    cov.recorded_files = meta.recorded_files;
    cov.recorded_allocated_bytes = meta.recorded_allocated_bytes;
    cov.recorded_logical_bytes = meta.recorded_logical_bytes;
    cov.totals_basis = meta.totals_basis.clone();
    cov.snapshot_truncated = meta.snapshot_record_truncated;
    cov.counters.incremental_refresh_count = meta.incremental_refresh_count as u32;
    true
}

pub fn cancel_incremental_refresh(shared: &CleanupShared) -> bool {
    shared.scope_refresh.request_cancel()
}

pub fn coverage_apply_scope(
    cov: &mut muxlayer_cleanup::snapshot::ScanCoverage,
    resolved: &ResolvedScope,
) {
    cov.scope_kind = kind_key(resolved.kind).to_string();
    cov.scope_label_key = resolved.label_key.clone();
    cov.scope_fingerprint = resolved.fingerprint.clone();
    cov.roots_scanned = resolved.roots.clone();
    cov.roots_display = resolved.roots_display.clone();
    cov.volume_ids = resolved.volume_ids.clone();
    cov.volumes_discovered = discover_volumes().len() as u32;
    cov.volumes_scanned = resolved.volume_ids.len() as u32;
    cov.skipped_volumes = resolved
        .skipped_volumes
        .iter()
        .map(|v| {
            format!(
                "{}:{}",
                v.mount_point,
                v.skip_reason.as_deref().unwrap_or("not_selectable")
            )
        })
        .collect();
    cov.exclusions = resolved.exclusions.clone();
}

/// Store a completed disk scan's shared snapshot when it is usable for reuse.
pub fn store_shared_snapshot(
    shared: &CleanupShared,
    snapshot: muxlayer_cleanup::snapshot::ScanSnapshot,
    resolved: &ResolvedScope,
    generation: u64,
    inventory_version: Option<muxlayer_cleanup::types::InventoryVersion>,
) {
    let cur = Arc::new(SharedScanSnapshot {
        snapshot: Arc::new(std::sync::RwLock::new(snapshot)),
        resolved: resolved.clone(),
        generation,
        inventory_version,
    });
    if let Ok(mut g) = shared.scan_snapshot.lock() {
        *g = Some(cur);
    }
}

/// Reusable snapshot candidate for large/dupes when the resolved scope matches.
pub fn reusable_snapshot(
    shared: &CleanupShared,
    resolved: &ResolvedScope,
    generation: u64,
    min_size_bytes: u64,
) -> Result<Option<Arc<SharedScanSnapshot>>, &'static str> {
    let cur = shared.scan_snapshot.lock().ok().and_then(|g| g.clone());
    let Some(cur) = cur else {
        return Ok(None);
    };
    if let Some(version) = cur.inventory_version.as_ref() {
        if !super::unified::verify_inventory_version_for(shared, version) {
            return Err("INVENTORY_VERSION_CHANGED");
        }
    }
    let valid = cur.with_snapshot(|snap| {
        if snap.meta.min_recorded_size_bytes > min_size_bytes {
            // Snapshot did not record files below its collection floor.
            return Err("SNAPSHOT_COVERAGE_INSUFFICIENT");
        }
        validate_snapshot(
            snap,
            &resolved.fingerprint,
            &resolved.roots,
            &resolved.volume_ids,
            generation,
        )
    });
    match valid {
        Ok(()) => Ok(Some(cur)),
        Err(reason) => Err(reason),
    }
}

#[cfg(test)]
mod sanitize_tests {
    use super::*;

    #[test]
    fn production_sanitize_removes_test_lab_and_missing_roots_in_all_builds() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real-project");
        std::fs::create_dir_all(&real).unwrap();
        let real_s = real.to_string_lossy().into_owned();
        let mut settings = CleanupSettings::default();
        settings.dev_roots = vec![
            "/private/tmp/muxlayer-cleanup-r3-final-abc/lab/scan/tree".into(),
            "/definitely/missing/path".into(),
            real_s.clone(),
        ];
        settings.app_extra_dirs = vec![
            "/tmp/muxlayer-cleanup-center-r2-3-x/lab/roots/root-a".into(),
            real_s.clone(),
        ];
        settings.scan_scope_json = format!(
            r#"{{"kind":"directories","volumes":[],"directories":["/private/tmp/muxlayer-cleanup-r3-final-x/lab/scan","{real_s}"],"exclusions":[]}}"#
        );
        sanitize_settings_for(&mut settings, false);
        assert_eq!(settings.dev_roots, vec![real_s.clone()]);
        assert_eq!(settings.app_extra_dirs, vec![real_s.clone()]);
        let v: serde_json::Value =
            serde_json::from_str(&settings.scan_scope_json).expect("scope json kept");
        let dirs = v["directories"].as_array().unwrap();
        assert_eq!(dirs.len(), 1);
        assert_eq!(dirs[0].as_str().unwrap(), real_s);

        // Isolated test builds keep lab paths untouched.
        let mut test_settings = settings.clone();
        test_settings.dev_roots.push(
            "/private/tmp/muxlayer-cleanup-r3-final-abc/lab/scan/tree".into(),
        );
        sanitize_settings_for(&mut test_settings, true);
        assert_eq!(test_settings.dev_roots.len(), 2);

        let rules = vec![
            muxlayer_cleanup::types::ProtectionRule {
                id: "1".into(),
                kind: "exclude".into(),
                value: "/private/tmp/muxlayer-cleanup-r3-final-x/lab/scan".into(),
                note: None,
            },
            muxlayer_cleanup::types::ProtectionRule {
                id: "2".into(),
                kind: "exclude".into(),
                value: real_s,
                note: None,
            },
        ];
        let cleaned = sanitize_rules_for(rules.clone(), false);
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned[0].id, "2");
        assert_eq!(sanitize_rules_for(rules, true).len(), 2);
    }
}
