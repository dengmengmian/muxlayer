//! R3 desktop adapter: applications discovery cache, association scanning and
//! uninstall-plan construction (all filesystem safety lives in the core crate).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::errors::AppError;

use muxlayer_cleanup::app::{
    collect_group_claims, discover_apps, evidence_state_for, probe_app_groups,
    probe_app_signature, scan_associations, scan_leftovers, AppInfo,
    ApplicationEvidenceState, AssociationScan, DiscoverInput, EntitlementsProbe,
    LeftoverScan,
};

use muxlayer_cleanup::access::{ConsumerGuard, ScanConsumer};
use muxlayer_cleanup::proc::{ProcessContext, ProcessContextGuard};

use super::fileplans::{create_file_plan, FilePlanItemSpec, FilePlanView};
use super::manager::CleanupManager;
use super::platform;
use super::shared::CleanupShared;

#[derive(Debug, Clone)]
pub struct AppsSnapshot {
    pub apps: Vec<AppInfo>,
    pub scanned_at_ms: i64,
    pub running_known: bool,
    pub generation: u64,
    pub errors: Vec<String>,
    pub group_claims: HashMap<String, Vec<String>>,
    pub claims_complete: bool,
    /// Cache of optional Spotlight last-used metadata. Each entry is bound to
    /// the app bundle path, identity/version evidence, so moving, replacing or
    /// upgrading an app cannot reuse stale `mdls` output within the TTL.
    pub last_used_cache: HashMap<PathBuf, CachedLastUsed>,
    /// False when the snapshot came from the lightweight scan path that skips
    /// codesign/Spotlight probes; the Apps page then refreshes enriched data.
    pub enriched: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedLastUsed {
    pub fingerprint: String,
    pub last_used_ms: Option<i64>,
}

fn path_stat_evidence(path: &std::path::Path) -> String {
    match std::fs::symlink_metadata(path) {
        Ok(m) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                format!(
                    "{}:{}:{}:{}:{}:{}",
                    m.dev(),
                    m.ino(),
                    m.mtime(),
                    m.ctime(),
                    m.mtime_nsec(),
                    m.len()
                )
            }
            #[cfg(not(unix))]
            {
                let mtime = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos() as i64)
                    .unwrap_or(0);
                format!("0:0:{mtime}:0:0:{}", m.len())
            }
        }
        Err(_) => "missing".to_string(),
    }
}

fn dir_children_evidence(dir: &std::path::Path) -> String {
    let Ok(read) = std::fs::read_dir(dir) else {
        return "missing".to_string();
    };
    let mut entries: Vec<String> = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        entries.push(format!("{}={}", name, path_stat_evidence(&entry.path())));
        if entries.len() >= 256 {
            entries.push("truncated".to_string());
            break;
        }
    }
    entries.sort();
    entries.join(",")
}

pub(crate) fn app_bundle_evidence(app: &AppInfo) -> String {
    let root = std::path::Path::new(&app.path);
    let contents = root.join("Contents");
    let info = contents.join("Info.plist");
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
        app.path,
        app.bundle_id.as_deref().unwrap_or(""),
        app.version.as_deref().unwrap_or(""),
        app.build_version.as_deref().unwrap_or(""),
        path_stat_evidence(root),
        path_stat_evidence(&contents),
        path_stat_evidence(&info),
        path_stat_evidence(&contents.join("MacOS")),
        dir_children_evidence(&contents.join("MacOS")),
        dir_children_evidence(&contents.join("PlugIns")),
        dir_children_evidence(&contents.join("Frameworks"))
    )
}

#[derive(Default)]
pub struct AppsCache {
    pub snapshot: Mutex<Option<AppsSnapshot>>,
}

#[derive(Debug, Clone)]
pub struct AssocCache {
    pub scan: AssociationScan,
    pub generation: u64,
    pub app: AppInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppsView {
    pub apps: Vec<AppInfo>,
    pub scanned_at_ms: Option<i64>,
    pub running_known: bool,
    pub stale: bool,
    pub errors: Vec<String>,
    pub generation: u64,
    pub loaded: bool,
    /// True when codesign/Spotlight metadata was probed for this snapshot.
    #[serde(default)]
    pub enriched: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssociationView {
    pub app: AppInfo,
    pub scan: AssociationScan,
    pub stale: bool,
    pub generation: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftoverView {
    pub scan: LeftoverScan,
    pub stale: bool,
    pub generation: u64,
    pub scanned_at_ms: i64,
}

/// Discover applications (synchronous; invoked from a blocking Tauri command).
/// Never invokes privileged tools; uses Info.plist, codesign metadata, MAS
/// receipts, Caskroom/pkg receipts, NSWorkspace running apps and optional
/// Spotlight last-used metadata.
pub fn refresh_apps(manager: &Arc<CleanupManager>) -> Result<AppsView, AppError> {
    refresh_apps_with_metadata(manager, true)
}

/// Lightweight app discovery used by scan modules (Smart): resolves the
/// installed bundle set without spawning codesign/mdls per application. Rich
/// metadata is filled when the Apps page refreshes.
pub fn refresh_apps_for_scan(manager: &Arc<CleanupManager>) -> Result<AppsView, AppError> {
    refresh_apps_with_metadata(manager, false)
}

/// Public lightweight refresh for UI entry: discovers the installed bundle set
/// without spawning `codesign` / `mdls` per application and without reading
/// bundle evidence trees. Visible rows are enriched on demand.
pub fn refresh_apps_light(manager: &Arc<CleanupManager>) -> Result<AppsView, AppError> {
    refresh_apps_with_metadata(manager, false)
}

fn refresh_apps_with_metadata(
    manager: &Arc<CleanupManager>,
    enriched: bool,
) -> Result<AppsView, AppError> {
    let _consumer = ConsumerGuard::enter(ScanConsumer::Application);
    let _proc_guard = ProcessContextGuard::new(ProcessContext {
        phase: if enriched {
            "apps_refresh_enriched".to_string()
        } else {
            "apps_refresh_light".to_string()
        },
        reason: "app_discovery".to_string(),
        ..Default::default()
    });
    let shared = &manager.shared;
    let settings = shared.load_settings()?;
    let policy = shared.try_policy_now()?;
    let extra_dirs: Vec<PathBuf> = settings.app_extra_dirs.iter().map(PathBuf::from).collect();
    let (running, running_known) = platform::running_apps();
    let receipts = platform::pkg_receipts();
    let caskrooms = platform::caskroom_dirs();
    let self_path = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .map(|d| d.to_string_lossy().into_owned());
    let mut discovery = discover_apps(&DiscoverInput {
        home: &shared.home,
        extra_dirs: &extra_dirs,
        running: &running,
        running_known,
        self_path: self_path.as_deref(),
        policy: &policy,
        probe_tools: enriched,
        pkg_receipts: &receipts,
        caskroom_dirs: &caskrooms,
        include_system: true,
        apps_dir: None,
        system_dir: None,
    });
    // Previous snapshot supplies the enrichment cache. Lightweight discovery
    // must not read bundle evidence trees or spawn per-app probes: it keeps
    // the previous cache untouched (enrichment validates fingerprints) and
    // returns immediately. Full enrichment validates fingerprints, reuses
    // still-valid last-used values and only probes missing/changed apps.
    let previous = snapshot(shared).ok().flatten();
    let now_ms = chrono::Utc::now().timestamp_millis();
    let reuse_last_used: HashMap<PathBuf, CachedLastUsed> = previous
        .as_ref()
        .filter(|p| now_ms.saturating_sub(p.scanned_at_ms) < 3_600_000)
        .map(|p| p.last_used_cache.clone())
        .unwrap_or_default();
    let non_system: Vec<usize> = discovery
        .apps
        .iter()
        .enumerate()
        .filter(|(_, a)| !a.is_system)
        .map(|(i, _)| i)
        .collect();
    let mut next_last_used_cache: HashMap<PathBuf, CachedLastUsed> = HashMap::new();
    if enriched {
        let mut probe_indices: Vec<usize> = Vec::new();
        for &idx in &non_system {
            let path = PathBuf::from(&discovery.apps[idx].path);
            let fingerprint = app_bundle_evidence(&discovery.apps[idx]);
            if let Some(cached) = reuse_last_used.get(&path) {
                if cached.fingerprint == fingerprint {
                    discovery.apps[idx].last_used_ms = cached.last_used_ms;
                    next_last_used_cache.insert(
                        path,
                        CachedLastUsed {
                            fingerprint,
                            last_used_ms: cached.last_used_ms,
                        },
                    );
                    continue;
                }
            }
            probe_indices.push(idx);
        }
        if !probe_indices.is_empty() {
            let paths: Vec<PathBuf> = probe_indices
                .iter()
                .map(|i| PathBuf::from(&discovery.apps[*i].path))
                .collect();
            let times: Vec<Option<i64>> = std::thread::scope(|scope| {
                let workers = 4usize.min(paths.len());
                let chunk = paths.len().div_ceil(workers);
                let mut handles = Vec::new();
                let worker_ctx = muxlayer_cleanup::proc::capture_context();
                for part in paths.chunks(chunk) {
                    let worker_ctx = worker_ctx.clone();
                    handles.push(scope.spawn(move || {
                        muxlayer_cleanup::proc::with_process_context(worker_ctx, || {
                            part.iter()
                                .map(|p| platform::mdls_last_used(p))
                                .collect::<Vec<_>>()
                        })
                    }));
                }
                let mut out = Vec::with_capacity(paths.len());
                for h in handles {
                    if let Ok(v) = h.join() {
                        out.extend(v);
                    }
                }
                out
            });
            for (idx, t) in probe_indices.iter().zip(times) {
                discovery.apps[*idx].last_used_ms = t;
            }
        }
        for &idx in &non_system {
            let app = &discovery.apps[idx];
            let path = PathBuf::from(&app.path);
            if !next_last_used_cache.contains_key(&path) {
                next_last_used_cache.insert(
                    path,
                    CachedLastUsed {
                        fingerprint: app_bundle_evidence(app),
                        last_used_ms: app.last_used_ms,
                    },
                );
            }
        }
        for app in &mut discovery.apps {
            app.evidence_state = evidence_state_for(app, true);
        }
    } else {
        // Preserve the enrichment cache for a later on-demand validation; no
        // bundle evidence walk or per-application subprocess is issued.
        next_last_used_cache = previous
            .as_ref()
            .map(|p| p.last_used_cache.clone())
            .unwrap_or_default();
        for app in &mut discovery.apps {
            app.evidence_state = evidence_state_for(app, false);
        }
    }
    let (group_claims, claims_complete) = if enriched {
        collect_group_claims(&shared.home, &discovery.apps)
    } else {
        (HashMap::new(), false)
    };
    let mut generation = shared.generation();
    if let Some(prev) = previous.as_ref() {
        let sig = |apps: &[AppInfo]| {
            let mut v: Vec<String> = apps
                .iter()
                .map(|a| format!("{}|{}", a.path, a.bundle_id.as_deref().unwrap_or("")))
                .collect();
            v.sort();
            v
        };
        if sig(&prev.apps) != sig(&discovery.apps) {
            // Installed-app set changed: invalidate dependants (leftovers,
            // smart leftover scan, association snapshots).
            generation = shared.bump_generation();
            if let Ok(mut assoc) = shared.associations.lock() {
                assoc.clear();
            }
        }
    }
    let snapshot = AppsSnapshot {
        apps: discovery.apps.clone(),
        scanned_at_ms: discovery.scanned_at_ms,
        running_known: discovery.running_known,
        generation,
        errors: discovery.errors.clone(),
        group_claims,
        claims_complete,
        last_used_cache: next_last_used_cache,
        enriched,
    };
    {
        let mut slot = shared
            .apps
            .lock()
            .map_err(|_| AppError::internal("应用缓存不可用"))?;
        if slot.is_none() {
            *slot = Some(AppsCache::default());
        }
        let cache = slot.as_ref().expect("cache");
        *cache
            .snapshot
            .lock()
            .map_err(|_| AppError::internal("应用缓存不可用"))? = Some(snapshot);
    }
    Ok(AppsView {
        apps: discovery.apps,
        scanned_at_ms: Some(discovery.scanned_at_ms),
        running_known,
        stale: false,
        errors: discovery.errors,
        generation,
        loaded: true,
        enriched,
    })
}

/// Stable hash of the installed application set (path + bundle id). Used by
/// smart-cache configuration revisions so an app install/uninstall invalidates
/// leftover/cache rules without invalidating unrelated modules.
pub fn apps_signature(shared: &CleanupShared) -> u64 {
    let snap = snapshot(shared).ok().flatten();
    let Some(snap) = snap else {
        return 0;
    };
    let mut items: Vec<String> = snap
        .apps
        .iter()
        .map(|a| format!("{}|{}", a.path, a.bundle_id.as_deref().unwrap_or("")))
        .collect();
    items.sort();
    let mut h: u64 = 0xcbf29ce484222325;
    for item in items {
        for b in item.as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x100000001b3);
    }
    h.max(1)
}

pub fn apps_view(shared: &CleanupShared) -> Result<AppsView, AppError> {
    let slot = shared
        .apps
        .lock()
        .map_err(|_| AppError::internal("应用缓存不可用"))?;
    let Some(cache) = slot.as_ref() else {
        return Ok(AppsView {
            apps: Vec::new(),
            scanned_at_ms: None,
            running_known: false,
            stale: false,
            errors: Vec::new(),
            generation: shared.generation(),
            loaded: false,
            enriched: false,
        });
    };
    let snap = cache
        .snapshot
        .lock()
        .map_err(|_| AppError::internal("应用缓存不可用"))?
        .clone();
    match snap {
        Some(s) => Ok(AppsView {
            stale: shared.is_stale(s.generation),
            apps: s.apps,
            scanned_at_ms: Some(s.scanned_at_ms),
            running_known: s.running_known,
            errors: s.errors,
            generation: s.generation,
            loaded: true,
            enriched: s.enriched,
        }),
        None => Ok(AppsView {
            apps: Vec::new(),
            scanned_at_ms: None,
            running_known: false,
            stale: false,
            errors: Vec::new(),
            generation: shared.generation(),
            loaded: false,
            enriched: false,
        }),
    }
}

fn snapshot(shared: &CleanupShared) -> Result<Option<AppsSnapshot>, AppError> {
    let slot = shared
        .apps
        .lock()
        .map_err(|_| AppError::internal("应用缓存不可用"))?;
    let Some(cache) = slot.as_ref() else {
        return Ok(None);
    };
    let snap = cache
        .snapshot
        .lock()
        .map_err(|_| AppError::internal("应用缓存不可用"))?
        .clone();
    Ok(snap)
}

fn ensure_apps(shared: &CleanupShared) -> Result<AppsSnapshot, AppError> {
    if let Some(s) = snapshot(shared)? {
        return Ok(s);
    }
    Err(AppError::new("NOT_FOUND", "请先刷新应用列表"))
}

/// Enrich a bounded set of applications on demand (visible rows / detail
/// view). Only the requested bundles are probed; results are cached against
/// bundle evidence so unchanged apps are never re-probed. Never upgrades a
/// bundle's trust beyond the facts actually observed.
pub fn enrich_apps(
    manager: &Arc<CleanupManager>,
    app_ids: Vec<String>,
) -> Result<AppsView, AppError> {
    let _consumer = ConsumerGuard::enter(ScanConsumer::Application);
    let _proc_guard = ProcessContextGuard::new(ProcessContext {
        phase: "apps_enrich_visible".to_string(),
        reason: "app_enrich_on_demand".to_string(),
        ..Default::default()
    });
    let shared = &manager.shared;
    let ids: Vec<String> = {
        let mut v: Vec<String> = app_ids
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect();
        v.sort();
        v.dedup();
        v
    };
    if ids.is_empty() {
        return apps_view(shared);
    }
    let Some(mut snap) = snapshot(shared)? else {
        let _ = refresh_apps_light(manager)?;
        return Err(AppError::new("NOT_FOUND", "请先刷新应用列表"));
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut changed = false;
    for id in &ids {
        let Some(idx) = snap.apps.iter().position(|a| a.id == *id) else {
            continue;
        };
        if shared.is_stale(snap.generation) {
            // Evidence from an old generation must not be silently promoted.
            if snap.apps[idx].evidence_state != ApplicationEvidenceState::Stale {
                snap.apps[idx].evidence_state = ApplicationEvidenceState::Stale;
                changed = true;
            }
            continue;
        }
        let app_clone = snap.apps[idx].clone();
        if app_clone.is_system {
            continue;
        }
        let path = PathBuf::from(&app_clone.path);
        let fingerprint = app_bundle_evidence(&app_clone);
        let cached = snap.last_used_cache.get(&path).cloned();
        let fresh_last_used = match cached.as_ref() {
            Some(c) if c.fingerprint == fingerprint => c.last_used_ms,
            _ => {
                if now_ms.saturating_sub(snap.scanned_at_ms) < 3_600_000 {
                    platform::mdls_last_used(&path)
                } else {
                    None
                }
            }
        };
        let sig = probe_app_signature(&shared.home, &path);
        let app = &mut snap.apps[idx];
        app.signed = sig.signed;
        app.team_id = sig.team_id;
        app.signer = sig.signer;
        app.last_used_ms = fresh_last_used;
        app.evidence_state = evidence_state_for(app, true);
        snap.last_used_cache.insert(
            path,
            CachedLastUsed {
                fingerprint,
                last_used_ms: fresh_last_used,
            },
        );
        changed = true;
    }
    if changed {
        let all_enriched = snap
            .apps
            .iter()
            .filter(|a| !a.is_system)
            .all(|a| a.evidence_state != ApplicationEvidenceState::Discovered);
        if all_enriched {
            snap.enriched = true;
        }
        let mut slot = shared
            .apps
            .lock()
            .map_err(|_| AppError::internal("应用缓存不可用"))?;
        if slot.is_none() {
            *slot = Some(AppsCache::default());
        }
        if let Some(cache) = slot.as_ref() {
            *cache
                .snapshot
                .lock()
                .map_err(|_| AppError::internal("应用缓存不可用"))? = Some(snap);
        }
    }
    apps_view(shared)
}

/// Resolve application-group claims for an association scan without relying
/// on whether the Apps page was opened or fully enriched earlier. If the
/// target declares no App Groups we do not probe any other app; otherwise all
/// installed apps' entitlements are collected in parallel. Unknown probe
/// results keep `claims_complete=false` (group containers stay protected).
fn association_group_claims(
    shared: &CleanupShared,
    snap: &AppsSnapshot,
    app: &AppInfo,
) -> (Vec<String>, HashMap<String, Vec<String>>, bool) {
    let target = probe_app_groups(&shared.home, std::path::Path::new(&app.path));
    match target {
        EntitlementsProbe::Groups(groups) if groups.is_empty() => {
            (Vec::new(), HashMap::new(), true)
        }
        EntitlementsProbe::NotSigned => (Vec::new(), HashMap::new(), true),
        EntitlementsProbe::Unknown => (Vec::new(), HashMap::new(), false),
        EntitlementsProbe::Groups(_) => {
            let (claims, complete) = collect_group_claims(&shared.home, &snap.apps);
            let own_groups: Vec<String> = match app.bundle_id.as_deref() {
                Some(bid) => claims
                    .iter()
                    .filter(|(_, owners)| owners.iter().any(|o| o.eq_ignore_ascii_case(bid)))
                    .map(|(g, _)| g.clone())
                    .collect(),
                None => Vec::new(),
            };
            (own_groups, claims, complete)
        }
    }
}

/// Scan association items for one application using the ownership evidence
/// model. Running state is queried live (never cached).
pub fn scan_app_associations(
    manager: &Arc<CleanupManager>,
    app_id: &str,
) -> Result<AssociationView, AppError> {
    let _consumer = ConsumerGuard::enter(ScanConsumer::Application);
    let _proc_guard = ProcessContextGuard::new(ProcessContext {
        phase: "apps_association".to_string(),
        reason: "app_association_scan".to_string(),
        ..Default::default()
    });
    let shared = &manager.shared;
    let snap = ensure_apps(shared)?;
    let app = snap
        .apps
        .iter()
        .find(|a| a.id == app_id)
        .ok_or_else(|| AppError::new("NOT_FOUND", "应用不存在，请刷新应用列表"))?
        .clone();
    let (running, running_known) = platform::running_apps();
    let policy = shared.try_policy_now()?;
    let (own_groups, group_claims, claims_complete) =
        association_group_claims(shared, &snap, &app);
    let scan = scan_associations(&muxlayer_cleanup::app::AssociationInput {
        app: &app,
        home: &shared.home,
        installed: &snap.apps,
        app_groups: &own_groups,
        group_claims: &group_claims,
        claims_complete,
        running_known,
        running: &running,
        policy: &policy,
        scan_system_level: true,
    });
    let generation = shared.generation();
    {
        let mut map = shared
            .associations
            .lock()
            .map_err(|_| AppError::internal("关联缓存不可用"))?;
        map.insert(
            app_id.to_string(),
            AssocCache {
                scan: scan.clone(),
                generation,
                app: app.clone(),
            },
        );
    }
    Ok(AssociationView {
        app,
        scan,
        stale: false,
        generation,
    })
}

fn scan_leftovers_with_inventory(
    shared: &CleanupShared,
    installed: &std::collections::HashSet<String>,
    policy: &muxlayer_cleanup::protection::ProtectionPolicy,
) -> muxlayer_cleanup::app::LeftoverScan {
    let input = muxlayer_cleanup::app::LeftoverInput {
        home: &shared.home,
        installed_bundle_ids: installed,
        policy,
    };
    let path = super::unified::index_db_path(shared);
    if path.exists() {
        if let Ok(source) = super::smart_api::open_all_inventory(shared) {
            return muxlayer_cleanup::app::scan_leftovers_with_source(&input, &source);
        }
    }
    scan_leftovers(&input)
}

/// Leftovers scan from the cached apps snapshot (no app scan running implies
/// apps snapshot exists; otherwise error asking to refresh apps first).
pub fn scan_leftovers_view(manager: &Arc<CleanupManager>) -> Result<LeftoverView, AppError> {
    let shared = &manager.shared;
    let snap = ensure_apps(shared)?;
    let policy = shared.try_policy_now()?;
    let installed = muxlayer_cleanup::app::installed_bundle_id_set(&snap.apps);
    let scan = scan_leftovers_with_inventory(shared, &installed, &policy);
    let generation = shared.generation();
    let stale = shared.is_stale(snap.generation);
    Ok(LeftoverView {
        scan,
        stale,
        generation,
        scanned_at_ms: muxlayer_cleanup::util::now_ms(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPlanRequest {
    pub app_id: String,
    pub item_ids: Vec<String>,
}

/// Build an uninstall / related-files cleanup plan from the cached association
/// scan. Frontend sends only item ids; the backend re-derives paths, evidence
/// and guards from its own snapshot.
pub fn create_app_plan(
    manager: &Arc<CleanupManager>,
    req: AppPlanRequest,
) -> Result<FilePlanView, AppError> {
    let shared = &manager.shared;
    let snap = ensure_apps(shared)?;
    if shared.is_stale(snap.generation) {
        return Err(AppError::new(
            "PLAN_EXPIRED",
            "应用列表已过期，请刷新应用列表并重新扫描关联文件",
        ));
    }
    let assoc = {
        let map = shared
            .associations
            .lock()
            .map_err(|_| AppError::internal("关联缓存不可用"))?;
        map.get(&req.app_id).cloned()
    };
    let Some(assoc) = assoc else {
        return Err(AppError::new("NOT_FOUND", "请先扫描该应用的关联文件"));
    };
    if shared.is_stale(assoc.generation) {
        return Err(AppError::new(
            "PLAN_EXPIRED",
            "关联文件扫描结果已过期，请重新扫描后再生成计划",
        ));
    }
    if req.item_ids.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "请选择要卸载或清理的内容"));
    }
    // Live running check (never rely on scan-time state).
    let (running, running_known) = platform::running_apps();
    let is_running = |app: &AppInfo| {
        running.iter().any(|r| {
            if let (Some(rb), Some(b)) = (r.bundle_id.as_deref(), app.bundle_id.as_deref()) {
                if rb.eq_ignore_ascii_case(b) {
                    return true;
                }
            }
            r.path
                .as_deref()
                .map(|p| std::path::Path::new(p).starts_with(std::path::Path::new(&app.path)))
                .unwrap_or(false)
        })
    };
    let app = &assoc.app;
    if app.is_system {
        return Err(AppError::new(
            "PROTECTED",
            "系统应用仅只读展示，不提供卸载或关联清理",
        ));
    }
    let bundle_key = format!("bundle:{}", app.id);
    let mut wants_bundle = false;
    let mut specs: Vec<FilePlanItemSpec> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in &req.item_ids {
        if !seen.insert(id.clone()) {
            continue;
        }
        if id == &bundle_key {
            wants_bundle = true;
            if app.is_system {
                return Err(AppError::new("PROTECTED", "系统应用受保护，不可卸载"));
            }
            if app.is_self {
                return Err(AppError::new("PROTECTED", "MuxLayer 自身受保护，不可卸载"));
            }
            if app.protected {
                return Err(AppError::new(
                    "PROTECTED",
                    format!(
                        "应用受保护：{}",
                        app.protected_reason.clone().unwrap_or_default()
                    ),
                ));
            }
            if app.official_uninstall {
                return Err(AppError::new(
                    "OFFICIAL_UNINSTALLER_REQUIRED",
                    "该应用包含系统扩展/后台服务/特权组件，请使用应用官方卸载流程；可仅清理缓存与日志",
                ));
            }
            if app.incomplete_bundle {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    "应用 Bundle 不完整，无法安全卸载",
                ));
            }
            if running_known && is_running(app) {
                return Err(AppError::new(
                    "APP_RUNNING",
                    "应用正在运行，请先完全退出应用后再卸载",
                ));
            }
            if !running_known {
                return Err(AppError::new(
                    "APP_STATUS_UNKNOWN",
                    "无法确认应用是否正在运行，已保守阻止卸载",
                ));
            }
            specs.push(FilePlanItemSpec {
                id: bundle_key.clone(),
                title: app.name.clone(),
                path: app.path.clone(),
                source: "app_uninstall".to_string(),
                rule_id: "app.uninstall.bundle.v1".to_string(),
                category: "bundle".to_string(),
                risk: "high".to_string(),
                tier: "E".to_string(),
                reason: "cleanup.app.why.bundle".to_string(),
                evidence: "app_bundle_path".to_string(),
                mode: "quarantine".to_string(),
                allow_system_paths: true,
                app_bundle_id: app.bundle_id.clone(),
                app_path: Some(app.path.clone()),
                app_must_be_stopped: true,
                group_id: None,
                group_keep: None,
                sha256: None,
                copy_identity: None,
                scan_identity: None,
                entry: None,
                dev_candidate: None,
            });
        } else {
            let Some(item) = assoc.scan.items.iter().find(|i| i.id == *id) else {
                return Err(AppError::new("INVALID_INPUT", "包含未知的关联文件项"));
            };
            if item.system_level {
                return Err(AppError::new(
                    "ADMIN_REQUIRED",
                    "系统级路径需要管理员权限，本产品不会提权处理",
                ));
            }
            if !item.selectable || item.protected || item.shared {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    "所选项不可清理（受保护、共享或不可访问）",
                ));
            }
            if assoc.scan.app_running || (running_known && is_running(app)) {
                return Err(AppError::new(
                    "APP_RUNNING",
                    "应用正在运行，请先完全退出应用后再清理相关文件",
                ));
            }
            if !running_known {
                return Err(AppError::new(
                    "APP_STATUS_UNKNOWN",
                    "无法确认应用是否正在运行，已保守阻止",
                ));
            }
            specs.push(FilePlanItemSpec {
                id: item.id.clone(),
                title: item.label.clone(),
                path: item.path.clone(),
                source: "app_uninstall".to_string(),
                rule_id: format!("app.association.{}.v1", item.category),
                category: item.category.clone(),
                risk: item.risk.clone(),
                tier: item.tier.clone(),
                reason: item.reason.clone(),
                evidence: item.evidence.clone(),
                mode: "quarantine".to_string(),
                allow_system_paths: true,
                app_bundle_id: app.bundle_id.clone(),
                app_path: Some(app.path.clone()),
                app_must_be_stopped: true,
                group_id: None,
                group_keep: None,
                sha256: None,
                copy_identity: None,
                scan_identity: None,
                entry: None,
                dev_candidate: None,
            });
        }
    }
    let source = if wants_bundle {
        "app_uninstall"
    } else {
        "app_related_files"
    };
    let title = if wants_bundle {
        format!("卸载 {}", app.name)
    } else {
        format!("清理 {} 的相关文件", app.name)
    };
    let mut notes = vec![
        "所选内容将移入 MuxLayer 隔离区（同卷移动，不会立即释放空间），未清空前可恢复".to_string(),
        "未选中的个人数据、偏好与共享容器将保留；系统级路径与钥匙串永不处理".to_string(),
    ];
    if app.official_uninstall {
        notes.push(
            "该应用包含特殊后台组件；即使清理相关文件，仍需使用官方卸载流程移除应用本体"
                .to_string(),
        );
    }
    create_file_plan(shared, source, &title, specs, notes)
}

/// Build a quarantine plan for explicitly selected leftover items. The
/// backend re-runs the leftover scan and maps ids to metadata; frontend
/// cannot submit arbitrary paths.
pub fn create_leftovers_plan(
    manager: &Arc<CleanupManager>,
    item_ids: Vec<String>,
) -> Result<FilePlanView, AppError> {
    let shared = &manager.shared;
    if item_ids.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "请先选择要清理的残留项"));
    }
    let snap = ensure_apps(shared)?;
    if shared.is_stale(snap.generation) {
        return Err(AppError::new(
            "PLAN_EXPIRED",
            "应用列表已过期，请刷新应用列表并重新扫描残留",
        ));
    }
    let policy = shared.try_policy_now()?;
    let installed = muxlayer_cleanup::app::installed_bundle_id_set(&snap.apps);
    let scan = scan_leftovers_with_inventory(shared, &installed, &policy);
    let mut specs: Vec<FilePlanItemSpec> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in &item_ids {
        if !seen.insert(id.clone()) {
            continue;
        }
        let item = scan
            .items
            .iter()
            .find(|i| &i.id == id)
            .ok_or_else(|| AppError::new("INVALID_INPUT", "包含未知的残留项，请重新扫描"))?;
        if item.system_level {
            return Err(AppError::new(
                "ADMIN_REQUIRED",
                "系统级残留需要管理员权限，本产品不会提权处理",
            ));
        }
        if item.protected || !item.selectable || !item.accessible {
            return Err(AppError::new(
                "INVALID_INPUT",
                format!("所选项受保护或不可访问：{}", item.label),
            ));
        }
        specs.push(FilePlanItemSpec {
            id: item.id.clone(),
            title: item.label.clone(),
            path: item.path.clone(),
            source: "leftovers".to_string(),
            rule_id: format!("leftover.{}.v1", item.category),
            category: item.category.clone(),
            risk: item.risk.clone(),
            tier: "D".to_string(),
            reason: item.reason.clone(),
            evidence: item.evidence.clone(),
            mode: "quarantine".to_string(),
            allow_system_paths: false,
            app_bundle_id: None,
            app_path: None,
            app_must_be_stopped: false,
            group_id: None,
            group_keep: None,
            sha256: None,
            copy_identity: None,
            scan_identity: None,
            entry: None,
            dev_candidate: None,
        });
    }
    let notes = vec![
        "残留项未找到对应已安装应用，但可能来自未挂载卷或被移动的应用；全部默认不选中，需逐项确认"
            .to_string(),
        "所选内容将移入隔离区（可恢复，不立即释放空间）；共享容器与系统级配置永不处理".to_string(),
    ];
    create_file_plan(shared, "leftovers", "清理已卸载应用残留", specs, notes)
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn app_info(path: &Path) -> AppInfo {
        AppInfo {
            id: "test.app".to_string(),
            name: "Test".to_string(),
            bundle_id: Some("com.example.test".to_string()),
            version: Some("1.0".to_string()),
            build_version: Some("1".to_string()),
            path: path.to_string_lossy().into_owned(),
            bundle_dir: path.to_string_lossy().into_owned(),
            is_system: false,
            is_self: false,
            is_running: false,
            running_known: true,
            size: muxlayer_cleanup::app::AppSize {
                allocated_bytes: 0,
                logical_bytes: 0,
                files: 0,
                size_known: false,
            },
            signed: None,
            team_id: None,
            signer: None,
            source: "test".to_string(),
            source_detail: None,
            last_used_ms: None,
            official_uninstall: false,
            official_reasons: vec![],
            incomplete_bundle: false,
            has_mas_receipt: false,
            sensitive: false,
            protected: false,
            protected_reason: None,
            blocked_reasons: vec![],
            uninstallable: false,
            batch_eligible: false,
            same_bundle_copies: vec![],
            evidence_state: ApplicationEvidenceState::Discovered,
        }
    }

    #[test]
    fn spotlight_cache_evidence_invalidates_on_upgrade_and_replacement() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = tmp.path().join("Test.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        let mut app = app_info(&bundle);
        let same = app_bundle_evidence(&app);
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(bundle.join("Contents/payload"), b"v1").unwrap();
        let modified = app_bundle_evidence(&app);
        assert_ne!(same, modified, "bundle content mtime/size must change evidence");

        let macos = bundle.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let binary = macos.join("Test");
        std::fs::write(&binary, b"binary-v1").unwrap();
        let before_nested = app_bundle_evidence(&app);
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(&binary, b"binary-v2-longer").unwrap();
        let nested_changed = app_bundle_evidence(&app);
        assert_ne!(
            before_nested, nested_changed,
            "in-place nested bundle binary replacement must invalidate cached mdls"
        );

        app.version = Some("2.0".to_string());
        let upgraded = app_bundle_evidence(&app);
        assert_ne!(modified, upgraded, "version upgrade must not reuse cached mdls");

        let moved = tmp.path().join("Other.app");
        std::fs::create_dir_all(&moved).unwrap();
        app.version = Some("1.0".to_string());
        app.build_version = Some("1".to_string());
        app.path = moved.to_string_lossy().into_owned();
        let moved_evidence = app_bundle_evidence(&app);
        assert_ne!(upgraded, moved_evidence, "moved bundle must not reuse cached mdls");
    }
}
