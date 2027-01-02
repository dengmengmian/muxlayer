//! Cleanup Center runtime manager: single-flight scans with cancellation and
//! throttled progress, plan registry, global single-execution lock, history
//! persistence and honest result views. All file-system mutations happen in
//! `muxlayer-cleanup`; this module only adapts Tauri + SQLite.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_specta::Event;

use muxlayer_cleanup::ecosystem::{
    allowlisted_global_tree_paths, resolve_global_cache_env, scan_global_caches,
};
use muxlayer_cleanup::execute::{execute_plan, ExecEvent, ExecuteOptions};
use muxlayer_cleanup::fs_safety::normalize_absolute;
use muxlayer_cleanup::plan::{
    create_plan, revalidate_candidate, CreatePlanInput, MetadataCache, PlanStore, RevalidateOptions,
};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::rustmod::is_verified_cargo_version;
use muxlayer_cleanup::inventory_source::InventorySource;
use muxlayer_cleanup::scan::{
    recompute_totals, scan_with_source, ScanOptions, ScanPartialEvent,
};
use muxlayer_index::db::IndexDb;
use muxlayer_index::incremental::ChangeSet;
use muxlayer_index::inventory_source::IndexInventorySource;
use muxlayer_cleanup::types::{
    AssetView, Candidate as DevCandidate, ExecProgress, ExecReport, ExecTotals, ItemOutcome,
    OutcomeStatus, Plan, PlanState, PlanView, Project, ProtectionRule, ScanProgress, ScanSnapshot,
    ScanState,
};
use muxlayer_cleanup::worktree_remove::MANAGED_QUERY_SENTINEL;

use crate::errors::AppError;

use super::events::{
    CleanupPlanFinished, CleanupPlanProgress, CleanupScanFinished, CleanupScanProgress,
};
use super::shared::{CleanupShared, OpGuard};
use super::store::{self, CleanupSettings, HistoryDetail, HistorySummary};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn to_json<T: Serialize>(value: &T) -> Result<String, AppError> {
    serde_json::to_string(value).map_err(|e| AppError::internal(format!("序列化失败：{e}")))
}

fn app_error_from_plan(err: muxlayer_cleanup::types::PlanError) -> AppError {
    AppError::new(err.code, err.message)
}

fn plan_status_str(status: PlanState) -> &'static str {
    match status {
        PlanState::Pending => "pending",
        PlanState::Running => "running",
        PlanState::Completed => "completed",
        PlanState::PartiallyCompleted => "partially_completed",
        PlanState::Cancelled => "cancelled",
        PlanState::Failed => "failed",
        PlanState::Expired => "expired",
        PlanState::RecoveryRequired => "recovery_required",
    }
}

fn scan_state_str(state: ScanState) -> &'static str {
    match state {
        ScanState::Running => "running",
        ScanState::Completed => "completed",
        ScanState::Cancelled => "cancelled",
        ScanState::Failed => "failed",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStatusView {
    pub scan_id: Option<String>,
    pub generation: u64,
    pub state: ScanState,
    pub phase: String,
    pub entries_scanned: u64,
    pub projects_found: u64,
    pub candidates_found: u64,
    pub permission_denied: u64,
    pub errors_total: u64,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub elapsed_ms: u64,
    pub incomplete: bool,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupSettingsView {
    pub dev_roots: Vec<String>,
    pub keep_days: u32,
    pub scan_concurrency: u32,
    pub plan_ttl_minutes: u32,
    pub large_file_threshold_mb: u32,
    pub duplicate_min_size_mb: u32,
    pub quarantine_auto_purge_days: u32,
    pub app_extra_dirs: Vec<String>,
    pub smart_scope_json: String,
    pub last_scan_at_ms: Option<i64>,
    pub last_scan_state: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupSettingsInput {
    pub keep_days: Option<u32>,
    pub scan_concurrency: Option<u32>,
    pub plan_ttl_minutes: Option<u32>,
    #[serde(default)]
    pub large_file_threshold_mb: Option<u32>,
    #[serde(default)]
    pub duplicate_min_size_mb: Option<u32>,
    #[serde(default)]
    pub quarantine_auto_purge_days: Option<u32>,
    #[serde(default)]
    pub app_extra_dirs: Option<Vec<String>>,
    #[serde(default)]
    pub smart_scope_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltinProtectionView {
    pub id: String,
    pub kind: String,
    pub value: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionsView {
    pub user: Vec<ProtectionRule>,
    pub builtin: Vec<BuiltinProtectionView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionResultView {
    pub plan_id: String,
    pub status: PlanState,
    pub started_at_ms: i64,
    pub finished_at_ms: i64,
    pub outcomes: Vec<ItemOutcome>,
    pub totals: ExecTotals,
    pub history_error: Option<String>,
    pub error_message: Option<String>,
}

/// Version of scan semantics; persisted snapshots from other versions are
/// shown as stale historical data and require a fresh scan.
pub const CLEANUP_SCANNER_VERSION: &str = "r2.1-1";

fn rules_fingerprint(rules: &[ProtectionRule], keep_days: u32) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in format!("keep_days={keep_days};").as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    if let Ok(raw) = serde_json::to_string(rules) {
        for b in raw.as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    format!("{h:016x}")
}

#[derive(Default)]
struct PartialScanState {
    scan_id: String,
    generation: u64,
    phase: String,
    projects: BTreeMap<String, Project>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DevSummary {
    pub loaded: bool,
    pub stale: bool,
    pub state: String,
    pub last_scan_at_ms: Option<i64>,
    pub project_count: u32,
    pub project_bytes: u64,
    /// Default-selectable, regenerable project/global cache bytes.
    pub recommended_bytes: u64,
    pub protected_projects: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanPartialView {
    pub scan_id: String,
    pub generation: u64,
    pub phase: String,
    pub projects: Vec<Project>,
}

struct ActiveScan {
    scan_id: String,
    generation: u64,
    cancel: Arc<AtomicBool>,
    partial: Arc<Mutex<PartialScanState>>,
}

#[derive(Clone)]
struct CurrentScan {
    snapshot: Arc<ScanSnapshot>,
    stale: bool,
    protection_revision: u64,
    configuration_revision: u64,
}

/// Resolved configuration for one development scan. Whole-disk default scans
/// derive their cleanup authorization from discovered projects, never `/`.
#[derive(Debug, Clone)]
struct DevScanPlan {
    roots: Vec<PathBuf>,
    authorized_roots: Option<Vec<PathBuf>>,
    discover_authorized: bool,
    rules: Vec<ProtectionRule>,
}

/// Object-level incremental project refresh: only projects whose dependency
/// closure was touched by the bounded ChangeSet are re-analysed; unaffected
/// projects/candidates/assets are reused from the previous snapshot.
#[derive(Clone)]
struct DevIncrementalPlan {
    snapshot: Arc<ScanSnapshot>,
    refresh_roots: Vec<PathBuf>,
    affected_ids: Vec<String>,
    reused_projects: u64,
}

fn marker_like_path(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    matches!(
        name,
        "Cargo.toml"
            | "Cargo.lock"
            | "package.json"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "pnpm-workspace.yaml"
            | "yarn.lock"
            | "pyproject.toml"
            | "requirements.txt"
            | "Pipfile"
            | "poetry.lock"
            | "Package.swift"
            | "go.mod"
            | "go.sum"
            | ".git"
            | ".gitmodules"
            | "rust-toolchain"
            | "rust-toolchain.toml"
    )
}

/// Compute the minimal project dependency closure affected by `changes`.
/// Returns None when a full developer scan is required (truncated changes,
/// new/deleted projects, shared global caches, unowned worktree changes or a
/// closure too large to be worth the bookkeeping).
fn plan_incremental_projects(
    snapshot: &ScanSnapshot,
    changes: &ChangeSet,
) -> Option<DevIncrementalPlan> {
    if changes.truncated || snapshot.projects.is_empty() {
        return None;
    }
    let projects = &snapshot.projects;
    let roots: Vec<&Path> = projects.iter().map(|p| Path::new(&p.path)).collect();
    let mut affected: HashSet<usize> = HashSet::new();
    let mut consider = |path: &Path| -> bool {
        let mut matched = false;
        for (i, root) in roots.iter().enumerate() {
            if path == *root || path.starts_with(root) || root.starts_with(path) {
                affected.insert(i);
                matched = true;
            }
        }
        if matched {
            return true;
        }
        // Changes inside a linked worktree or global cache (but not inside a
        // known project) require the complete analysis path.
        for w in &snapshot.worktrees {
            let wp = Path::new(&w.path);
            if !wp.as_os_str().is_empty() && (path == wp || path.starts_with(wp)) {
                return false;
            }
        }
        for g in &snapshot.global_caches {
            if g.path.is_empty() {
                continue;
            }
            let gp = Path::new(&g.path);
            if path == gp || path.starts_with(gp) {
                return false;
            }
        }
        // Unrelated user files outside every dev root do not affect results,
        // unless they look like a new project marker or directory.
        if marker_like_path(path) || path.extension().is_none() {
            return false;
        }
        true
    };
    let entries = changes
        .added_entries
        .iter()
        .chain(changes.removed_entries.iter())
        .chain(changes.updated_entries.iter());
    let mut saw_any = false;
    for entry in entries {
        saw_any = true;
        let p = PathBuf::from(&entry.path);
        if !consider(&p) {
            return None;
        }
    }
    for subtree in &changes.invalidated_subtrees {
        saw_any = true;
        if !consider(subtree) {
            return None;
        }
    }
    for dir in &changes.changed_directories {
        saw_any = true;
        if !consider(dir) {
            return None;
        }
    }
    if !saw_any || affected.is_empty() {
        return None;
    }
    // Workspace dependency closure: a change inside a workspace project
    // invalidates every member project under that workspace.
    loop {
        let workspaces: Vec<PathBuf> = affected
            .iter()
            .filter_map(|&i| {
                let p = &projects[i];
                p.is_workspace.then(|| PathBuf::from(&p.path))
            })
            .collect();
        if workspaces.is_empty() {
            break;
        }
        let mut added = false;
        for (i, p) in projects.iter().enumerate() {
            if affected.contains(&i) {
                continue;
            }
            let pp = Path::new(&p.path);
            if workspaces.iter().any(|w| pp != w && pp.starts_with(w)) {
                affected.insert(i);
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    let mut refresh: Vec<PathBuf> = affected
        .iter()
        .map(|&i| PathBuf::from(&projects[i].path))
        .collect();
    refresh.sort();
    refresh.dedup();
    refresh.sort_by_key(|p| p.components().count());
    let mut refresh_roots: Vec<PathBuf> = Vec::new();
    for p in refresh {
        if refresh_roots.iter().any(|r| p.starts_with(r)) {
            continue;
        }
        if !p.is_dir() {
            return None; // deleted/renamed project root: full scan
        }
        refresh_roots.push(p);
    }
    if refresh_roots.is_empty() {
        return None;
    }
    let reanalyzed = projects
        .iter()
        .filter(|p| {
            let pp = Path::new(&p.path);
            refresh_roots.iter().any(|r| pp == r || pp.starts_with(r))
        })
        .count();
    if reanalyzed == 0 || reanalyzed > 250 {
        return None;
    }
    let affected_ids: Vec<String> = affected
        .iter()
        .map(|&i| projects[i].id.clone())
        .collect();
    Some(DevIncrementalPlan {
        snapshot: Arc::new(snapshot.clone()),
        refresh_roots,
        affected_ids,
        reused_projects: projects.len().saturating_sub(reanalyzed) as u64,
    })
}

/// Scope of a local refresh; only the affected projects/repos/caches are
/// re-analysed and merged into the current snapshot.
#[derive(Debug, Clone)]
pub enum RefreshScope {
    Project(String),
    Repository(String),
    Root(String),
    GlobalCaches,
}

struct ExecutingState {
    plan_id: String,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct ManagerState {
    generation: u64,
    active_scan: Option<ActiveScan>,
    status: Option<ScanStatusView>,
    current: Option<CurrentScan>,
    plans: PlanStore,
    executing: Option<ExecutingState>,
    refreshing: bool,
    /// Incremented on every persisted settings / roots / protection change.
    /// A scan or refresh started before the change must not be committed as
    /// fresh when its epoch no longer matches.
    config_epoch: u64,
    results: HashMap<String, ExecutionResultView>,
}

pub struct CleanupManager {
    app: Option<AppHandle>,
    db: crate::storage::db::DbPool,
    extra_protected: Vec<PathBuf>,
    state: Mutex<ManagerState>,
    pub(crate) shared: Arc<CleanupShared>,
}

impl ManagerState {
    fn new() -> Self {
        Self {
            generation: 0,
            active_scan: None,
            status: None,
            current: None,
            plans: PlanStore::new(),
            executing: None,
            refreshing: false,
            config_epoch: 0,
            results: HashMap::new(),
        }
    }
}

impl CleanupManager {
    pub fn new(
        app: AppHandle,
        db: crate::storage::db::DbPool,
        app_data_dir: PathBuf,
    ) -> Result<Arc<Self>, AppError> {
        Self::new_with_app(Some(app), db, app_data_dir)
    }

    /// Headless production service used by benchmarks/integration tests. It
    /// owns the exact same coordinator, modules, index, settings and cleanup
    /// pipeline as the desktop app; only UI event emission is skipped.
    pub fn new_headless(
        db: crate::storage::db::DbPool,
        app_data_dir: PathBuf,
    ) -> Result<Arc<Self>, AppError> {
        Self::new_with_app(None, db, app_data_dir)
    }

    fn new_with_app(
        app: Option<AppHandle>,
        db: crate::storage::db::DbPool,
        app_data_dir: PathBuf,
    ) -> Result<Arc<Self>, AppError> {
        let mut extra_protected = Vec::new();
        if app_data_dir.is_absolute() {
            extra_protected.push(app_data_dir.clone());
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                extra_protected.push(dir.to_path_buf());
            }
        }
        let shared = Arc::new(CleanupShared::new(
            db.clone(),
            app_data_dir,
            extra_protected.clone(),
        ));
        let manager = Arc::new(Self {
            app,
            db,
            extra_protected,
            state: Mutex::new(ManagerState::new()),
            shared: shared.clone(),
        });
        manager.restore_persisted_snapshot();
        // Recover interrupted history records and reconcile quarantine from a
        // previous process. If the database is transiently unavailable, mark
        // recovery pending so the next history/quarantine/overview access
        // retries instead of leaving rows stuck until another restart.
        let mut recovery_ok = true;
        match manager.db.get() {
            Ok(conn) => {
                let finished = chrono::Utc::now().to_rfc3339();
                if let Err(e) = store::mark_interrupted_history(&conn, &finished) {
                    eprintln!(
                        "[cleanup] failed to mark interrupted history: {}",
                        e.message
                    );
                    recovery_ok = false;
                }
            }
            Err(e) => {
                eprintln!("[cleanup] database unavailable for history recovery: {e}");
                recovery_ok = false;
            }
        }
        if let Err(e) = super::fileplans::reconcile_quarantine(&shared) {
            eprintln!("[cleanup] quarantine reconcile failed: {}", e.message);
            recovery_ok = false;
        }
        shared
            .recovery_pending
            .store(!recovery_ok, Ordering::SeqCst);
        Ok(manager)
    }

    /// Shared runtime state accessor for headless benchmark/test harnesses.
    pub fn shared_state(&self) -> &Arc<CleanupShared> {
        &self.shared
    }

    pub(crate) fn app_handle(&self) -> Option<&AppHandle> {
        self.app.as_ref()
    }

    /// Retry startup recovery if it failed earlier (e.g. transient DB error).
    /// Serialized with file operations; skipped while a cleanup is running.
    pub fn retry_recovery_if_pending(&self) {
        if !self.shared.recovery_pending.load(Ordering::SeqCst) {
            return;
        }
        if self.shared.op_running.load(Ordering::SeqCst) {
            return;
        }
        let Ok(_guard) = super::shared::OpGuard::acquire(&self.shared) else {
            return;
        };
        let mut ok = true;
        let finished = chrono::Utc::now().to_rfc3339();
        match self.db.get() {
            Ok(conn) => {
                if let Err(e) = store::mark_interrupted_history(&conn, &finished) {
                    eprintln!(
                        "[cleanup] retry mark interrupted history failed: {}",
                        e.message
                    );
                    ok = false;
                }
            }
            Err(e) => {
                eprintln!("[cleanup] retry history recovery db unavailable: {e}");
                ok = false;
            }
        }
        if let Err(e) = super::fileplans::reconcile_quarantine(&self.shared) {
            eprintln!("[cleanup] retry quarantine reconcile failed: {}", e.message);
            ok = false;
        }
        if ok {
            self.shared.recovery_pending.store(false, Ordering::SeqCst);
        }
    }

    /// Restore the last completed scan view from SQLite as display-only
    /// historical data. It is marked stale (and unusable for planning) when
    /// the app version, dev roots or protection rules changed since saving.
    fn restore_persisted_snapshot(&self) {
        let Ok(conn) = self.conn() else {
            return;
        };
        let stored = match store::load_scan_snapshot(&conn) {
            Ok(Some(s)) => s,
            Ok(None) => return,
            Err(e) => {
                eprintln!(
                    "[cleanup] failed to load saved scan snapshot: {}",
                    e.message
                );
                return;
            }
        };
        let settings = store::load_settings(&conn).unwrap_or_default();
        let rules = store::list_protections(&conn).unwrap_or_default();
        let mut snapshot: ScanSnapshot = match serde_json::from_str(&stored.snapshot_json) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[cleanup] saved scan snapshot is unreadable: {e}");
                return;
            }
        };
        let roots_json = self.dev_scan_config_key(&settings);
        let valid = stored.scanner_version == CLEANUP_SCANNER_VERSION
            && stored.rules_fp == rules_fingerprint(&rules, settings.keep_days)
            && stored.roots_json == roots_json
            && snapshot.state == ScanState::Completed
            && stored.scan_id == snapshot.scan_id;
        // Whole-disk scans persist the discovered project/repository roots;
        // only legacy/explicit dev_roots configs replace them.
        if !settings.dev_roots.is_empty() || snapshot.authorized_roots.is_empty() {
            snapshot.authorized_roots = Self::authorized_roots(&settings.dev_roots);
        }
        snapshot.historical = true;
        snapshot.stale = !valid;
        let status = ScanStatusView {
            scan_id: Some(snapshot.scan_id.clone()),
            generation: snapshot.generation,
            state: ScanState::Completed,
            phase: if valid {
                "historical".to_string()
            } else {
                "historical_stale".to_string()
            },
            entries_scanned: snapshot
                .stats
                .entries_discovered
                .saturating_add(snapshot.stats.entries_sized),
            projects_found: snapshot.projects.len() as u64,
            candidates_found: snapshot
                .projects
                .iter()
                .map(|p| p.cleanable_count as u64)
                .sum::<u64>(),
            permission_denied: snapshot.errors.permission_denied,
            errors_total: snapshot.errors.permission_denied
                + snapshot.errors.not_found
                + snapshot.errors.other
                + snapshot.errors.metadata_failed,
            started_at_ms: snapshot.created_at_ms,
            finished_at_ms: Some(
                snapshot
                    .created_at_ms
                    .saturating_add(snapshot.duration_ms as i64),
            ),
            elapsed_ms: snapshot.duration_ms,
            incomplete: snapshot.incomplete,
            error_message: None,
        };
        let mut st = match self.state.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        st.generation = snapshot.generation;
        st.current = Some(CurrentScan {
            snapshot: Arc::new(snapshot),
            stale: !valid,
            protection_revision: 0,
            configuration_revision: 0,
        });
        st.status = Some(status);
    }

    fn persist_snapshot(
        &self,
        snapshot: &ScanSnapshot,
        settings: &CleanupSettings,
        rules: &[ProtectionRule],
    ) {
        let Ok(conn) = self.conn() else {
            return;
        };
        // Runs on the freshly completed scan snapshot (historical/stale false);
        // serializing the reference avoids cloning all backend-only units.
        let json = match serde_json::to_string(snapshot) {
            Ok(j) => j,
            Err(e) => {
                eprintln!("[cleanup] failed to serialize scan snapshot: {e}");
                return;
            }
        };
        let roots_json = self.dev_scan_config_key(settings);
        let fp = rules_fingerprint(rules, settings.keep_days);
        if let Err(e) = store::save_scan_snapshot(
            &conn,
            &json,
            &snapshot.scan_id,
            CLEANUP_SCANNER_VERSION,
            &fp,
            &roots_json,
        ) {
            eprintln!("[cleanup] failed to persist scan snapshot: {}", e.message);
        }
    }

    pub(crate) fn mark_dev_stale(&self) {
        if let Ok(mut st) = self.lock() {
            st.config_epoch = st.config_epoch.wrapping_add(1);
            if let Some(cur) = st.current.as_mut() {
                cur.stale = true;
            }
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, ManagerState>, AppError> {
        self.state
            .lock()
            .map_err(|_| AppError::internal("清理模块内部状态不可用"))
    }

    fn conn(
        &self,
    ) -> Result<r2d2::PooledConnection<r2d2_sqlite::SqliteConnectionManager>, AppError> {
        self.db
            .get()
            .map_err(|e| AppError::internal(format!("数据库连接失败：{e}")))
    }

    fn load_settings_and_rules(&self) -> Result<(CleanupSettings, Vec<ProtectionRule>), AppError> {
        let conn = self.conn()?;
        let settings = store::load_settings(&conn)?;
        let rules = store::list_protections(&conn)?;
        Ok((settings, rules))
    }

    fn build_policy(&self, rules: &[ProtectionRule]) -> ProtectionPolicy {
        ProtectionPolicy::new(rules, &self.extra_protected)
    }

    fn authorized_roots(dev_roots: &[String]) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        for raw in dev_roots {
            let Ok(norm) = normalize_absolute(Path::new(raw)) else {
                continue;
            };
            if !norm.is_dir() {
                continue;
            }
            let canon = std::fs::canonicalize(&norm).unwrap_or(norm);
            if !roots.contains(&canon) {
                roots.push(canon);
            }
        }
        roots.sort_by(|a, b| {
            a.components()
                .count()
                .cmp(&b.components().count())
                .then_with(|| a.cmp(b))
        });
        let mut kept: Vec<PathBuf> = Vec::new();
        for root in roots {
            let nested = kept.iter().any(|k| {
                root.components().count() >= k.components().count()
                    && root.components().zip(k.components()).all(|(a, b)| {
                        a.as_os_str()
                            .to_string_lossy()
                            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
                    })
            });
            if !nested {
                kept.push(root);
            }
        }
        kept
    }

    /// Active MuxLayer-managed agent task working directories. Reads only
    /// session metadata (cwd + agent, never prompts/messages). Returns a
    /// sentinel entry when the query succeeded so the scanner can distinguish
    /// "no managed tasks" from "agent state unknown".
    fn active_agent_tasks(&self) -> Vec<(PathBuf, String)> {
        let Ok(conn) = self.conn() else {
            return Vec::new();
        };
        let mut stmt = match conn.prepare(
            "SELECT DISTINCT s.cwd, s.agent FROM agent_sessions s
             JOIN agent_tasks t ON t.session_id = s.session_id
             WHERE t.status IN ('queued', 'running')",
        ) {
            Ok(stmt) => stmt,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }) {
            Ok(rows) => rows,
            Err(_) => return Vec::new(),
        };
        let mut out: Vec<(PathBuf, String)> = Vec::new();
        for row in rows.flatten() {
            let (cwd, agent) = row;
            let path = PathBuf::from(&cwd);
            if path.is_absolute() {
                out.push((path, agent));
            }
        }
        out.push((PathBuf::new(), MANAGED_QUERY_SENTINEL.to_string()));
        out
    }

    fn raw_env(&self) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
        std::env::vars_os().collect()
    }

    // -------- settings / roots / protections --------

    fn settings_view(&self, settings: CleanupSettings) -> Result<CleanupSettingsView, AppError> {
        let st = self.lock()?;
        let last_scan = st.status.as_ref().and_then(|s| {
            s.scan_id
                .as_ref()
                .map(|_| (s.started_at_ms, scan_state_str(s.state).to_string()))
        });
        Ok(CleanupSettingsView {
            dev_roots: settings.dev_roots,
            keep_days: settings.keep_days,
            scan_concurrency: settings.scan_concurrency,
            plan_ttl_minutes: settings.plan_ttl_minutes,
            large_file_threshold_mb: settings.large_file_threshold_mb,
            duplicate_min_size_mb: settings.duplicate_min_size_mb,
            quarantine_auto_purge_days: settings.quarantine_auto_purge_days,
            app_extra_dirs: settings.app_extra_dirs,
            smart_scope_json: settings.smart_scope_json,
            last_scan_at_ms: last_scan.as_ref().map(|(t, _)| *t),
            last_scan_state: last_scan.map(|(_, s)| s),
        })
    }

    pub fn dev_roots_get(&self) -> Result<Vec<String>, AppError> {
        Ok(self.load_settings_and_rules()?.0.dev_roots)
    }

    pub fn dev_roots_set(&self, roots: Vec<String>) -> Result<Vec<String>, AppError> {
        // Hold the manager lock across validation, persistence and stale-marking
        // so begin_execute cannot start with roots that are being replaced.
        let mut st = self.lock()?;
        if st.active_scan.is_some() || st.refreshing {
            return Err(AppError::new(
                "CLEANUP_SCAN_IN_PROGRESS",
                "扫描进行中，请等待完成或取消后再修改扫描范围",
            ));
        }
        if st.executing.is_some() {
            return Err(AppError::new(
                "CLEANUP_PLAN_ALREADY_STARTED",
                "清理执行中，请等待完成后再修改扫描范围",
            ));
        }
        if roots.len() > 32 {
            return Err(AppError::new("INVALID_INPUT", "开发目录数量过多"));
        }
        const FORBIDDEN: &[&str] = &[
            "/System",
            "/usr",
            "/Library",
            "/private/etc",
            "/etc",
            "/bin",
            "/sbin",
            "/dev",
            "/Applications",
        ];
        let mut normalized: Vec<PathBuf> = Vec::new();
        for raw in roots {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !super::scope_api::is_test_build() && super::scope_api::is_test_lab_path(trimmed) {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    "不能添加测试临时目录作为开发目录",
                ));
            }
            let path = normalize_absolute(Path::new(trimmed))
                .map_err(|m| AppError::new("INVALID_INPUT", m))?;
            if path == Path::new("/") {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    "不能添加磁盘根目录作为开发目录",
                ));
            }
            if !path.is_dir() {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    format!("目录不存在或不可访问：{}", path.display()),
                ));
            }
            let canon = std::fs::canonicalize(&path)
                .map_err(|_| AppError::new("INVALID_INPUT", "目录不存在或不可访问"))?;
            // Check the canonical real path, not only the user's spelling: a
            // symlink pointing at /System, /Applications or /usr/local must be
            // rejected before it is stored and scanned.
            for checked in [&path, &canon] {
                let lower = checked.to_string_lossy().to_ascii_lowercase();
                if checked == Path::new("/")
                    || FORBIDDEN
                        .iter()
                        .any(|f| lower == *f || lower.starts_with(&format!("{f}/")))
                {
                    return Err(AppError::new(
                        "INVALID_INPUT",
                        "不能添加系统目录作为开发目录",
                    ));
                }
            }
            if !normalized.contains(&canon) {
                normalized.push(canon);
            }
        }
        let (before_settings, _) = self.load_settings_and_rules()?;
        let before = before_settings.dev_roots.clone();
        let mut settings = before_settings;
        settings.dev_roots = normalized
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        {
            let conn = self.conn()?;
            store::save_dev_roots(&conn, &settings.dev_roots)?;
        }
        let effective = Self::authorized_roots(&settings.dev_roots);
        let effective_strings: Vec<String> = effective
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        if settings.dev_roots != before {
            // Any previously displayed scan no longer matches the configured scope.
            st.config_epoch = st.config_epoch.wrapping_add(1);
            if let Some(cur) = st.current.as_mut() {
                cur.stale = true;
            }
        }
        Ok(effective_strings)
    }

    pub fn settings_get(&self) -> Result<CleanupSettingsView, AppError> {
        let settings = self.load_settings_and_rules()?.0;
        self.settings_view(settings)
    }

    pub fn settings_set(
        &self,
        input: CleanupSettingsInput,
    ) -> Result<CleanupSettingsView, AppError> {
        let mut settings = self.load_settings_and_rules()?.0;
        let old_keep_days = settings.keep_days;
        if let Some(v) = input.keep_days {
            if v > 365 {
                return Err(AppError::new("INVALID_INPUT", "保留天数必须在 0–365 之间"));
            }
            settings.keep_days = v;
        }
        if let Some(v) = input.scan_concurrency {
            if !(1..=4).contains(&v) {
                return Err(AppError::new("INVALID_INPUT", "扫描并发必须在 1–4 之间"));
            }
            settings.scan_concurrency = v;
        }
        if let Some(v) = input.plan_ttl_minutes {
            if !(5..=60).contains(&v) {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    "计划有效期必须在 5–60 分钟之间",
                ));
            }
            settings.plan_ttl_minutes = v;
        }
        let old_scope = settings.smart_scope_json.clone();
        let old_extras = settings.app_extra_dirs.clone();
        let old_large_mb = settings.large_file_threshold_mb;
        let old_dupes_mb = settings.duplicate_min_size_mb;
        if let Some(v) = input.large_file_threshold_mb {
            if !(1..=102400).contains(&v) {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    "大文件阈值必须在 1–102400 MB 之间",
                ));
            }
            settings.large_file_threshold_mb = v;
        }
        if let Some(v) = input.duplicate_min_size_mb {
            if v > 102400 {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    "重复文件最小大小必须在 0–102400 MB 之间",
                ));
            }
            settings.duplicate_min_size_mb = v;
        }
        if let Some(v) = input.quarantine_auto_purge_days {
            if v != 0 {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    "隔离区永不自动清空；清空必须由用户在隔离区页面明确确认",
                ));
            }
            settings.quarantine_auto_purge_days = 0;
        }
        if let Some(dirs) = input.app_extra_dirs {
            if dirs.len() > 50 {
                return Err(AppError::new("INVALID_INPUT", "额外应用目录最多 50 个"));
            }
            let mut cleaned: Vec<String> = Vec::new();
            for d in dirs {
                let norm = normalize_absolute(Path::new(d.trim()))
                    .map_err(|m| AppError::new("INVALID_INPUT", m))?;
                let s = norm.to_string_lossy().into_owned();
                if !super::scope_api::is_test_build() && super::scope_api::is_test_lab_path(&s) {
                    return Err(AppError::new(
                        "INVALID_INPUT",
                        "不能添加测试临时目录作为应用目录",
                    ));
                }
                if !norm.is_dir() {
                    return Err(AppError::new(
                        "INVALID_INPUT",
                        format!("目录不存在或不可访问：{}", norm.display()),
                    ));
                }
                if !cleaned.contains(&s) {
                    cleaned.push(s);
                }
            }
            settings.app_extra_dirs = cleaned;
        }
        if let Some(scope) = input.smart_scope_json {
            if scope.len() > 2000 {
                return Err(AppError::new("INVALID_INPUT", "智能清理范围参数过长"));
            }
            if !scope.is_empty() {
                let parsed: muxlayer_cleanup::rules::SmartScope = serde_json::from_str(&scope)
                    .map_err(|_| AppError::new("INVALID_INPUT", "智能清理范围参数无效"))?;
                settings.smart_scope_json = serde_json::to_string(&parsed)
                    .map_err(|e| AppError::internal(format!("序列化失败：{e}")))?;
            }
        }
        {
            let conn = self.conn()?;
            store::save_settings(&conn, &settings)?;
        }
        let dev_affected = settings.keep_days != old_keep_days;
        if dev_affected
            || settings.smart_scope_json != old_scope
            || settings.app_extra_dirs != old_extras
            || settings.large_file_threshold_mb != old_large_mb
            || settings.duplicate_min_size_mb != old_dupes_mb
        {
            if let Ok(mut st) = self.lock() {
                st.config_epoch = st.config_epoch.wrapping_add(1);
                // Only settings that affect Developer results mark the dev
                // snapshot stale; threshold/smart-scope changes invalidate
                // only their own module (R9-095).
                if dev_affected {
                    if let Some(cur) = st.current.as_mut() {
                        cur.stale = true;
                    }
                }
            }
            self.shared.bump_generation();
        }
        self.settings_view(settings)
    }

    pub fn protections_list(&self) -> Result<ProtectionsView, AppError> {
        let user = self.load_settings_and_rules()?.1;
        let builtin = muxlayer_cleanup::protection::builtin_rules()
            .into_iter()
            .map(|r| BuiltinProtectionView {
                id: r.id.to_string(),
                kind: r.kind.to_string(),
                value: r.value.to_string(),
                note: r.note.to_string(),
            })
            .collect();
        Ok(ProtectionsView { user, builtin })
    }

    pub fn protections_add(
        &self,
        kind: &str,
        value: &str,
        note: Option<&str>,
    ) -> Result<ProtectionRule, AppError> {
        if matches!(kind, "path" | "exclude")
            && !super::scope_api::is_test_build()
            && super::scope_api::is_test_lab_path(value)
        {
            return Err(AppError::new(
                "INVALID_INPUT",
                "不能添加测试临时目录作为保护或排除规则",
            ));
        }
        let mut st = self.lock()?;
        if st.executing.is_some() || self.shared.op_running.load(Ordering::SeqCst) {
            return Err(AppError::new(
                "CLEANUP_PLAN_ALREADY_STARTED",
                "清理执行中，请等待完成后再修改保护规则",
            ));
        }
        let conn = self.conn()?;
        let rule = store::add_protection(&conn, kind, value, note)?;
        st.config_epoch = st.config_epoch.wrapping_add(1);
        if let Some(cur) = st.current.as_mut() {
            cur.stale = true;
        }
        self.shared.bump_generation();
        Ok(rule)
    }

    pub fn protections_remove(&self, id: &str) -> Result<(), AppError> {
        let mut st = self.lock()?;
        if st.executing.is_some() || self.shared.op_running.load(Ordering::SeqCst) {
            return Err(AppError::new(
                "CLEANUP_PLAN_ALREADY_STARTED",
                "清理执行中，请等待完成后再修改保护规则",
            ));
        }
        let conn = self.conn()?;
        store::remove_protection(&conn, id)?;
        st.config_epoch = st.config_epoch.wrapping_add(1);
        if let Some(cur) = st.current.as_mut() {
            cur.stale = true;
        }
        self.shared.bump_generation();
        Ok(())
    }

    // -------- scanning --------

    pub fn start_scan(self: &Arc<Self>) -> Result<String, AppError> {
        self.start_scan_with_resolved(None)
    }

    /// Start a development scan bound to the coordinator's resolved scope:
    /// the same roots and user exclusions apply as for the index/disk scan
    /// (R9-038), instead of re-reading a possibly stale saved scope setting.
    pub fn start_scan_with_resolved(
        self: &Arc<Self>,
        resolved: Option<&muxlayer_cleanup::scope::ResolvedScope>,
    ) -> Result<String, AppError> {
        self.start_scan_with_resolved_inner(resolved, None)
    }

    /// Coordinator entry: when the bounded incremental sync produced a clean
    /// ChangeSet, reuse unaffected projects and re-analyse only the affected
    /// dependency closure (A3.2 object-level project incrementality).
    pub fn start_scan_with_resolved_and_changes(
        self: &Arc<Self>,
        resolved: Option<&muxlayer_cleanup::scope::ResolvedScope>,
        changes: Option<&ChangeSet>,
    ) -> Result<String, AppError> {
        self.start_scan_with_resolved_inner(resolved, changes)
    }

    fn start_scan_with_resolved_inner(
        self: &Arc<Self>,
        resolved: Option<&muxlayer_cleanup::scope::ResolvedScope>,
        changes: Option<&ChangeSet>,
    ) -> Result<String, AppError> {
        let (settings, rules) = self.load_settings_and_rules()?;
        let plan = self.dev_scan_plan_with(&settings, rules.clone(), resolved)?;
        // Fail early when a persisted index exists but the resolved roots have
        // no published scope; never silently fall back to an independent walk.
        let _ = self.dev_inventory_source(&plan.roots)?;
        let scan_protection_revision =
            super::unified::current_protection_revision(&self.shared).unwrap_or(0);
        let scan_configuration_revision =
            super::unified::dev_configuration_revision(&self.shared).unwrap_or(0);
        let mut st = self.lock()?;
        if st.active_scan.is_some() || st.refreshing {
            return Err(AppError::new(
                "CLEANUP_SCAN_IN_PROGRESS",
                "已有扫描正在运行，请先取消或等待完成",
            ));
        }
        // Object-level plan: only trusted when the previous completed result
        // matches this exact scope and its protection/configuration revisions.
        let mut incremental_plan: Option<DevIncrementalPlan> = None;
        if let (Some(resolved_scope), Some(changes)) = (resolved, changes) {
            if let Some(cur) = st.current.as_ref() {
                if !cur.snapshot.historical
                    && cur.snapshot.state == ScanState::Completed
                    && cur.protection_revision == scan_protection_revision
                    && cur.configuration_revision == scan_configuration_revision
                {
                    let mut snap_roots: Vec<PathBuf> =
                        cur.snapshot.roots.iter().map(PathBuf::from).collect();
                    let mut want_roots: Vec<PathBuf> = resolved_scope
                        .roots
                        .iter()
                        .map(PathBuf::from)
                        .collect();
                    snap_roots.sort();
                    want_roots.sort();
                    if snap_roots == want_roots {
                        incremental_plan = plan_incremental_projects(&cur.snapshot, changes);
                    }
                }
            }
        }
        let config_epoch = st.config_epoch;
        st.generation = st.generation.wrapping_add(1).max(1);
        let generation = st.generation;
        let scan_id = uuid::Uuid::new_v4().to_string();
        let cancel = Arc::new(AtomicBool::new(false));
        let started = now_ms();
        let initial_phase = if incremental_plan.is_some() {
            "refreshing_projects"
        } else {
            "starting"
        };
        st.status = Some(ScanStatusView {
            scan_id: Some(scan_id.clone()),
            generation,
            state: ScanState::Running,
            phase: initial_phase.to_string(),
            entries_scanned: 0,
            projects_found: incremental_plan
                .as_ref()
                .map(|p| p.snapshot.projects.len() as u64)
                .unwrap_or(0),
            candidates_found: 0,
            permission_denied: 0,
            errors_total: 0,
            started_at_ms: started,
            finished_at_ms: None,
            elapsed_ms: 0,
            incomplete: false,
            error_message: None,
        });
        if let Some(cur) = st.current.as_mut() {
            cur.stale = true;
        }
        let initial_projects: BTreeMap<String, Project> = incremental_plan
            .as_ref()
            .map(|p| {
                p.snapshot
                    .projects
                    .iter()
                    .map(|proj| (proj.path.clone(), proj.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let partial = Arc::new(Mutex::new(PartialScanState {
            scan_id: scan_id.clone(),
            generation,
            phase: initial_phase.to_string(),
            projects: initial_projects,
        }));
        st.active_scan = Some(ActiveScan {
            scan_id: scan_id.clone(),
            generation,
            cancel: cancel.clone(),
            partial: partial.clone(),
        });
        drop(st);
        let manager = self.clone();
        let scan_id_for_task = scan_id.clone();
        tauri::async_runtime::spawn_blocking(move || {
            manager.run_scan(
                scan_id_for_task,
                generation,
                settings,
                plan,
                rules,
                cancel,
                partial,
                config_epoch,
                incremental_plan,
            );
        });
        Ok(scan_id)
    }

    /// Resolve the scan roots for a development scan. Explicit `dev_roots`
    /// remain a user-configured restriction; otherwise the unified ScanScope
    /// (default: Entire Mac) applies and authorization is derived from the
    /// discovered projects.
    fn dev_scan_plan_with(
        &self,
        settings: &CleanupSettings,
        rules: Vec<ProtectionRule>,
        resolved_override: Option<&muxlayer_cleanup::scope::ResolvedScope>,
    ) -> Result<DevScanPlan, AppError> {
        // When the unified coordinator supplies a resolved scope, it is the
        // single authority for roots and exclusions (legacy dev_roots does not
        // override it, otherwise excluded paths could leak into dev results).
        if resolved_override.is_none() && !settings.dev_roots.is_empty() {
            let roots = Self::authorized_roots(&settings.dev_roots);
            if roots.is_empty() {
                return Err(AppError::new("NOT_FOUND", "扫描范围为空，请重新配置并扫描"));
            }
            return Ok(DevScanPlan {
                roots: roots.clone(),
                authorized_roots: Some(roots),
                discover_authorized: false,
                rules,
            });
        }
        let resolved = match resolved_override {
            Some(r) => r.clone(),
            None => {
                let scope = super::scope_api::parse_scope(&settings.scan_scope_json)?;
                super::scope_api::resolve_for_shared(&self.shared, &scope)?
            }
        };
        let roots: Vec<PathBuf> = resolved.roots.iter().map(PathBuf::from).collect();
        if roots.is_empty() {
            return Err(AppError::new("NOT_FOUND", "扫描范围为空，请重新配置并扫描"));
        }
        let mut merged_rules = rules;
        for (i, ex) in resolved.exclusions.iter().enumerate() {
            merged_rules.push(ProtectionRule {
                id: format!("scope-exclude:{i}"),
                kind: "exclude".to_string(),
                value: ex.clone(),
                note: Some("扫描范围排除".to_string()),
            });
        }
        Ok(DevScanPlan {
            roots,
            authorized_roots: None,
            discover_authorized: true,
            rules: merged_rules,
        })
    }

    /// Stable key describing the effective development scan scope, used to
    /// mark persisted snapshots stale when settings change.
    pub(crate) fn dev_scan_config_key(&self, settings: &CleanupSettings) -> String {
        if !settings.dev_roots.is_empty() {
            return serde_json::to_string(&settings.dev_roots).unwrap_or_default();
        }
        let scope = super::scope_api::parse_scope(&settings.scan_scope_json)
            .unwrap_or_else(|_| muxlayer_cleanup::scope::ScanScope::entire_mac());
        match super::scope_api::resolve_for_shared(&self.shared, &scope) {
            Ok(resolved) => format!("scope:{}", resolved.fingerprint),
            Err(_) => "scope:unresolved".to_string(),
        }
    }

    /// Lightweight summary for the cleanup overview (no snapshot cloning).
    pub fn dev_summary(&self) -> DevSummary {
        let (state, last_scan_at_ms) = match self.state.lock() {
            Ok(st) => (
                st.status
                    .as_ref()
                    .map(|s| scan_state_str(s.state).to_string())
                    .unwrap_or_else(|| "idle".to_string()),
                st.status.as_ref().map(|s| s.started_at_ms),
            ),
            Err(_) => ("idle".to_string(), None),
        };
        let current = match self.state.lock() {
            Ok(st) => st.current.clone(),
            Err(_) => None,
        };
        let Some(current) = current else {
            return DevSummary {
                loaded: false,
                stale: false,
                state,
                last_scan_at_ms,
                ..DevSummary::default()
            };
        };
        let snap = &current.snapshot;
        let mut recommended: u64 = 0;
        for c in snap.candidates.values() {
            if c.default_selected {
                recommended = recommended.saturating_add(c.reclaimable_bytes);
            }
        }
        for a in snap.asset_candidates.values() {
            if a.cleanable && a.default_selected && a.scope == "project" {
                recommended = recommended.saturating_add(a.reclaimable_bytes);
            }
        }
        for g in &snap.global_caches {
            if g.cleanable && g.candidate_id.is_some() && !g.requires_network {
                recommended = recommended.saturating_add(g.reclaimable_bytes);
            }
        }
        DevSummary {
            loaded: snap.state == ScanState::Completed,
            stale: current.stale,
            state,
            last_scan_at_ms: last_scan_at_ms.or(Some(snap.created_at_ms)),
            project_count: snap.projects.len() as u32,
            project_bytes: snap.totals.total_bytes,
            recommended_bytes: recommended,
            protected_projects: snap.totals.protected_projects as u32,
        }
    }

    fn record_progress(
        &self,
        scan_id: &str,
        generation: u64,
        progress: &ScanProgress,
        elapsed_ms: u64,
    ) {
        if let Ok(mut st) = self.lock() {
            let matches = st
                .active_scan
                .as_ref()
                .map(|a| a.scan_id == scan_id && a.generation == generation)
                .unwrap_or(false);
            if !matches {
                return;
            }
            if let Some(status) = st.status.as_mut() {
                if status.scan_id.as_deref() == Some(scan_id) {
                    status.phase = progress.phase.to_string();
                    status.entries_scanned = progress.entries_scanned;
                    status.projects_found = progress.projects_found;
                    status.candidates_found = progress.candidates_found;
                    status.permission_denied = progress.permission_denied;
                    status.errors_total = progress.errors_total;
                    status.elapsed_ms = elapsed_ms;
                }
            }
            let partial = st.active_scan.as_ref().map(|a| a.partial.clone());
            drop(st);
            if let Some(partial) = partial {
                if let Ok(mut p) = partial.lock() {
                    p.phase = progress.phase.to_string();
                }
            }
        }
    }

    fn dev_inventory_source(&self, roots: &[PathBuf]) -> Result<Option<IndexInventorySource>, AppError> {
        let path = super::unified::index_db_path(&self.shared);
        if !path.exists() {
            return Err(AppError::new(
                "INVENTORY_NOT_READY",
                "共享清单尚未就绪，请先完成统一扫描",
            ));
        }
        let conn = IndexDb::open_reader(&path)
            .map_err(|e| AppError::internal(format!("无法读取共享清单索引：{e}")))?;
        let mut fps: Vec<String> = Vec::new();
        for root in roots {
            let scope = muxlayer_index::query::find_scope_by_root(&conn, root)
                .map_err(|e| AppError::internal(format!("无法读取共享清单范围：{e}")))?
                .ok_or_else(|| {
                    AppError::new("INVENTORY_NOT_READY", "共享清单尚未就绪，请先完成统一扫描")
                })?;
            if !fps.contains(&scope.scope_fingerprint) {
                fps.push(scope.scope_fingerprint);
            }
        }
        if fps.is_empty() {
            return Ok(None);
        }
        let protection_revision =
            super::unified::current_protection_revision(&self.shared)?;
        let configuration_revision =
            super::unified::dev_configuration_revision(&self.shared)?;
        IndexInventorySource::new_with_revisions(
            conn,
            &fps,
            protection_revision,
            configuration_revision,
        )
        .map(Some)
        .map_err(|e| AppError::internal(format!("无法固定共享清单读取版本：{e}")))
    }

    /// Re-analyse only the affected project dependency closure from a bounded
    /// ChangeSet and merge it over the previous completed snapshot. Returns the
    /// merged snapshot; never falls back to an independent filesystem walk.
    fn execute_incremental_projects(
        &self,
        plan: &DevIncrementalPlan,
        settings: &CleanupSettings,
        rules: &[ProtectionRule],
        cancel: &Arc<AtomicBool>,
        generation: u64,
    ) -> Result<ScanSnapshot, String> {
        let now = now_ms();
        let policy = self.build_policy(rules);
        let authorized = plan.snapshot.authorized_roots.clone();
        let protection_revision =
            super::unified::current_protection_revision(&self.shared).map_err(|e| e.message)?;
        let configuration_revision =
            super::unified::dev_configuration_revision(&self.shared).map_err(|e| e.message)?;
        let source = self
            .dev_inventory_source_for_paths(&plan.refresh_roots)
            .map_err(|e| format!("{}:{}", e.code, e.message))?
            .ok_or_else(|| "INVENTORY_NOT_READY:共享清单尚未就绪".to_string())?;
        let source_version = source.inventory_version();
        let options = ScanOptions {
            scan_id: uuid::Uuid::new_v4().to_string(),
            generation,
            roots: plan.refresh_roots.clone(),
            authorized_roots: Some(authorized.clone()),
            user_rules: rules.to_vec(),
            extra_protected: self.extra_protected.clone(),
            keep_days: settings.keep_days,
            now_ms: now,
            scan_concurrency: settings.scan_concurrency as usize,
            active_tasks: self.active_agent_tasks(),
            global_cache_env: None,
            discover_authorized_roots: false,
            home_dir: Some(self.shared.home.clone()),
        };
        let cancel_fn = || cancel.load(Ordering::Relaxed);
        let mut scoped = scan_with_source(
            &options,
            Some(&source as &dyn InventorySource),
            &cancel_fn,
            &mut |_| {},
            &mut |_| {},
        );
        if cancel.load(Ordering::Relaxed) || scoped.state == ScanState::Cancelled {
            return Err("SCAN_CANCELLED".to_string());
        }
        if scoped.state != ScanState::Completed {
            return Err("增量项目刷新未完成，请重试".to_string());
        }
        if let Some(version) = source_version.as_ref() {
            if !super::unified::verify_inventory_version_for_module(
                &self.shared,
                version,
                protection_revision,
                configuration_revision,
            ) {
                return Err("扫描期间共享清单版本已变化，请重新扫描".to_string());
            }
        }
        let reanalyzed = scoped.projects.len() as u64;
        scoped.stats.incremental_projects = true;
        scoped.stats.affected_projects = plan.affected_ids.len() as u64;
        scoped.stats.reanalyzed_projects = reanalyzed;
        scoped.stats.reused_projects = plan.reused_projects;
        scoped.stats.project_reuse_reason = Some("incremental_project_refresh".to_string());
        let label = format!("incremental-projects:{}", plan.refresh_roots.len());
        let scan_id = uuid::Uuid::new_v4().to_string();
        let merged = muxlayer_cleanup::scan::merge_scoped_refresh(
            plan.snapshot.as_ref(),
            &scoped,
            &plan.refresh_roots,
            "",
            false,
            &label,
            now,
            generation,
            &scan_id,
            &policy,
            &authorized,
        )
        .map_err(|code| {
            if code == "SCAN_CANCELLED" {
                "SCAN_CANCELLED".to_string()
            } else {
                "增量项目刷新未完成，请重试".to_string()
            }
        })?;
        Ok(merged)
    }

    /// Open a fixed-generation inventory source covering arbitrary paths
    /// inside already-indexed scopes (used by incremental project refresh and
    /// local refresh; no independent filesystem traversal).
    fn dev_inventory_source_for_paths(
        &self,
        roots: &[PathBuf],
    ) -> Result<Option<IndexInventorySource>, AppError> {
        let path = super::unified::index_db_path(&self.shared);
        if !path.exists() {
            return Err(AppError::new(
                "INVENTORY_NOT_READY",
                "共享清单尚未就绪，请先完成统一扫描",
            ));
        }
        let conn = IndexDb::open_reader(&path)
            .map_err(|e| AppError::internal(format!("无法读取共享清单索引：{e}")))?;
        let scopes = muxlayer_index::query::list_scopes(&conn)
            .map_err(|e| AppError::internal(format!("无法读取共享清单范围：{e}")))?;
        let mut fps: Vec<String> = Vec::new();
        for root in roots {
            let canon = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
            let found = scopes
                .iter()
                .filter(|s| {
                    canon == s.root_path
                        || canon.starts_with(&s.root_path)
                        || root == &s.root_path
                        || root.starts_with(&s.root_path)
                })
                .max_by_key(|s| s.root_path.components().count())
                .ok_or_else(|| {
                    AppError::new(
                        "INVENTORY_NOT_READY",
                        "共享清单范围未覆盖所选目录，请重新扫描",
                    )
                })?;
            if !fps.contains(&found.scope_fingerprint) {
                fps.push(found.scope_fingerprint.clone());
            }
        }
        if fps.is_empty() {
            return Ok(None);
        }
        let protection_revision =
            super::unified::current_protection_revision(&self.shared)?;
        let configuration_revision =
            super::unified::dev_configuration_revision(&self.shared)?;
        IndexInventorySource::new_with_revisions(
            conn,
            &fps,
            protection_revision,
            configuration_revision,
        )
        .map(Some)
        .map_err(|e| AppError::internal(format!("无法固定共享清单读取版本：{e}")))
    }

    #[allow(clippy::too_many_arguments)]
    fn run_scan(
        self: Arc<Self>,
        scan_id: String,
        generation: u64,
        settings: CleanupSettings,
        plan: DevScanPlan,
        rules: Vec<ProtectionRule>,
        cancel: Arc<AtomicBool>,
        partial: Arc<Mutex<PartialScanState>>,
        config_epoch: u64,
        incremental: Option<DevIncrementalPlan>,
    ) {
        let started = Instant::now();
        let _proc_guard = muxlayer_cleanup::proc::ProcessContextGuard::new(
            muxlayer_cleanup::proc::ProcessContext {
                scan_id: Some(scan_id.clone()),
                job_id: Some(scan_id.clone()),
                phase: "developer_scan".to_string(),
                reason: "developer_scan".to_string(),
                ..Default::default()
            },
        );
        let scan_protection_revision =
            super::unified::current_protection_revision(&self.shared).unwrap_or(0);
        let scan_configuration_revision =
            super::unified::dev_configuration_revision(&self.shared).unwrap_or(0);
        let roots: Vec<PathBuf> = plan.roots.clone();
        let raw_env = self.raw_env();
        let cancel_flag_env = cancel.clone();
        let global_cache_env = Some(resolve_global_cache_env(&raw_env, &|| {
            cancel_flag_env.load(Ordering::Relaxed)
        }));
        let active_tasks = self.active_agent_tasks();
        let options = ScanOptions {
            scan_id: scan_id.clone(),
            generation,
            roots,
            authorized_roots: plan.authorized_roots.clone(),
            user_rules: plan.rules.clone(),
            extra_protected: self.extra_protected.clone(),
            keep_days: settings.keep_days,
            now_ms: now_ms(),
            scan_concurrency: settings.scan_concurrency as usize,
            active_tasks,
            global_cache_env,
            discover_authorized_roots: plan.discover_authorized,
            home_dir: Some(self.shared.home.clone()),
        };
        let index_source_res = self.dev_inventory_source(&options.roots);
        let source_error = index_source_res.as_ref().err().map(|e| e.message.clone());
        let index_source = index_source_res.ok().flatten();
        let inventory_version = index_source
            .as_ref()
            .and_then(|s| s.inventory_version());
        let cancel_for_cb = cancel.clone();
        let cancel_for_scan = cancel.clone();
        let manager = self.clone();
        let app = self.app.clone();
        let scan_id_cb = scan_id.clone();
        let mut last_emit = Instant::now() - Duration::from_secs(1);
        let mut progress = |p: ScanProgress| {
            if cancel_for_cb.load(Ordering::Relaxed) {
                return;
            }
            let elapsed = started.elapsed().as_millis() as u64;
            manager.record_progress(&scan_id_cb, generation, &p, elapsed);
            if last_emit.elapsed() >= Duration::from_millis(100) {
                last_emit = Instant::now();
                let payload = CleanupScanProgress {
                    job_id: scan_id_cb.clone(),
                    scan_id: scan_id_cb.clone(),
                    generation,
                    phase: p.phase.to_string(),
                    entries_scanned: p.entries_scanned,
                    projects_found: p.projects_found.min(u32::MAX as u64) as u32,
                    candidates_found: p.candidates_found.min(u32::MAX as u64) as u32,
                    permission_denied: p.permission_denied,
                    errors_total: p.errors_total,
                    elapsed_ms: elapsed,
                };
                if let Some(app) = &app {
                    if let Err(e) = payload.emit(app) {
                        eprintln!("[cleanup] scan progress emit failed: {e}");
                    }
                }
            }
        };
        let partial_for_obs = partial.clone();
        let mut observer = |event: ScanPartialEvent| {
            if let Ok(mut p) = partial_for_obs.lock() {
                match event {
                    ScanPartialEvent::Skeleton(list) => {
                        p.projects.clear();
                        for project in list {
                            p.projects.insert(project.path.clone(), project);
                        }
                    }
                    ScanPartialEvent::ProjectReady(project) => {
                        p.projects.insert(project.path.clone(), *project);
                    }
                }
            }
        };
        let incremental_result: Option<(ScanState, Option<ScanSnapshot>, Option<String>)> =
            if let Some(inc) = incremental {
                let cancel_inc = cancel.clone();
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    self.execute_incremental_projects(
                        &inc,
                        &settings,
                        &rules,
                        &cancel_inc,
                        generation,
                    )
                }));
                Some(match res {
                    Ok(Ok(snapshot)) => (ScanState::Completed, Some(snapshot), None),
                    Ok(Err(msg)) => {
                        if cancel.load(Ordering::Relaxed) {
                            (ScanState::Cancelled, None, None)
                        } else {
                            (ScanState::Failed, None, Some(msg))
                        }
                    }
                    Err(_) => (
                        ScanState::Failed,
                        None,
                        Some("增量项目刷新发生内部错误，请重试".to_string()),
                    ),
                })
            } else {
                None
            };
        let outcome = if incremental_result.is_some() {
            None
        } else if let Some(err) = source_error.clone() {
            eprintln!("[cleanup] developer inventory unavailable: {err}");
            None
        } else {
            Some(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let source_ref = index_source.as_ref().map(|s| s as &dyn InventorySource);
                scan_with_source(
                    &options,
                    source_ref,
                    &move || cancel_for_scan.load(Ordering::Relaxed),
                    &mut progress,
                    &mut observer,
                )
            })))
        };
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let finished_ms = now_ms();
        let version_changed = inventory_version
            .as_ref()
            .map(|v| {
                !super::unified::verify_inventory_version_for_module(
                    &self.shared,
                    v,
                    scan_protection_revision,
                    scan_configuration_revision,
                )
            })
            .unwrap_or(false);

        let (state, snapshot, error_message) = if let Some(result) = incremental_result {
            if version_changed {
                (
                    ScanState::Failed,
                    None,
                    Some("扫描期间共享清单版本已变化，请重新扫描".to_string()),
                )
            } else {
                result
            }
        } else if let Some(err) = source_error {
            (ScanState::Failed, None, Some(err))
        } else {
            match outcome.unwrap_or(Err(Box::new(()))) {
                Ok(_snapshot) if version_changed => (
                    ScanState::Failed,
                    None,
                    Some("扫描期间共享清单版本已变化，请重新扫描".to_string()),
                ),
                Ok(snapshot) => (snapshot.state, Some(snapshot), None),
                Err(_) => (
                    ScanState::Failed,
                    None,
                    Some("扫描任务发生内部错误，请重试".to_string()),
                ),
            }
        };
        if std::env::var_os("MUXLAYER_SCAN_TIMING").is_some() {
            if let Some(snap) = snapshot.as_ref() {
                eprintln!(
                    "[scan-timing] discovery={} sizing={} analysis={} worktrees={} global={} metadata={} total={} projects={} rust={} entries_disc={} entries_sized={}",
                    snap.stats.discovery_ms,
                    snap.stats.sizing_ms,
                    snap.stats.analysis_ms,
                    snap.stats.worktrees_ms,
                    snap.stats.global_ms,
                    snap.stats.metadata_ms,
                    snap.stats.total_ms,
                    snap.projects.len(),
                    snap.stats.rust_projects,
                    snap.stats.entries_discovered,
                    snap.stats.entries_sized,
                );
            }
        }
        let projects = snapshot
            .as_ref()
            .map(|s| s.projects.len() as u32)
            .unwrap_or(0);
        let candidates = snapshot
            .as_ref()
            .map(|s| s.candidates.len() as u32)
            .unwrap_or(0);
        let incomplete = snapshot.as_ref().map(|s| s.incomplete).unwrap_or(true);
        let permission_denied = snapshot
            .as_ref()
            .map(|s| s.errors.permission_denied)
            .unwrap_or(0);
        let errors_total = snapshot
            .as_ref()
            .map(|s| {
                s.errors.permission_denied
                    + s.errors.not_found
                    + s.errors.other
                    + s.errors.metadata_failed
            })
            .unwrap_or(0);

        let mut finished_ok = false;
        let mut pending_persist: Option<Arc<ScanSnapshot>> = None;
        if let Ok(mut st) = self.lock() {
            let matches = st
                .active_scan
                .as_ref()
                .map(|a| a.scan_id == scan_id && a.generation == generation)
                .unwrap_or(false);
            if matches {
                st.active_scan = None;
                let previous_entries = st.status.as_ref().map(|s| s.entries_scanned).unwrap_or(0);
                let started_at_ms = st
                    .status
                    .as_ref()
                    .map(|s| s.started_at_ms)
                    .unwrap_or(finished_ms);
                st.status = Some(ScanStatusView {
                    scan_id: Some(scan_id.clone()),
                    generation,
                    state,
                    phase: if state == ScanState::Completed {
                        "done".to_string()
                    } else if state == ScanState::Cancelled {
                        "cancelled".to_string()
                    } else {
                        "failed".to_string()
                    },
                    entries_scanned: previous_entries,
                    projects_found: projects as u64,
                    candidates_found: candidates as u64,
                    permission_denied,
                    errors_total,
                    started_at_ms,
                    finished_at_ms: Some(finished_ms),
                    elapsed_ms,
                    incomplete,
                    error_message: error_message.clone(),
                });
                if state == ScanState::Completed {
                    if let Some(snapshot) = snapshot {
                        // If settings / roots / protections changed while the
                        // scan was running, the result was produced with the
                        // old configuration and must not be presented as fresh.
                        let config_stale = st.config_epoch != config_epoch;
                        let snapshot = Arc::new(snapshot);
                        pending_persist = Some(snapshot.clone());
                        st.current = Some(CurrentScan {
                            snapshot,
                            stale: config_stale,
                            protection_revision: scan_protection_revision,
                            configuration_revision: scan_configuration_revision,
                        });
                    }
                }
                finished_ok = true;
            }
        }
        // Serialize and write SQLite OUTSIDE the manager state lock so large
        // snapshots never block status/plan/refresh commands.
        if let Some(snapshot) = pending_persist {
            self.persist_snapshot(&snapshot, &settings, &rules);
        }
        if finished_ok {
            let payload = CleanupScanFinished {
                job_id: scan_id.clone(),
                scan_id,
                generation,
                state: scan_state_str(state).to_string(),
                projects,
                candidates,
                incomplete,
                permission_denied,
                errors_total,
                elapsed_ms,
                error_message,
            };
            if let Some(app) = &self.app {
                if let Err(e) = payload.emit(app) {
                    eprintln!("[cleanup] scan finish emit failed: {e}");
                }
            }
        }
    }

    pub fn cancel_scan(&self, scan_id: Option<&str>) -> Result<bool, AppError> {
        let st = self.lock()?;
        let Some(active) = st.active_scan.as_ref() else {
            return Err(AppError::new("NOT_FOUND", "没有正在运行的扫描"));
        };
        if let Some(expected) = scan_id {
            if active.scan_id != expected {
                return Err(AppError::new("NOT_FOUND", "扫描任务不存在或已结束"));
            }
        }
        active.cancel.store(true, Ordering::Relaxed);
        Ok(true)
    }

    pub fn scan_status(&self) -> Result<Option<ScanStatusView>, AppError> {
        Ok(self.lock()?.status.clone())
    }

    /// True when the stored development scan result is a completed, current
    /// snapshot that a no-change unified scan may reuse without re-analysing
    /// projects. Any config/generation change marks it stale first.
    pub fn dev_scan_reusable(&self) -> bool {
        let Ok(st) = self.state.lock() else {
            return false;
        };
        if st.active_scan.is_some() || st.refreshing {
            return false;
        }
        let Some(current) = st.current.as_ref() else {
            return false;
        };
        let Some(status) = st.status.as_ref() else {
            return false;
        };
        !current.stale && status.state == ScanState::Completed
    }

    /// Scope-bound variant (R9-067): a completed dev result is reusable only
    /// when its scanned root set equals the coordinator's resolved roots.
    pub fn dev_scan_reusable_for(
        &self,
        resolved: &muxlayer_cleanup::scope::ResolvedScope,
    ) -> bool {
        if !self.dev_scan_reusable() {
            return false;
        }
        let Ok(st) = self.state.lock() else {
            return false;
        };
        let Some(current) = st.current.as_ref() else {
            return false;
        };
        // Any runtime index recovery invalidates cached developer results.
        if let Ok(recovery) = self.shared.index_recovery.lock() {
            if recovery.last_at_ms.unwrap_or(0) > current.snapshot.created_at_ms {
                return false;
            }
        }
        let mut snap_roots: Vec<std::path::PathBuf> = current
            .snapshot
            .roots
            .iter()
            .map(std::path::PathBuf::from)
            .collect();
        let mut want_roots: Vec<std::path::PathBuf> =
            resolved.roots.iter().map(std::path::PathBuf::from).collect();
        snap_roots.sort();
        want_roots.sort();
        snap_roots == want_roots
    }

    /// True when the cached dev result matches the current configuration and
    /// protection revisions and resolved scope (generation may have advanced
    /// for unrelated file changes).
    pub fn dev_cache_matches_scope(
        &self,
        resolved: &muxlayer_cleanup::scope::ResolvedScope,
        protection_revision: u64,
        configuration_revision: u64,
    ) -> bool {
        if !self.dev_scan_reusable_for(resolved) {
            return false;
        }
        let Ok(st) = self.state.lock() else {
            return false;
        };
        st.current
            .as_ref()
            .map(|c| {
                !c.stale
                    && c.protection_revision == protection_revision
                    && c.configuration_revision == configuration_revision
            })
            .unwrap_or(false)
    }

    /// True when any changed path could affect developer project discovery,
    /// project sizing, assets, candidates or Git/worktree analysis. Used to
    /// skip the developer module for unrelated file changes (R9-091).
    pub fn dev_changes_affect(
        &self,
        changes: &muxlayer_index::incremental::ChangeSet,
    ) -> bool {
        if changes.truncated {
            return true;
        }
        let st = match self.state.lock() {
            Ok(s) => s,
            Err(_) => return true,
        };
        let Some(current) = st.current.as_ref() else {
            return true;
        };
        let snapshot = &current.snapshot;
        let project_roots: Vec<PathBuf> = snapshot
            .projects
            .iter()
            .map(|p| PathBuf::from(&p.path))
            .collect();
        let worktree_roots: Vec<PathBuf> = snapshot
            .worktrees
            .iter()
            .map(|w| PathBuf::from(&w.path))
            .collect();
        let global_roots: Vec<PathBuf> = snapshot
            .global_caches
            .iter()
            .map(|g| PathBuf::from(&g.path))
            .filter(|p| !p.as_os_str().is_empty())
            .collect();
        let all_roots: Vec<&PathBuf> = project_roots
            .iter()
            .chain(worktree_roots.iter())
            .chain(global_roots.iter())
            .collect();
        // A changed path affects a Developer input when it is inside (or is)
        // one of the cached project/worktree/global-cache roots. An ancestor
        // directory's metadata update (for example $HOME or /Users) does NOT
        // change the contents of every descendant project; only deleted
        // subtrees are checked against overlap (handled below).
        let inside = |path: &Path| {
            all_roots
                .iter()
                .any(|root| !root.as_os_str().is_empty() && (path == root.as_path() || path.starts_with(root)))
        };
        let overlaps = |path: &Path| {
            all_roots.iter().any(|root| {
                !root.as_os_str().is_empty()
                    && (path == root.as_path()
                        || path.starts_with(root)
                        || root.starts_with(path))
            })
        };
        for subtree in &changes.invalidated_subtrees {
            if overlaps(subtree) {
                return true;
            }
        }
        let marker_names = [
            "Cargo.toml",
            "Cargo.lock",
            "package.json",
            "package-lock.json",
            "npm-shrinkwrap.json",
            "pnpm-lock.yaml",
            "pnpm-workspace.yaml",
            "yarn.lock",
            "pyproject.toml",
            "requirements.txt",
            "Pipfile",
            "poetry.lock",
            "Package.swift",
            "go.mod",
            "go.sum",
            ".git",
            ".gitmodules",
            "rust-toolchain",
            "rust-toolchain.toml",
        ];
        let entries = changes
            .added_entries
            .iter()
            .chain(changes.removed_entries.iter())
            .chain(changes.updated_entries.iter());
        for entry in entries {
            let path = PathBuf::from(&entry.path);
            if entry.kind != "file" {
                if entry.kind == "dir" {
                    if entry.change == "added" {
                        continue;
                    }
                    // Metadata update of an ancestor directory (e.g. $HOME)
                    // does not change descendant project data; an update of a
                    // directory inside/equal to a dev root does.
                    if entry.change == "updated" {
                        if inside(&path) {
                            return true;
                        }
                        continue;
                    }
                    // A renamed/moved or removed ancestor can invalidate the
                    // cached project path even without an invalidated subtree
                    // (renames keep the subtree alive). Any overlap with a dev
                    // root is therefore conservative and must re-run Developer.
                    if overlaps(&path) {
                        return true;
                    }
                    if entry.change == "removed" {
                        let covered = changes
                            .invalidated_subtrees
                            .iter()
                            .any(|s| path == *s || path.starts_with(s) || s.starts_with(&path));
                        if covered {
                            continue;
                        }
                    }
                    continue;
                }
                return true;
            }
            if path
                .components()
                .any(|c| c.as_os_str().to_string_lossy() == ".git")
            {
                return true;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if marker_names.iter().any(|m| name.eq_ignore_ascii_case(m)) {
                    return true;
                }
            }
            if inside(&path) {
                return true;
            }
        }
        false
    }

    /// Current completed developer snapshot (shared Arc) for read-only
    /// consumers such as the global candidate registry.
    pub fn current_snapshot(&self) -> Option<Arc<ScanSnapshot>> {
        let st = self.state.lock().ok()?;
        if st.active_scan.is_some() || st.refreshing {
            return None;
        }
        st.current
            .as_ref()
            .filter(|c| !c.stale)
            .map(|c| Arc::clone(&c.snapshot))
    }

    pub fn scan_result_json(&self) -> Result<String, AppError> {
        let current = {
            let st = self.lock()?;
            if st.active_scan.is_some() {
                return Err(AppError::new(
                    "CLEANUP_SCAN_IN_PROGRESS",
                    "扫描尚未完成，请等待完成",
                ));
            }
            st.current.clone()
        };
        let Some(current) = current else {
            let st = self.lock()?;
            if st
                .status
                .as_ref()
                .map(|s| s.state == ScanState::Cancelled)
                .unwrap_or(false)
            {
                return Err(AppError::new("SCAN_CANCELLED", "扫描已取消，请重新扫描"));
            }
            return Err(AppError::new("NOT_FOUND", "尚无扫描结果，请先扫描开发项目"));
        };
        // Historical / stale snapshots are returned for display with explicit
        // flags; planning and execution reject them.
        let view = current.snapshot.display_view(current.stale);
        to_json(&view)
    }

    /// Streaming view of the in-progress scan: discovered skeletons plus every
    /// project that finished analysis so far.
    pub fn scan_partial_json(&self) -> Result<String, AppError> {
        let partial = {
            let st = self.lock()?;
            st.active_scan.as_ref().map(|a| a.partial.clone())
        };
        let Some(partial) = partial else {
            return Err(AppError::new("NOT_FOUND", "没有正在运行的扫描"));
        };
        let p = partial
            .lock()
            .map_err(|_| AppError::internal("扫描进度状态不可用"))?;
        let view = ScanPartialView {
            scan_id: p.scan_id.clone(),
            generation: p.generation,
            phase: p.phase.clone(),
            projects: p.projects.values().cloned().collect(),
        };
        to_json(&view)
    }

    pub fn rust_probe_json(&self, project_id: &str) -> Result<String, AppError> {
        let current = self.lock()?.current.clone();
        let Some(current) = current else {
            return Err(AppError::new("NOT_FOUND", "尚无扫描结果"));
        };
        if current.stale && !current.snapshot.historical {
            return Err(AppError::new("PLAN_EXPIRED", "扫描结果已过期，请重新扫描"));
        }
        let project: Option<&Project> = current
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == project_id);
        let Some(project) = project else {
            return Err(AppError::new("NOT_FOUND", "项目不存在或已被移除"));
        };
        to_json(project)
    }

    // -------- plans --------

    pub fn create_plan(&self, selected_ids: Vec<String>) -> Result<PlanView, AppError> {
        let (settings, rules) = self.load_settings_and_rules()?;
        let (current, active, executing, refreshing) = {
            let st = self.lock()?;
            (
                st.current.clone(),
                st.active_scan.is_some(),
                st.executing.is_some(),
                st.refreshing,
            )
        };
        if active || refreshing {
            return Err(AppError::new(
                "CLEANUP_SCAN_IN_PROGRESS",
                "扫描或局部刷新进行中，请等待完成后再生成清理计划",
            ));
        }
        if executing {
            return Err(AppError::new(
                "CLEANUP_PLAN_ALREADY_STARTED",
                "已有清理任务正在执行，请等待完成",
            ));
        }
        let Some(current) = current else {
            return Err(AppError::new("NOT_FOUND", "尚无扫描结果，请先扫描开发项目"));
        };
        if current.snapshot.historical {
            return Err(AppError::new(
                "PLAN_EXPIRED",
                "历史快照仅用于查看，请重新扫描或局部刷新后再生成计划",
            ));
        }
        if current.stale {
            return Err(AppError::new(
                "PLAN_EXPIRED",
                "扫描结果已过期，请重新扫描后再生成计划",
            ));
        }
        let snapshot = current.snapshot.clone();
        if snapshot.state == ScanState::Cancelled {
            return Err(AppError::new("SCAN_CANCELLED", "扫描已取消，请重新扫描"));
        }
        if snapshot.state != ScanState::Completed {
            return Err(AppError::new("NOT_FOUND", "扫描结果不可用，请重新扫描"));
        }
        let policy = self.build_policy(&rules);
        let authorized_roots = if current.snapshot.authorized_roots.is_empty() {
            Self::authorized_roots(&settings.dev_roots)
        } else {
            current.snapshot.authorized_roots.clone()
        };
        if authorized_roots.is_empty() {
            return Err(AppError::new("NOT_FOUND", "扫描范围为空，请重新扫描"));
        }
        // Never trust only the scan-time snapshot: the active toolchain is
        // re-probed now and every Rust item records its own cargo version.
        let live_cargo_version = muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default();
        let live_cargo_verified =
            muxlayer_cleanup::rustmod::is_verified_cargo_version(&live_cargo_version);
        let cargo_verified = live_cargo_verified
            && snapshot
                .projects
                .iter()
                .filter_map(|p| p.rust.as_ref())
                .any(|r| r.cargo_version_verified);
        let raw_env = self.raw_env();
        let live_global_env = resolve_global_cache_env(&raw_env, &|| false);
        let allowed_global_trees = allowlisted_global_tree_paths(&live_global_env);
        let plan_id = uuid::Uuid::new_v4().to_string();
        let token = uuid::Uuid::new_v4().simple().to_string();
        let now = now_ms();
        let ttl_ms = i64::from(settings.plan_ttl_minutes) * 60_000;
        let plan = create_plan(&CreatePlanInput {
            plan_id: &plan_id,
            scan_id: &snapshot.scan_id,
            generation: snapshot.generation,
            confirm_token: &token,
            selected_ids: &selected_ids,
            candidates: &snapshot.candidates,
            asset_candidates: &snapshot.asset_candidates,
            worktrees: &snapshot.worktrees,
            policy: &policy,
            authorized_roots: &authorized_roots,
            now_ms: now,
            ttl_ms,
            cargo_verified,
            live_cargo_version: &live_cargo_version,
            allowed_global_trees: &allowed_global_trees,
            live_global_env: Some(&live_global_env),
        })
        .map_err(app_error_from_plan)?;
        let view = plan.to_view();
        {
            let mut st = self.lock()?;
            let still_valid = st.active_scan.is_none()
                && st.executing.is_none()
                && st
                    .current
                    .as_ref()
                    .map(|c| !c.stale && c.snapshot.scan_id == snapshot.scan_id)
                    .unwrap_or(false);
            if !still_valid {
                return Err(AppError::new(
                    "PLAN_EXPIRED",
                    "扫描结果已变化，请重新扫描后生成计划",
                ));
            }
            st.plans.insert(plan);
        }
        Ok(view)
    }

    /// Revalidate one developer candidate with the same live Cargo-lock,
    /// toolchain, git-tracked and authorization checks used by the developer
    /// plan pipeline. Called when a global cleanup plan is created and again
    /// immediately before quarantining that item.
    pub fn validate_global_dev_candidate(
        &self,
        candidate: &DevCandidate,
    ) -> Result<(), (String, String)> {
        let (settings, rules) = self
            .load_settings_and_rules()
            .map_err(|e| (e.code, e.message))?;
        let policy = self.build_policy(&rules);
        let authorized_roots = {
            let st = self.lock().map_err(|e| (e.code.clone(), e.message.clone()))?;
            let from_snapshot = st
                .current
                .as_ref()
                .map(|c| c.snapshot.authorized_roots.clone())
                .unwrap_or_default();
            if from_snapshot.is_empty() {
                Self::authorized_roots(&settings.dev_roots)
            } else {
                from_snapshot
            }
        };
        if authorized_roots.is_empty() {
            return Err((
                "PATH_NOT_ALLOWED".to_string(),
                "授权开发目录为空".to_string(),
            ));
        }
        let live_cargo_version = muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default();
        let live_cargo_verified =
            muxlayer_cleanup::rustmod::is_verified_cargo_version(&live_cargo_version);
        let raw_env = self.raw_env();
        let live_global_env = resolve_global_cache_env(&raw_env, &|| false);
        let allowed_global_trees = allowlisted_global_tree_paths(&live_global_env);
        let opts = RevalidateOptions {
            policy: &policy,
            authorized_roots: &authorized_roots,
            cargo_verified: live_cargo_verified,
            live_cargo_version: &live_cargo_version,
            allowed_global_trees: &allowed_global_trees,
            live_global_env: Some(&live_global_env),
            cancel: None,
        };
        let mut cache: MetadataCache = HashMap::new();
        revalidate_candidate(candidate, &opts, &mut cache)
            .map_err(|r| (r.code.to_string(), r.reason))
    }

    pub fn begin_execute(
        self: &Arc<Self>,
        plan_id: &str,
        confirm_token: &str,
    ) -> Result<bool, AppError> {
        let mut st = self.lock()?;
        if st.executing.is_some() {
            return Err(AppError::new(
                "CLEANUP_PLAN_ALREADY_STARTED",
                "已有清理任务正在执行，请等待完成",
            ));
        }
        if st.refreshing {
            return Err(AppError::new(
                "CLEANUP_SCAN_IN_PROGRESS",
                "局部刷新进行中，请等待完成后再执行清理",
            ));
        }
        // Cross-module single execution: file cleanup plans (R3–R6) share the
        // same guard so two plans can never mutate files concurrently.
        let op_guard = OpGuard::acquire(&self.shared)?;
        // Load live settings/protection rules while holding the same lock that
        // serializes protection/root mutations, so the execution policy cannot
        // miss a rule added just before confirmation.
        let (settings, rules) = self.load_settings_and_rules()?;
        let policy = self.build_policy(&rules);
        let current = st.current.clone();
        let snapshot_plan = st
            .plans
            .begin_execute(plan_id, confirm_token, now_ms())
            .map_err(app_error_from_plan)?;
        let Some(current) = current else {
            st.plans.finish(plan_id, PlanState::Expired);
            return Err(AppError::new(
                "PLAN_EXPIRED",
                "清理计划对应的扫描结果已失效，请重新扫描",
            ));
        };
        let authorized_roots = if current.snapshot.authorized_roots.is_empty() {
            Self::authorized_roots(&settings.dev_roots)
        } else {
            current.snapshot.authorized_roots.clone()
        };
        if current.stale
            || current.snapshot.historical
            || current.snapshot.scan_id != snapshot_plan.scan_id
            || current.snapshot.generation != snapshot_plan.generation
        {
            st.plans.finish(plan_id, PlanState::Expired);
            return Err(AppError::new(
                "PLAN_EXPIRED",
                "扫描结果已变化，请重新扫描后生成计划",
            ));
        }
        if authorized_roots.is_empty() {
            st.plans.finish(plan_id, PlanState::Expired);
            return Err(AppError::new(
                "PLAN_EXPIRED",
                "授权扫描范围为空，请重新配置并扫描",
            ));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        // Record execution intent before touching the file system. If history
        // cannot be written, refuse to start (no silent failure).
        match self.conn() {
            Ok(conn) => {
                let started = chrono::Utc::now().to_rfc3339();
                if let Err(e) = store::insert_history_running(&conn, &snapshot_plan, &started) {
                    st.plans.finish(plan_id, PlanState::Pending);
                    return Err(e);
                }
            }
            Err(e) => {
                st.plans.finish(plan_id, PlanState::Pending);
                return Err(e);
            }
        }
        st.executing = Some(ExecutingState {
            plan_id: plan_id.to_string(),
            cancel: cancel.clone(),
        });
        st.results.remove(plan_id);
        drop(st);
        let plan = snapshot_plan;
        let plan_id_owned = plan_id.to_string();
        let manager = self.clone();
        let shared_after = self.shared.clone();
        let started_ms = now_ms();
        if let Ok(mut cancel_slot) = self.shared.op_cancel.lock() {
            *cancel_slot = Some(cancel.clone());
        }
        tauri::async_runtime::spawn_blocking(move || {
            manager.run_execute(
                plan,
                plan_id_owned,
                policy,
                authorized_roots,
                cancel,
                started_ms,
            );
            drop(op_guard);
            if let Ok(mut cancel_slot) = shared_after.op_cancel.lock() {
                *cancel_slot = None;
            }
            shared_after.bump_generation();
        });
        Ok(true)
    }

    fn run_execute(
        self: Arc<Self>,
        plan: Plan,
        plan_id: String,
        policy: ProtectionPolicy,
        authorized_roots: Vec<PathBuf>,
        cancel: Arc<AtomicBool>,
        started_at_ms: i64,
    ) {
        let live_cargo_version = muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default();
        let live_cargo_verified =
            muxlayer_cleanup::rustmod::is_verified_cargo_version(&live_cargo_version);
        let has_rust_items = !plan.items.is_empty()
            || plan.asset_items.iter().any(|i| {
                i.candidate.kind == "rust_profile_artifacts"
                    || i.candidate.kind == "rust_build_artifacts"
            });
        let cargo_verified = !has_rust_items
            || (live_cargo_verified
                && plan
                    .items
                    .iter()
                    .all(|i| is_verified_cargo_version(&i.candidate.cargo_version))
                && plan
                    .asset_items
                    .iter()
                    .filter(|i| {
                        i.candidate.kind == "rust_profile_artifacts"
                            || i.candidate.kind == "rust_build_artifacts"
                    })
                    .all(|i| {
                        i.candidate
                            .cargo_version
                            .as_deref()
                            .map(is_verified_cargo_version)
                            .unwrap_or(false)
                    }));
        let cancel_flag = cancel.clone();
        let raw_env = self.raw_env();
        let live_global_env =
            resolve_global_cache_env(&raw_env, &|| cancel_flag.load(Ordering::Relaxed));
        let allowed_global_trees = allowlisted_global_tree_paths(&live_global_env);
        let active_tasks = self.active_agent_tasks();
        let app = self.app.clone();
        let mut last_emit = Instant::now() - Duration::from_secs(1);
        let mut progress = |p: ExecProgress| {
            if last_emit.elapsed() < Duration::from_millis(100) && p.done_items < p.total_items {
                return;
            }
            last_emit = Instant::now();
            let payload = CleanupPlanProgress {
                plan_id: p.plan_id.clone(),
                done_items: p.done_items.min(u32::MAX as usize) as u32,
                total_items: p.total_items.min(u32::MAX as usize) as u32,
                completed_items: p.completed_items.min(u32::MAX as usize) as u32,
                skipped_items: p.skipped_items.min(u32::MAX as usize) as u32,
                failed_items: p.failed_items.min(u32::MAX as usize) as u32,
                freed_bytes: p.freed_bytes,
                current_project: p.current_project,
                current_path: p.current_path,
            };
            if let Some(app) = &app {
                if let Err(e) = payload.emit(app) {
                    eprintln!("[cleanup] plan progress emit failed: {e}");
                }
            }
        };
        let cancel_fn = || cancel.load(Ordering::Relaxed);
        // Persist item intent/outcomes incrementally so a panic leaves accurate
        // per-item history and does not claim unknown items succeeded.
        let known_outcomes: Arc<Mutex<HashMap<usize, ItemOutcome>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let known_cb = known_outcomes.clone();
        let db = self.db.clone();
        let history_id = plan_id.clone();
        let mut events = |event: ExecEvent| match event {
            ExecEvent::Started(idx) => {
                if let Ok(conn) = db.get() {
                    if let Err(e) = store::mark_history_item_running(&conn, &history_id, idx) {
                        eprintln!("[cleanup] mark history item running failed: {}", e.message);
                    }
                }
            }
            ExecEvent::Outcome(idx, outcome) => {
                if let Ok(conn) = db.get() {
                    if let Err(e) =
                        store::update_history_item_outcome(&conn, &history_id, idx, &outcome)
                    {
                        eprintln!("[cleanup] update history item failed: {}", e.message);
                    }
                }
                if let Ok(mut map) = known_cb.lock() {
                    map.insert(idx, outcome);
                }
            }
        };
        let mut opts = ExecuteOptions {
            policy: &policy,
            authorized_roots: &authorized_roots,
            cancel: &cancel_fn,
            now_ms: started_at_ms,
            cargo_verified,
            live_cargo_version: &live_cargo_version,
            allowed_global_trees: &allowed_global_trees,
            live_global_env: Some(&live_global_env),
            active_tasks: &active_tasks,
            events: Some(&mut events),
            progress: &mut progress,
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execute_plan(&plan, &mut opts)
        }));
        let finished_at_ms = now_ms();
        let partial_map: HashMap<usize, ItemOutcome> =
            known_outcomes.lock().map(|m| m.clone()).unwrap_or_default();
        let view = match result {
            Ok(Ok(report)) => {
                self.finish_success(plan_id.clone(), report, started_at_ms, finished_at_ms)
            }
            Ok(Err(err)) => self.finish_failure(
                &plan,
                plan_id.clone(),
                &partial_map,
                err.code,
                err.message,
                started_at_ms,
                finished_at_ms,
                if err.code == "PLAN_EXPIRED" {
                    PlanState::Expired
                } else {
                    PlanState::Failed
                },
            ),
            Err(_) => self.finish_failure(
                &plan,
                plan_id.clone(),
                &partial_map,
                "INTERNAL",
                "清理执行发生内部错误并中断；已完成的逐项记录已保留，未确认对象标记为中断，请重新扫描核对"
                    .to_string(),
                started_at_ms,
                finished_at_ms,
                PlanState::RecoveryRequired,
            ),
        };
        let status = view.status;
        let totals = view.totals.clone();
        let history_error = view.history_error.clone();
        let error_message = view.error_message.clone();
        let completed_items = (totals.completed + totals.partially_completed) as u32;
        let failed_items = (totals.failed + totals.interrupted) as u32;
        {
            if let Ok(mut st) = self.lock() {
                st.plans.finish(&plan_id, status);
                st.executing = None;
                if let Some(cur) = st.current.as_mut() {
                    cur.stale = true;
                }
                st.results.insert(plan_id.clone(), view);
            }
        }
        let payload = CleanupPlanFinished {
            plan_id: plan_id.clone(),
            status: plan_status_str(status).to_string(),
            freed_bytes: totals.freed_bytes,
            skipped_bytes: totals.skipped_bytes,
            failed_bytes: totals.failed_bytes,
            completed_items,
            failed_items,
            cancelled: status == PlanState::Cancelled,
            history_id: plan_id,
            history_error,
            error_message,
        };
        if let Some(app) = &self.app {
            if let Err(e) = payload.emit(app) {
                eprintln!("[cleanup] plan finish emit failed: {e}");
            }
        }
    }

    fn interrupted_outcome(plan: &Plan, idx: usize) -> ItemOutcome {
        let item_kind;
        let candidate_id;
        let project_id;
        let project_name;
        let profile_label;
        let unit_path;
        let profile_dir;
        let planned_bytes;
        let allocated_bytes;
        let files_remaining;
        if idx < plan.items.len() {
            let c = &plan.items[idx].candidate;
            item_kind = "rust_incremental".to_string();
            candidate_id = c.id.clone();
            project_id = c.project_id.clone();
            project_name = c.project_name.clone();
            profile_label = c.profile_label.clone();
            unit_path = c.unit_path.clone();
            profile_dir = c.profile_dir.clone();
            planned_bytes = c.reclaimable_bytes;
            allocated_bytes = c.allocated_bytes;
            files_remaining = c.files;
        } else if idx < plan.items.len() + plan.asset_items.len() {
            let c = &plan.asset_items[idx - plan.items.len()].candidate;
            item_kind = c.kind.clone();
            candidate_id = c.id.clone();
            project_id = c.project_id.clone().unwrap_or_default();
            project_name = c.project_name.clone();
            profile_label = c
                .command_action
                .clone()
                .unwrap_or_else(|| c.ecosystem.clone());
            unit_path = c.path.clone();
            profile_dir = c.root.clone();
            planned_bytes = c.reclaimable_bytes;
            allocated_bytes = c.allocated_bytes;
            files_remaining = c.files;
        } else {
            let w = &plan.worktree_items[idx - plan.items.len() - plan.asset_items.len()];
            item_kind = if w.action == "prune" {
                "worktree_prune".to_string()
            } else {
                "worktree_remove".to_string()
            };
            candidate_id = if w.action == "prune" {
                format!("wtp:{}", w.worktree_id)
            } else {
                format!("wt:{}", w.worktree_id)
            };
            project_id = w.project_id.clone().unwrap_or_default();
            project_name = w.repo_name.clone();
            profile_label = w.name.clone();
            unit_path = w.path.clone();
            profile_dir = w.repo_root.clone();
            planned_bytes = w.reclaimable_bytes;
            allocated_bytes = w.total_bytes;
            files_remaining = 1;
        }
        ItemOutcome {
            candidate_id,
            project_id,
            project_name,
            item_kind,
            profile_label,
            triple: None,
            unit_path,
            profile_dir,
            status: OutcomeStatus::Interrupted,
            reason_code: Some("INTERRUPTED".to_string()),
            reason: Some("执行异常中断；实际结果未知，请重新扫描核对，不会自动重放".to_string()),
            freed_bytes: 0,
            planned_bytes,
            allocated_bytes,
            files_deleted: 0,
            files_remaining,
            shared_hardlink_bytes: 0,
        }
    }

    fn finish_success(
        &self,
        plan_id: String,
        report: ExecReport,
        started_at_ms: i64,
        finished_at_ms: i64,
    ) -> ExecutionResultView {
        let finished_rfc = chrono::Utc::now().to_rfc3339();
        let mut history_error = None;
        match self.conn() {
            Ok(conn) => {
                if let Err(e) = store::finish_history(&conn, &report, &finished_rfc) {
                    history_error = Some(format!("清理历史写入失败：{}", e.message));
                    eprintln!("[cleanup] finish_history failed: {}", e.message);
                }
            }
            Err(e) => {
                history_error = Some(format!("清理历史写入失败：{}", e.message));
            }
        }
        ExecutionResultView {
            plan_id,
            status: report.status,
            started_at_ms,
            finished_at_ms,
            outcomes: report.outcomes,
            totals: report.totals,
            history_error,
            error_message: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_failure(
        &self,
        plan: &Plan,
        plan_id: String,
        known: &HashMap<usize, ItemOutcome>,
        _code: &str,
        message: String,
        started_at_ms: i64,
        finished_at_ms: i64,
        status: PlanState,
    ) -> ExecutionResultView {
        let total = plan.total_item_count();
        let outcomes: Vec<ItemOutcome> = (0..total)
            .map(|idx| {
                known
                    .get(&idx)
                    .cloned()
                    .unwrap_or_else(|| Self::interrupted_outcome(plan, idx))
            })
            .collect();
        let mut totals = ExecTotals {
            total,
            processed: outcomes.len(),
            ..Default::default()
        };
        for o in &outcomes {
            match o.status {
                OutcomeStatus::Completed => totals.completed += 1,
                OutcomeStatus::PartiallyCompleted => totals.partially_completed += 1,
                OutcomeStatus::Skipped => totals.skipped += 1,
                OutcomeStatus::Blocked => totals.blocked += 1,
                OutcomeStatus::Failed => totals.failed += 1,
                OutcomeStatus::Cancelled => totals.cancelled += 1,
                OutcomeStatus::Interrupted => totals.interrupted += 1,
            }
            totals.freed_bytes = totals.freed_bytes.saturating_add(o.freed_bytes);
            totals.planned_bytes = totals.planned_bytes.saturating_add(o.planned_bytes);
            if matches!(o.status, OutcomeStatus::Failed | OutcomeStatus::Interrupted) {
                totals.failed_bytes = totals.failed_bytes.saturating_add(o.planned_bytes);
            }
        }
        let finished_rfc = chrono::Utc::now().to_rfc3339();
        let mut history_error = None;
        match self.conn() {
            Ok(conn) => {
                if let Err(e) = store::fail_history_with_outcomes(
                    &conn,
                    plan,
                    &outcomes,
                    status,
                    _code,
                    &message,
                    &finished_rfc,
                ) {
                    history_error = Some(format!("清理历史写入失败：{}", e.message));
                    eprintln!("[cleanup] fail history failed: {}", e.message);
                }
            }
            Err(e) => {
                history_error = Some(format!("清理历史写入失败：{}", e.message));
            }
        }
        ExecutionResultView {
            plan_id,
            status,
            started_at_ms,
            finished_at_ms,
            outcomes,
            totals,
            history_error,
            error_message: Some(message),
        }
    }

    pub fn cancel_plan(&self, plan_id: &str) -> Result<bool, AppError> {
        let mut st = self.lock()?;
        if let Some(exec) = st.executing.as_ref() {
            if exec.plan_id == plan_id {
                exec.cancel.store(true, Ordering::Relaxed);
                return Ok(true);
            }
        }
        if let Some(plan) = st.plans.get(plan_id) {
            if plan.state == PlanState::Pending {
                st.plans.finish(plan_id, PlanState::Cancelled);
                return Ok(true);
            }
        }
        Err(AppError::new("NOT_FOUND", "没有可取消的清理计划"))
    }

    pub fn plan_result(&self, plan_id: &str) -> Result<Option<ExecutionResultView>, AppError> {
        let st = self.lock()?;
        if let Some(view) = st.results.get(plan_id) {
            return Ok(Some(view.clone()));
        }
        if st.plans.get(plan_id).is_some() {
            return Ok(None);
        }
        Err(AppError::new("NOT_FOUND", "清理计划不存在或已失效"))
    }

    // -------- history / reveal --------

    pub fn history_list(&self, limit: Option<u32>) -> Result<Vec<HistorySummary>, AppError> {
        self.retry_recovery_if_pending();
        let conn = self.conn()?;
        store::list_history(&conn, limit.unwrap_or(100))
    }

    pub fn history_get(&self, id: &str) -> Result<HistoryDetail, AppError> {
        self.retry_recovery_if_pending();
        let conn = self.conn()?;
        store::history_detail(&conn, id)?
            .ok_or_else(|| AppError::new("NOT_FOUND", "历史记录不存在"))
    }

    pub fn reveal_in_finder(&self, path: &str) -> Result<bool, AppError> {
        let norm =
            normalize_absolute(Path::new(path)).map_err(|m| AppError::new("INVALID_INPUT", m))?;
        if !norm.exists() {
            return Err(AppError::new("NOT_FOUND", "路径不存在"));
        }
        let canon = std::fs::canonicalize(&norm).unwrap_or(norm);
        let settings = self.load_settings_and_rules()?.0;
        let snap_roots = self
            .state
            .lock()
            .ok()
            .and_then(|st| st.current.as_ref().map(|c| c.snapshot.authorized_roots.clone()))
            .unwrap_or_default();
        let roots = if snap_roots.is_empty() {
            Self::authorized_roots(&settings.dev_roots)
        } else {
            snap_roots
        };
        let allowed = roots.iter().any(|r| canon.starts_with(r));
        if !allowed {
            return Err(AppError::new("PROTECTED", "仅支持在已授权的开发目录中定位"));
        }
        super::platform::reveal_in_finder(&canon)?;
        Ok(true)
    }

    // -------- local refresh --------

    fn rebuild_asset_views(snapshot: &mut ScanSnapshot) {
        let mut assets: Vec<AssetView> = snapshot
            .asset_candidates
            .values()
            .map(|a| a.to_view())
            .collect();
        assets.sort_by(|a, b| {
            b.scope
                .cmp(&a.scope)
                .then_with(|| a.project_name.cmp(&b.project_name))
                .then_with(|| a.path.cmp(&b.path))
        });
        snapshot.assets = assets;
    }

    fn finalize_refresh(
        &self,
        merged: &mut ScanSnapshot,
        generation: u64,
        now: i64,
        scope_label: &str,
        policy: &ProtectionPolicy,
        authorized: &[PathBuf],
    ) {
        merged.scan_id = uuid::Uuid::new_v4().to_string();
        merged.generation = generation;
        merged.refreshed_at_ms = Some(now);
        merged.refresh_scope = Some(scope_label.to_string());
        // Global-cache refresh performs no timed scoped scan; never carry a
        // previous project/repo refresh timing into this scope.
        merged.refresh_stats = None;
        merged.refresh_duration_ms = None;
        merged.historical = false;
        merged.stale = false;
        merged.authorized_roots = authorized.to_vec();
        recompute_totals(merged, policy, authorized);
    }

    #[allow(clippy::too_many_arguments)]
    fn do_refresh(
        &self,
        scope: &RefreshScope,
        settings: &CleanupSettings,
        rules: &[ProtectionRule],
        policy: &ProtectionPolicy,
        authorized: &[PathBuf],
        current: &CurrentScan,
        generation: u64,
    ) -> Result<ScanSnapshot, AppError> {
        let now = now_ms();
        if matches!(scope, RefreshScope::GlobalCaches) {
            let raw_env = self.raw_env();
            let cancel = || false;
            let live_env = resolve_global_cache_env(&raw_env, &cancel);
            let (infos, global_assets) =
                scan_global_caches(&live_env, policy, settings.keep_days, now);
            let mut merged = (*current.snapshot).clone();
            merged.asset_candidates.retain(|_, a| a.scope != "global");
            for a in global_assets {
                merged.asset_candidates.insert(a.id.clone(), a);
            }
            merged.global_caches = infos;
            Self::rebuild_asset_views(&mut merged);
            self.finalize_refresh(
                &mut merged,
                generation,
                now,
                "global-caches",
                policy,
                authorized,
            );
            return Ok(merged);
        }
        let (scope_path, label) = match scope {
            RefreshScope::Project(id) => {
                let p = current
                    .snapshot
                    .projects
                    .iter()
                    .find(|p| &p.id == id)
                    .ok_or_else(|| AppError::new("NOT_FOUND", "项目不存在或已被移除"))?;
                (PathBuf::from(&p.path), format!("project:{}", p.name))
            }
            RefreshScope::Repository(root) => {
                let norm = normalize_absolute(Path::new(root))
                    .map_err(|m| AppError::new("INVALID_INPUT", m))?;
                let canon = std::fs::canonicalize(&norm)
                    .map_err(|_| AppError::new("INVALID_INPUT", "目录不存在或不可访问"))?;
                if !authorized.iter().any(|r| canon.starts_with(r)) {
                    return Err(AppError::new("PATH_NOT_ALLOWED", "刷新目录不在已授权范围"));
                }
                (canon, "repository".to_string())
            }
            RefreshScope::Root(root) => {
                let norm = normalize_absolute(Path::new(root))
                    .map_err(|m| AppError::new("INVALID_INPUT", m))?;
                let canon = std::fs::canonicalize(&norm)
                    .map_err(|_| AppError::new("INVALID_INPUT", "目录不存在或不可访问"))?;
                if !authorized.iter().any(|r| canon.starts_with(r)) {
                    return Err(AppError::new("PATH_NOT_ALLOWED", "刷新目录不在已授权范围"));
                }
                (canon, "root".to_string())
            }
            RefreshScope::GlobalCaches => unreachable!(),
        };
        if !scope_path.is_dir() {
            return Err(AppError::new("NOT_FOUND", "刷新目标目录不存在或不可访问"));
        }
        let mut walk_roots: Vec<PathBuf> = vec![scope_path.clone()];
        let scope_str = scope_path.to_string_lossy().to_string();
        if matches!(scope, RefreshScope::Repository(_)) {
            // Refresh every existing linked worktree of this repository too.
            for w in &current.snapshot.worktrees {
                let wp = Path::new(&w.path);
                if w.repo_root == scope_str
                    && wp != scope_path.as_path()
                    && wp.is_dir()
                    && authorized.iter().any(|r| wp.starts_with(r))
                    && !walk_roots.iter().any(|r| r.as_path() == wp)
                {
                    walk_roots.push(wp.to_path_buf());
                }
            }
        }
        let cancel = || false;
        let options = ScanOptions {
            scan_id: uuid::Uuid::new_v4().to_string(),
            generation,
            roots: walk_roots.clone(),
            authorized_roots: Some(authorized.to_vec()),
            user_rules: rules.to_vec(),
            extra_protected: self.extra_protected.clone(),
            keep_days: settings.keep_days,
            now_ms: now,
            scan_concurrency: settings.scan_concurrency as usize,
            active_tasks: self.active_agent_tasks(),
            global_cache_env: None,
            discover_authorized_roots: false,
            home_dir: Some(self.shared.home.clone()),
        };
        // Local refresh must read the shared inventory; never fall back to an
        // independent recursive filesystem traversal.
        let source = self
            .dev_inventory_source_for_paths(&walk_roots)?
            .ok_or_else(|| AppError::new("INVENTORY_NOT_READY", "共享清单尚未就绪，请先完成统一扫描"))?;
        let scoped = scan_with_source(
            &options,
            Some(&source as &dyn InventorySource),
            &cancel,
            &mut |_| {},
            &mut |_| {},
        );
        if scoped.state != ScanState::Completed {
            return Err(AppError::new(
                if scoped.state == ScanState::Cancelled {
                    "SCAN_CANCELLED"
                } else {
                    "FAILED"
                },
                "局部刷新未完成，请重试",
            ));
        }
        let merged = muxlayer_cleanup::scan::merge_scoped_refresh(
            current.snapshot.as_ref(),
            &scoped,
            &walk_roots,
            &scope_str,
            matches!(scope, RefreshScope::Repository(_)),
            &label,
            now,
            generation,
            &uuid::Uuid::new_v4().to_string(),
            policy,
            authorized,
        )
        .map_err(|code| {
            AppError::new(
                if code == "SCAN_CANCELLED" {
                    "SCAN_CANCELLED"
                } else {
                    "FAILED"
                },
                "局部刷新未完成，请重试",
            )
        })?;
        Ok(merged)
    }

    /// Locally re-analyse one project / repository / dev root / global caches
    /// and merge the result into the current snapshot. Returns the merged
    /// snapshot JSON. Old plans become invalid because scan_id/generation change.
    pub fn refresh_json(&self, scope: RefreshScope) -> Result<String, AppError> {
        let (settings, rules) = self.load_settings_and_rules()?;
        let policy = self.build_policy(&rules);
        let (current, next_generation, config_epoch, authorized) = {
            let mut st = self.lock()?;
            if st.active_scan.is_some() || st.refreshing {
                return Err(AppError::new(
                    "CLEANUP_SCAN_IN_PROGRESS",
                    "扫描或局部刷新进行中，请等待完成",
                ));
            }
            if st.executing.is_some() {
                return Err(AppError::new(
                    "CLEANUP_PLAN_ALREADY_STARTED",
                    "清理执行中，请等待完成后再刷新",
                ));
            }
            let Some(cur) = st.current.clone() else {
                return Err(AppError::new("NOT_FOUND", "尚无扫描结果，请先扫描开发项目"));
            };
            if cur.stale || cur.snapshot.historical {
                return Err(AppError::new(
                    "PLAN_EXPIRED",
                    "历史或已过期的快照请先重新扫描完整刷新",
                ));
            }
            let authorized = if cur.snapshot.authorized_roots.is_empty() {
                Self::authorized_roots(&settings.dev_roots)
            } else {
                cur.snapshot.authorized_roots.clone()
            };
            if authorized.is_empty() {
                return Err(AppError::new("NOT_FOUND", "扫描范围为空，请重新配置并扫描"));
            }
            st.refreshing = true;
            (
                cur,
                st.generation.wrapping_add(1).max(1),
                st.config_epoch,
                authorized,
            )
        };
        let result = self.do_refresh(
            &scope,
            &settings,
            &rules,
            &policy,
            &authorized,
            &current,
            next_generation,
        );
        if let Ok(mut st) = self.lock() {
            st.refreshing = false;
        }
        let merged = result?;
        {
            let mut st = self.lock()?;
            let same = st.active_scan.is_none()
                && st.executing.is_none()
                && st.config_epoch == config_epoch
                && st
                    .current
                    .as_ref()
                    .map(|c| {
                        c.snapshot.scan_id == current.snapshot.scan_id
                            && c.snapshot.generation == current.snapshot.generation
                    })
                    .unwrap_or(false);
            if !same {
                return Err(AppError::new(
                    "PLAN_EXPIRED",
                    "扫描范围、设置或保护规则已变化，请重新扫描完整刷新",
                ));
            }
            st.generation = merged.generation;
            let refresh_protection_revision =
                super::unified::current_protection_revision(&self.shared).unwrap_or(0);
            let refresh_configuration_revision =
                super::unified::dev_configuration_revision(&self.shared).unwrap_or(0);
            st.current = Some(CurrentScan {
                snapshot: Arc::new(merged.clone()),
                stale: false,
                protection_revision: refresh_protection_revision,
                configuration_revision: refresh_configuration_revision,
            });
            let now = merged.refreshed_at_ms.unwrap_or_else(now_ms);
            let refresh_elapsed = merged.refresh_duration_ms.unwrap_or(0);
            let refresh_entries = merged
                .refresh_stats
                .as_ref()
                .map(|st| st.entries_discovered.saturating_add(st.entries_sized))
                .unwrap_or(0);
            st.status = Some(ScanStatusView {
                scan_id: Some(merged.scan_id.clone()),
                generation: merged.generation,
                state: ScanState::Completed,
                phase: "refreshed".to_string(),
                entries_scanned: refresh_entries,
                projects_found: merged.projects.len() as u64,
                candidates_found: merged.candidates.len() as u64,
                permission_denied: merged.errors.permission_denied,
                errors_total: merged.errors.permission_denied
                    + merged.errors.not_found
                    + merged.errors.other
                    + merged.errors.metadata_failed,
                started_at_ms: now.saturating_sub(refresh_elapsed as i64),
                finished_at_ms: Some(now),
                elapsed_ms: refresh_elapsed,
                incomplete: merged.incomplete,
                error_message: None,
            });
        }
        self.persist_snapshot(&merged, &settings, &rules);
        to_json(&merged)
    }
}

impl Drop for CleanupManager {
    fn drop(&mut self) {
        if let Ok(st) = self.state.lock() {
            if let Some(active) = st.active_scan.as_ref() {
                active.cancel.store(true, Ordering::Relaxed);
            }
            if let Some(exec) = st.executing.as_ref() {
                exec.cancel.store(true, Ordering::Relaxed);
            }
        }
    }
}
