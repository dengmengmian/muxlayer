//! R4 desktop adapter: smart-cleanup scan job, view and plan construction.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use uuid::Uuid;

use crate::errors::AppError;

use muxlayer_cleanup::inventory_source::InventorySource;
use muxlayer_cleanup::rules::{
    scan_smart_with_source_reuse, smart_rule_defs, smart_rules_for_path, RuleDef, SmartInput,
    SmartRuleCache, SmartScan, SmartScope, TrashInfo, SMART_RULE_IDS,
};
use std::collections::HashSet;
use muxlayer_index::db::IndexDb;
use muxlayer_index::inventory_source::IndexInventorySource;

use super::fileplans::{create_file_plan, FilePlanItemSpec, FilePlanView};
use super::manager::CleanupManager;
use super::platform;
use super::shared::{CleanupShared, JobSlot, JobView};

#[derive(Default)]
pub struct SmartCache {
    pub slot: JobSlot<SmartScanCache>,
    pub generation: Mutex<u64>,
    /// Resolved-scope fingerprint the cached smart result was derived for
    /// (R9-067); `None` = legacy/direct scan without a unified scope.
    pub scope_fingerprint: Mutex<Option<String>>,
}

#[derive(Debug, Clone)]
pub struct SmartScanCache {
    pub scan: SmartScan,
    pub generation: u64,
    pub scope: SmartScope,
    pub protection_revision: u64,
    pub configuration_revision: u64,
    /// Per-rule dependency cache for the next rule-level incremental scan.
    pub rule_cache: Arc<SmartRuleCache>,
    pub running_signature: String,
    pub installed_signature: String,
    /// Earliest time-only crossing among cached rules; when the clock reaches
    /// it, only the affected rules are re-evaluated (never future-midnight
    /// day buckets that miss same-day threshold crossings).
    pub next_expiry_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartView {
    pub job: JobView,
    pub stale: bool,
    pub generation: u64,
    pub scan: Option<SmartScan>,
    pub rules: Vec<RuleDef>,
    pub scope: SmartScope,
}

pub(crate) fn temp_dir() -> std::path::PathBuf {
    // Only ever scan a canonical directory inside the OS temp roots. A
    // TMPDIR pointed at user documents (e.g. from a terminal) must not turn
    // the smart temp rule into a document scanner.
    let raw = std::env::var_os("TMPDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    if let Ok(canon) = std::fs::canonicalize(&raw) {
        if canon.starts_with("/private/var/folders")
            || canon.starts_with("/private/tmp")
            || canon.starts_with("/private/var/tmp")
        {
            return canon;
        }
    }
    std::path::PathBuf::from("/tmp")
}

fn parse_scope(shared: &CleanupShared) -> SmartScope {
    shared
        .load_settings()
        .ok()
        .and_then(|s| {
            if s.smart_scope_json.is_empty() {
                None
            } else {
                serde_json::from_str::<SmartScope>(&s.smart_scope_json).ok()
            }
        })
        .unwrap_or_default()
}

fn running_signature(running_known: bool, running: &[muxlayer_cleanup::app::RunningApp]) -> String {
    let mut parts: Vec<String> = running
        .iter()
        .map(|r| format!("{}:{}", r.bundle_id.clone().unwrap_or_default(), r.path.clone().unwrap_or_default()))
        .collect();
    parts.sort();
    let mut refs: Vec<&str> = parts.iter().map(|s| s.as_str()).collect();
    refs.insert(0, if running_known { "known" } else { "unknown" });
    muxlayer_cleanup::util::fnv1a_hex(&refs)
}

fn installed_signature(installed: &[muxlayer_cleanup::app::AppInfo]) -> String {
    let mut parts: Vec<String> = installed
        .iter()
        .map(|a| {
            format!(
                "{}|{:?}",
                a.bundle_id.clone().unwrap_or_default(),
                a.version.clone()
            )
        })
        .collect();
    parts.sort();
    let refs: Vec<&str> = parts.iter().map(|s| s.as_str()).collect();
    muxlayer_cleanup::util::fnv1a_hex(&refs)
}

/// Rule ids whose cached output has reached its time-only expiry timestamp.
/// A missing entry has no expiry; a rule with `expires_at_ms == Some(now)` is
/// intentionally re-evaluated on the next scan (collector could not prove the
/// next crossing).
fn expired_time_rules(cache: &SmartRuleCache, now_ms: i64) -> Vec<&'static str> {
    SMART_RULE_IDS
        .iter()
        .copied()
        .filter(|rule| {
            cache
                .entries
                .get(*rule)
                .and_then(|entry| entry.expires_at_ms)
                .map(|ts| now_ms >= ts)
                .unwrap_or(false)
        })
        .collect()
}

/// Open a fixed-snapshot index source for the coordinator's resolved scope.
/// Every root must already have a published index generation; otherwise the
/// smart module refuses to fall back to an independent filesystem walk.
pub(crate) fn open_all_inventory(shared: &CleanupShared) -> Result<IndexInventorySource, AppError> {
    let path = super::unified::index_db_path(shared);
    let conn = IndexDb::open_reader(&path)
        .map_err(|e| AppError::internal(format!("无法打开共享清单索引：{e}")))?;
    let scopes = muxlayer_index::query::list_scopes(&conn)
        .map_err(|e| AppError::internal(format!("无法读取共享清单范围：{e}")))?;
    let fps: Vec<String> = scopes.into_iter().map(|s| s.scope_fingerprint).collect();
    if fps.is_empty() {
        return Err(AppError::new("INVENTORY_NOT_READY", "共享清单尚未就绪，请先完成统一扫描"));
    }
    let protection_revision = super::unified::current_protection_revision(shared)?;
    let configuration_revision = super::unified::smart_configuration_revision(shared)?;
    IndexInventorySource::new_with_revisions(
        conn,
        &fps,
        protection_revision,
        configuration_revision,
    )
    .map_err(|e| AppError::internal(format!("无法固定共享清单读取版本：{e}")))
}

fn open_scope_inventory(
    shared: &CleanupShared,
    resolved: &muxlayer_cleanup::scope::ResolvedScope,
) -> Result<IndexInventorySource, AppError> {
    let path = super::unified::index_db_path(shared);
    let conn = IndexDb::open_reader(&path)
        .map_err(|e| AppError::internal(format!("无法打开共享清单索引：{e}")))?;
    let mut fps: Vec<String> = Vec::new();
    for root in &resolved.roots {
        let scope = muxlayer_index::query::find_scope_by_root(&conn, std::path::Path::new(root))
            .map_err(|e| AppError::internal(format!("无法读取共享清单范围：{e}")))?
            .ok_or_else(|| {
                AppError::new("INVENTORY_NOT_READY", "共享清单尚未就绪，请先完成统一扫描")
            })?;
        if !fps.contains(&scope.scope_fingerprint) {
            fps.push(scope.scope_fingerprint);
        }
    }
    // Smart rules also cover home-level Library/Downloads/temp paths that may
    // be present in other active scopes of the same index; bind all of them
    // (still one fixed read transaction) so valid scopes are not silently lost.
    for scope in muxlayer_index::query::list_scopes(&conn)
        .map_err(|e| AppError::internal(format!("无法读取共享清单范围：{e}")))?
    {
        if !fps.contains(&scope.scope_fingerprint) {
            fps.push(scope.scope_fingerprint);
        }
    }
    if fps.is_empty() {
        return Err(AppError::new("INVENTORY_NOT_READY", "共享清单范围为空"));
    }
    let protection_revision = super::unified::current_protection_revision(shared)?;
    let configuration_revision = super::unified::smart_configuration_revision(shared)?;
    IndexInventorySource::new_with_revisions(
        conn,
        &fps,
        protection_revision,
        configuration_revision,
    )
    .map_err(|e| AppError::internal(format!("无法固定共享清单读取版本：{e}")))
}

/// Start a smart cleanup scan (single-flight, runs on a blocking thread).
pub fn start_smart_scan(manager: &Arc<CleanupManager>) -> Result<JobView, AppError> {
    start_smart_scan_scoped(manager, None)
}

/// Smart scan bound to the coordinator's resolved scope so user exclusions
/// and protection rules from the same resolution apply (R9-038).
pub fn start_smart_scan_scoped(
    manager: &Arc<CleanupManager>,
    resolved: Option<muxlayer_cleanup::scope::ResolvedScope>,
) -> Result<JobView, AppError> {
    let shared = &manager.shared;
    // Smart configuration revision includes the installed-app set signature;
    // make sure a snapshot exists before capturing it (R9-095).
    let apps_loaded = super::apps_api::apps_view(shared)
        .map(|v| v.loaded)
        .unwrap_or(false);
    if !apps_loaded {
        let _ = super::apps_api::refresh_apps_for_scan(manager);
    }
    let generation = shared.generation();
    let protection_revision = super::unified::current_protection_revision(shared)?;
    let configuration_revision = super::unified::smart_configuration_revision(shared)?;
    let scan_id = Uuid::new_v4().to_string();
    let cancel = {
        let mut slot_guard = shared
            .smart
            .lock()
            .map_err(|_| AppError::internal("智能清理状态不可用"))?;
        if slot_guard.is_none() {
            *slot_guard = Some(SmartCache::default());
        }
        let cache = slot_guard.as_ref().expect("smart cache");
        let Some(cancel) = cache.slot.try_begin(Some(scan_id.clone()), generation) else {
            return Err(AppError::new(
                "CLEANUP_SCAN_IN_PROGRESS",
                "智能清理扫描正在进行中，请稍候",
            ));
        };
        cancel
    };
    let manager_clone = manager.clone();
    let slot_scan_id = scan_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _proc_guard = muxlayer_cleanup::proc::ProcessContextGuard::new(
            muxlayer_cleanup::proc::ProcessContext {
                scan_id: Some(slot_scan_id.clone()),
                job_id: Some(slot_scan_id.clone()),
                phase: "smart_scan".to_string(),
                reason: "smart_scan".to_string(),
                ..Default::default()
            },
        );
        let shared = &manager_clone.shared;
        let cancel_fn = || cancel.load(Ordering::SeqCst);
        let update = |phase: &str| {
            if let Ok(slot_guard) = shared.smart.lock() {
                if let Some(cache) = slot_guard.as_ref() {
                    cache.slot.update_progress(|v| v.phase = phase.to_string());
                }
            }
        };
        update("collecting_apps");
        // Ensure installed app list is available for app-owned rules.
        let apps_ready = super::apps_api::apps_view(shared)
            .map(|v| v.loaded && !v.stale)
            .unwrap_or(false);
        if !apps_ready {
            muxlayer_cleanup::access::with_consumer(
                muxlayer_cleanup::access::ScanConsumer::Application,
                || {
                    if let Err(e) = super::apps_api::refresh_apps_for_scan(&manager_clone) {
                        eprintln!("[cleanup] smart scan app refresh failed: {}", e.message);
                    }
                },
            );
        }
        let snap = shared.apps.lock().ok().and_then(|g| {
            g.as_ref()
                .and_then(|c| c.snapshot.lock().ok().and_then(|s| s.clone()))
        });
        let installed: Vec<muxlayer_cleanup::app::AppInfo> =
            snap.as_ref().map(|s| s.apps.clone()).unwrap_or_default();
        let (running, running_known) = platform::running_apps();
        let settings = shared.load_settings().unwrap_or_default();
        let scope = parse_scope(shared);
        let policy_res = match resolved.as_ref() {
            Some(r) => super::scope_api::policy_with_scope(shared, r),
            None => shared.try_policy_now(),
        };
        let policy = match policy_res {
            Ok(p) => p,
            Err(e) => {
                if let Ok(slot_guard) = shared.smart.lock() {
                    if let Some(cache) = slot_guard.as_ref() {
                        cache.slot.finish(
                            "failed",
                            "failed",
                            Some(format!("保护规则不可用，已中止扫描：{}", e.message)),
                        );
                    }
                }
                return;
            }
        };
        let temp = temp_dir();
        // App refresh can bump the cross-module generation when the installed
        // set changed; capture the generation after it so a fresh scan is not
        // immediately considered stale by plan creation.
        let gen_now = shared.generation();
        update("scanning");
        let scope_fp_for_cache = resolved
            .as_ref()
            .map(|r| r.fingerprint.clone());
        let resolved_for_scan = resolved.clone().or_else(|| {
            let raw = shared
                .load_settings()
                .map(|s| s.scan_scope_json)
                .unwrap_or_default();
            let saved = super::scope_api::parse_scope(&raw).ok()?;
            super::scope_api::resolve_for_shared(shared, &saved).ok()
        });
        let source_res = match resolved_for_scan.as_ref() {
            Some(r) => open_scope_inventory(shared, r)
                .map(|s| (s, true))
                .or_else(|e| {
                    // Standalone smart command without prepared index: fail
                    // clearly instead of silently falling back to FS walks.
                    Err(e)
                }),
            None => Err(AppError::new("INVENTORY_NOT_READY", "共享清单范围未解析")),
        };
        let source = match source_res {
            Ok((s, _)) => s,
            Err(e) => {
                if let Ok(slot_guard) = shared.smart.lock() {
                    if let Some(cache) = slot_guard.as_ref() {
                        cache.slot.finish(
                            "failed",
                            "failed",
                            Some(format!("共享清单不可用，已拒绝独立遍历：{}", e.message)),
                        );
                    }
                }
                return;
            }
        };
        let source_version = source.inventory_version();
        let now_ms = muxlayer_cleanup::util::now_ms();
        let running_sig = running_signature(running_known, &running);
        let installed_sig = installed_signature(&installed);
        // Rule-level incremental dependency decision (A3.2): reuse only rules
        // whose inputs are provably unchanged; everything else re-executes.
        let previous_scan = {
            let guard = shared.smart.lock().ok();
            guard.as_ref().and_then(|g| g.as_ref()).and_then(|c| {
                c.slot.result.lock().ok().and_then(|r| r.clone())
            })
        };
        let prev_scope_ok = shared
            .smart
            .lock()
            .ok()
            .and_then(|g| g.as_ref().and_then(|c| {
                c.scope_fingerprint.lock().ok().and_then(|s| s.clone())
            }))
            .zip(scope_fp_for_cache.clone())
            .map(|(a, b)| a == b)
            .unwrap_or(false);
        let changes = shared.pending_changes_snapshot();
        let mut reusable: HashSet<String> = HashSet::new();
        let mut reused_rule_cache: Option<Arc<SmartRuleCache>> = None;
        if let Some(prev) = previous_scan.as_ref() {
            let base_valid = prev_scope_ok
                && prev.protection_revision == protection_revision
                && prev.configuration_revision == configuration_revision
                && prev.installed_signature == installed_sig
                && !changes.truncated;
            if base_valid {
                let mut affected: HashSet<String> = HashSet::new();
                let installed_lower: HashSet<String> = installed
                    .iter()
                    .filter_map(|a| a.bundle_id.as_ref().map(|b| b.to_ascii_lowercase()))
                    .collect();
                let entries = changes
                    .added_entries
                    .iter()
                    .chain(changes.removed_entries.iter())
                    .chain(changes.updated_entries.iter());
                for entry in entries {
                    for rule in smart_rules_for_path(
                        std::path::Path::new(&entry.path),
                        &shared.home,
                        &temp,
                        &entry.kind,
                        &installed_lower,
                    ) {
                        affected.insert(rule.to_string());
                    }
                }
                for subtree in &changes.invalidated_subtrees {
                    for rule in smart_rules_for_path(
                        subtree,
                        &shared.home,
                        &temp,
                        "subtree",
                        &installed_lower,
                    ) {
                        affected.insert(rule.to_string());
                    }
                }
                if prev.running_signature != running_sig {
                    for rule in [
                        "smart.app_cache.v1",
                        "smart.app_logs.v1",
                        "smart.browser_cache.chrome.v1",
                        "smart.browser_cache.chromium.v1",
                        "smart.browser_cache.edge.v1",
                        "smart.browser_cache.brave.v1",
                        "smart.browser_cache.firefox.v1",
                    ] {
                        affected.insert(rule.to_string());
                    }
                }
                if prev.installed_signature != installed_sig {
                    for rule in [
                        "smart.app_cache.v1",
                        "smart.app_logs.v1",
                        "smart.leftovers.v1",
                    ] {
                        affected.insert(rule.to_string());
                    }
                }
                // Rule-level time invalidation: each cached rule carries the
                // earliest future threshold crossing observed by its collector.
                // Only rules whose crossing time has been reached re-execute.
                for rule in expired_time_rules(&prev.rule_cache, now_ms) {
                    affected.insert(rule.to_string());
                }
                for rule in SMART_RULE_IDS {
                    if !affected.contains(*rule) {
                        reusable.insert((*rule).to_string());
                    }
                }
                reused_rule_cache = Some(Arc::clone(&prev.rule_cache));
            }
        }
        let (scan, rule_cache) = muxlayer_cleanup::access::with_consumer(
            muxlayer_cleanup::access::ScanConsumer::Smart,
            || {
                scan_smart_with_source_reuse(
                    &SmartInput {
                        home: &shared.home,
                        temp_dir: &temp,
                        installed_apps: &installed,
                        running: &running,
                        running_known,
                        policy: &policy,
                        now_ms,
                        // Hard safety minimums from the rule definitions (7d logs/temp
                        // files/crash reports, 30d temp dirs) always apply; keep_days can
                        // only make rules stricter, never younger.
                        temp_min_age_days: settings.keep_days.max(7),
                        temp_dir_min_age_days: 30,
                        log_min_age_days: settings.keep_days.max(7),
                        crash_min_age_days: settings.keep_days.max(7),
                        scope: &scope,
                    },
                    &source,
                    &cancel_fn,
                    &reusable,
                    reused_rule_cache.as_deref(),
                )
            },
        );
        let revisions_changed = match (
            super::unified::current_protection_revision(shared),
            super::unified::smart_configuration_revision(shared),
        ) {
            (Ok(p), Ok(c)) => p != protection_revision || c != configuration_revision,
            _ => true,
        };
        let version_changed = source_version
            .as_ref()
            .map(|v| {
                !super::unified::verify_inventory_version_for_module(
                    shared,
                    v,
                    protection_revision,
                    configuration_revision,
                )
            })
            .unwrap_or(true)
            || revisions_changed;
        let cancelled = cancel_fn() || version_changed;
        if let Ok(slot_guard) = shared.smart.lock() {
            if let Some(cache) = slot_guard.as_ref() {
                if cancelled {
                    // Discard partial scan results; keep any previous completed
                    // result (now stale by generation if files changed).
                    cache.slot.update_progress(|v| v.generation = gen_now);
                    if version_changed {
                        cache.slot.finish(
                            "failed",
                            "failed",
                            Some("扫描期间共享清单版本已变化，请重新扫描".to_string()),
                        );
                    } else {
                        cache
                            .slot
                            .finish("cancelled", "cancelled", Some("扫描已取消".to_string()));
                    }
                } else {
                    let next_expiry_ms = rule_cache
                        .entries
                        .values()
                        .filter_map(|e| e.expires_at_ms)
                        .min();
                    if let Ok(mut r) = cache.slot.result.lock() {
                        *r = Some(SmartScanCache {
                            scan: scan.clone(),
                            generation: gen_now,
                            scope: scope.clone(),
                            protection_revision,
                            configuration_revision,
                            rule_cache: Arc::new(rule_cache),
                            running_signature: running_sig.clone(),
                            installed_signature: installed_sig.clone(),
                            next_expiry_ms,
                        });
                    }
                    if let Ok(mut g) = cache.generation.lock() {
                        *g = gen_now;
                    }
                    if let Ok(mut g) = cache.scope_fingerprint.lock() {
                        *g = scope_fp_for_cache.clone();
                    }
                    cache.slot.update_progress(|v| {
                        v.generation = gen_now;
                        v.scanned = scan.items.len() as u64;
                        v.matched = scan.items.len() as u64;
                        v.bytes = scan.total_bytes;
                        v.errors = scan.inaccessible_count as u64;
                        v.warnings = scan.warnings.len() as u32;
                    });
                    cache.slot.finish("completed", "done", None);
                }
            }
        }
        let _ = slot_scan_id;
    });
    smart_job(shared)
}

fn smart_job(shared: &CleanupShared) -> Result<JobView, AppError> {
    let slot_guard = shared
        .smart
        .lock()
        .map_err(|_| AppError::internal("智能清理状态不可用"))?;
    let mut view = slot_guard
        .as_ref()
        .map(|c| c.slot.view_snapshot())
        .unwrap_or_else(JobView::idle);
    view.stale = view.generation != 0 && shared.is_stale(view.generation);
    Ok(view)
}

/// True when the cached smart result matches the resolved scope and current
/// configuration/protection revisions (generation may differ).
pub fn cache_matches_scope(
    shared: &CleanupShared,
    resolved: &muxlayer_cleanup::scope::ResolvedScope,
    protection_revision: u64,
    configuration_revision: u64,
) -> bool {
    let Ok(guard) = shared.smart.lock() else {
        return false;
    };
    let Some(cache) = guard.as_ref() else {
        return false;
    };
    if cache.slot.view_snapshot().state != "completed" {
        return false;
    }
    let scope_ok = cache
        .scope_fingerprint
        .lock()
        .ok()
        .map(|s| s.as_deref() == Some(resolved.fingerprint.as_str()))
        .unwrap_or(false);
    if !scope_ok {
        return false;
    }
    cache
        .slot
        .result
        .lock()
        .ok()
        .and_then(|r| r.as_ref().map(|r| (r.protection_revision, r.configuration_revision)))
        .map(|(p, c)| p == protection_revision && c == configuration_revision)
        .unwrap_or(false)
}

pub fn rebase_generation(shared: &CleanupShared, generation: u64) -> bool {
    let Ok(guard) = shared.smart.lock() else {
        return false;
    };
    let Some(cache) = guard.as_ref() else {
        return false;
    };
    let Ok(mut r) = cache.slot.result.lock() else {
        return false;
    };
    let Some(old) = r.as_ref().cloned() else {
        return false;
    };
    let mut inner = old;
    inner.generation = generation;
    *r = Some(inner);
    if let Ok(mut g) = cache.generation.lock() {
        *g = generation;
    }
    cache.slot.update_progress(|v| {
        v.generation = generation;
        v.stale = false;
    });
    true
}

/// All smart items from the last completed scan (for global registry).
pub fn all_items(shared: &CleanupShared) -> Option<Vec<muxlayer_cleanup::rules::SmartItem>> {
    let guard = shared.smart.lock().ok()?;
    let cache = guard.as_ref()?;
    if cache.slot.view_snapshot().state != "completed" {
        return None;
    }
    let result = cache.slot.result.lock().ok()?;
    let cached = result.as_ref()?;
    if cached.generation != 0 && shared.is_stale(cached.generation) {
        return None;
    }
    Some(cached.scan.items.clone())
}

pub fn smart_status(shared: &CleanupShared) -> Result<JobView, AppError> {
    smart_job(shared)
}

pub fn cancel_smart_scan(shared: &CleanupShared) -> Result<bool, AppError> {
    let slot_guard = shared
        .smart
        .lock()
        .map_err(|_| AppError::internal("智能清理状态不可用"))?;
    Ok(slot_guard
        .as_ref()
        .map(|cache| cache.slot.request_cancel())
        .unwrap_or(false))
}

/// Lightweight overview summary of the smart scan: avoids cloning the full
/// item list on every overview query.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartSummary {
    pub loaded: bool,
    pub stale: bool,
    pub last_scan_at_ms: Option<i64>,
    pub state: String,
    pub default_bytes: u64,
    pub selectable_bytes: u64,
    pub default_count: u32,
    pub item_count: u32,
}

pub fn smart_summary(shared: &CleanupShared) -> Result<SmartSummary, AppError> {
    let slot_guard = shared
        .smart
        .lock()
        .map_err(|_| AppError::internal("智能清理状态不可用"))?;
    let Some(cache) = slot_guard.as_ref() else {
        return Ok(SmartSummary {
            loaded: false,
            stale: false,
            last_scan_at_ms: None,
            state: "idle".to_string(),
            default_bytes: 0,
            selectable_bytes: 0,
            default_count: 0,
            item_count: 0,
        });
    };
    let job = cache.slot.view_snapshot();
    let result_guard = cache.slot.result.lock().ok();
    let scan = result_guard.as_ref().and_then(|g| g.as_ref()).map(|c| &c.scan);
    let stale = result_guard
        .as_ref()
        .and_then(|g| g.as_ref())
        .map(|c| shared.is_stale(c.generation))
        .unwrap_or(false);
    let summary = scan.map(|scan| {
        let mut default_count = 0u32;
        for item in &scan.items {
            if item.default_selected && item.selectable && !item.blocked && !item.protected {
                default_count += 1;
            }
        }
        SmartSummary {
            loaded: true,
            stale,
            last_scan_at_ms: Some(scan.scanned_at_ms),
            state: job.state.clone(),
            default_bytes: scan.default_bytes,
            selectable_bytes: scan.selectable_bytes,
            default_count,
            item_count: scan.items.len() as u32,
        }
    });
    Ok(summary.unwrap_or(SmartSummary {
        loaded: false,
        stale: false,
        last_scan_at_ms: None,
        state: job.state.clone(),
        default_bytes: 0,
        selectable_bytes: 0,
        default_count: 0,
        item_count: 0,
    }))
}

pub fn smart_view(shared: &CleanupShared) -> Result<SmartView, AppError> {
    let generation = shared.generation();
    let scope = parse_scope(shared);
    let rules: Vec<RuleDef> = smart_rule_defs().to_vec();
    let slot_guard = shared
        .smart
        .lock()
        .map_err(|_| AppError::internal("智能清理状态不可用"))?;
    let (job, cached) = match slot_guard.as_ref() {
        Some(cache) => {
            let mut job = cache.slot.view_snapshot();
            job.stale = job.generation != 0 && shared.is_stale(job.generation);
            let cached = cache.slot.result.lock().ok().and_then(|r| r.clone());
            (job, cached)
        }
        None => (JobView::idle(), None),
    };
    let stale = cached
        .as_ref()
        .map(|c| shared.is_stale(c.generation))
        .unwrap_or(false);
    Ok(SmartView {
        job,
        stale,
        generation,
        scan: cached.map(|c| c.scan),
        rules,
        scope,
    })
}

/// Build a quarantine plan from selected smart-scan item ids. Frontend only
/// sends ids; backend re-derives everything from the stored scan.
pub fn create_smart_plan(
    manager: &Arc<CleanupManager>,
    item_ids: Vec<String>,
) -> Result<FilePlanView, AppError> {
    let shared = &manager.shared;
    if item_ids.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "请先选择要清理的项目"));
    }
    let slot_guard = shared
        .smart
        .lock()
        .map_err(|_| AppError::internal("智能清理状态不可用"))?;
    let Some(cache) = slot_guard.as_ref() else {
        return Err(AppError::new("NOT_FOUND", "请先扫描智能清理项目"));
    };
    if cache.slot.is_running() {
        return Err(AppError::new(
            "CLEANUP_SCAN_IN_PROGRESS",
            "扫描进行中，请等待完成后再生成清理计划",
        ));
    }
    let cached = cache
        .slot
        .result
        .lock()
        .map_err(|_| AppError::internal("智能清理状态不可用"))?
        .clone()
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无智能清理扫描结果"))?;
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
        let item = cached
            .scan
            .items
            .iter()
            .find(|i| &i.id == id)
            .ok_or_else(|| AppError::new("INVALID_INPUT", "包含未知的清理项，请重新扫描"))?;
        if !item.selectable || item.blocked || item.protected || !item.accessible {
            return Err(AppError::new(
                "INVALID_INPUT",
                format!("所选项不可清理（受保护、运行中或不可访问）：{}", item.name),
            ));
        }
        let stop_app = matches!(
            item.guard.as_str(),
            "app_not_running" | "browser_not_running"
        );
        specs.push(FilePlanItemSpec {
            id: item.id.clone(),
            title: item.name.clone(),
            path: item.path.clone(),
            source: "smart".to_string(),
            rule_id: item.rule_id.clone(),
            category: item.category.clone(),
            risk: item.risk.clone(),
            tier: item.tier.clone(),
            reason: item.reason.clone(),
            evidence: item.evidence.clone(),
            mode: "quarantine".to_string(),
            allow_system_paths: false,
            app_bundle_id: if stop_app {
                item.app_bundle_id.clone()
            } else {
                None
            },
            app_path: None,
            app_must_be_stopped: stop_app && item.app_bundle_id.is_some(),
            group_id: None,
            group_keep: None,
            sha256: None,
            copy_identity: None,
            scan_identity: item.scan_identity,
            entry: None,
            dev_candidate: None,
        });
    }
    let notes = vec![
        "智能清理项将移入 MuxLayer 隔离区（不会立即释放空间），可在隔离区恢复".to_string(),
        "默认仅勾选低风险且归属明确的可重建缓存；日志、临时文件、安装包、残留需逐项确认"
            .to_string(),
    ];
    create_file_plan(shared, "smart", "智能清理", specs, notes)
}

/// Trash footprint + library paths for explicit purge.
pub fn smart_trash_info(shared: &CleanupShared) -> TrashInfo {
    muxlayer_cleanup::rules::trash_info(&shared.home)
}

pub fn smart_scope_save(shared: &CleanupShared, scope: &SmartScope) -> Result<(), AppError> {
    let json =
        serde_json::to_string(scope).map_err(|e| AppError::internal(format!("序列化失败：{e}")))?;
    let mut settings = shared.load_settings()?;
    settings.smart_scope_json = json;
    shared.with_conn(|c| super::store::save_settings(c, &settings))?;
    shared.bump_generation();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use muxlayer_cleanup::rules::SmartRuleCacheEntry;

    #[test]
    fn expired_time_rules_trigger_at_exact_timestamp_only_for_that_rule() {
        let mut cache = SmartRuleCache::default();
        cache.entries.insert(
            "smart.user_temp.files.v1".to_string(),
            SmartRuleCacheEntry {
                items: Vec::new(),
                warnings: Vec::new(),
                expires_at_ms: Some(1_000),
            },
        );
        cache.entries.insert(
            "smart.crash_reports.v1".to_string(),
            SmartRuleCacheEntry {
                items: Vec::new(),
                warnings: Vec::new(),
                expires_at_ms: Some(2_000),
            },
        );
        cache.entries.insert(
            "smart.cache_generic.v1".to_string(),
            SmartRuleCacheEntry {
                items: Vec::new(),
                warnings: Vec::new(),
                expires_at_ms: None,
            },
        );
        assert!(expired_time_rules(&cache, 999).is_empty());
        assert_eq!(
            expired_time_rules(&cache, 1_000),
            vec!["smart.user_temp.files.v1"]
        );
        assert_eq!(
            expired_time_rules(&cache, 5_000),
            vec!["smart.crash_reports.v1", "smart.user_temp.files.v1"]
        );
    }
}
