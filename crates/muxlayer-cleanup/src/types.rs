//! Shared data models for the Cleanup Center core.
//!
//! The Tauri adapter serializes these structs to JSON strings; the React
//! frontend mirrors them in `src/types/cleanup.ts`. All paths are UTF-8
//! strings for display/IPC; file-system operations use `PathBuf` internally.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub type Millis = i64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectKind {
    Rust,
    Node,
    Go,
    Python,
    Swift,
    Git,
    Other,
}

impl ProjectKind {
    pub fn label(self) -> &'static str {
        match self {
            ProjectKind::Rust => "Rust",
            ProjectKind::Node => "Node",
            ProjectKind::Go => "Go",
            ProjectKind::Python => "Python",
            ProjectKind::Swift => "Swift",
            ProjectKind::Git => "Git",
            ProjectKind::Other => "Other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildState {
    Idle,
    Building,
    Unknown,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowStatus {
    Cleanable,
    Stat,
    Protected,
    Blocked,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowKind {
    IncrementalUnit,
    Fingerprint,
    Deps,
    Build,
    Doc,
    Examples,
    Binary,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    Cleanable,
    Building,
    Protected,
    Unknown,
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanState {
    Running,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanState {
    Pending,
    Running,
    Completed,
    PartiallyCompleted,
    Cancelled,
    Failed,
    Expired,
    RecoveryRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeStatus {
    Completed,
    PartiallyCompleted,
    Skipped,
    Blocked,
    Failed,
    Cancelled,
}

impl OutcomeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            OutcomeStatus::Completed => "completed",
            OutcomeStatus::PartiallyCompleted => "partially_completed",
            OutcomeStatus::Skipped => "skipped",
            OutcomeStatus::Blocked => "blocked",
            OutcomeStatus::Failed => "failed",
            OutcomeStatus::Cancelled => "cancelled",
        }
    }
}

/// A user-configured protection or exclusion rule.
/// `kind` is one of `path` | `pattern` | `exclude`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionRule {
    pub id: String,
    pub kind: String,
    pub value: String,
    #[serde(default)]
    pub note: Option<String>,
}

/// Why a path is protected or excluded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionHit {
    pub rule_id: String,
    pub value: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileIdentity {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i64,
    pub nlink: u64,
    pub blocks: u64,
    pub regular: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnitFile {
    pub name: String,
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i64,
    pub nlink: u64,
    pub blocks: u64,
}

/// Exact content snapshot of one validated incremental session directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnitSnapshot {
    pub dev: u64,
    pub ino: u64,
    pub dir_mtime_ns: i64,
    pub files: Vec<UnitFile>,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub newest_mtime_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockSnapshot {
    pub path: String,
    pub identity: FileIdentity,
}

/// A single cleanable Rust incremental cache unit. Only candidates that passed
/// every scan-time check exist in the scan result map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    pub root: String,
    pub manifest_path: String,
    pub workspace_root: String,
    pub target_dir: String,
    pub build_dir: String,
    pub profile_dir: String,
    pub profile_label: String,
    pub triple: Option<String>,
    pub unit_path: String,
    pub unit_name: String,
    pub crate_unit_name: String,
    pub snapshot: UnitSnapshot,
    pub lock: LockSnapshot,
    pub target_lock: Option<LockSnapshot>,
    pub allocated_bytes: u64,
    pub reclaimable_bytes: u64,
    pub shared_hardlink_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub newest_mtime_ms: i64,
    pub default_selected: bool,
    pub evidence_level: String,
    pub cargo_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RustRow {
    pub id: String,
    pub candidate_id: Option<String>,
    pub kind: RowKind,
    pub name: String,
    pub path: String,
    pub profile: String,
    pub triple: Option<String>,
    pub status: RowStatus,
    pub allocated_bytes: u64,
    pub reclaimable_bytes: u64,
    pub shared_hardlink_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub newest_mtime_ms: Option<i64>,
    pub reasons: Vec<String>,
    pub default_selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RustProfile {
    pub dir: String,
    pub label: String,
    pub triple: Option<String>,
    pub lock_path: String,
    pub target_lock_path: Option<String>,
    pub build_state: BuildState,
    pub build_state_reasons: Vec<String>,
    pub incremental_bytes: u64,
    pub fingerprint_bytes: u64,
    pub deps_bytes: u64,
    pub build_bytes: u64,
    pub doc_bytes: u64,
    pub examples_bytes: u64,
    pub binary_bytes: u64,
    pub unknown_bytes: u64,
    pub cleanable_bytes: u64,
    pub cleanable_count: usize,
    pub rows: Vec<RustRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RustAnalysis {
    pub manifest_path: String,
    pub workspace_root: String,
    pub target_dir: Option<String>,
    pub build_dir: Option<String>,
    pub same_dir: bool,
    pub shared: bool,
    pub outside_authorized: bool,
    pub build_state: BuildState,
    pub build_state_reasons: Vec<String>,
    pub cargo_version: String,
    pub cargo_version_verified: bool,
    pub error: Option<String>,
    pub profiles: Vec<RustProfile>,
    pub cleanable_bytes: u64,
    pub cleanable_count: usize,
    /// True when the project was analyzed from a non-default target/build-dir.
    pub custom_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    pub root: String,
    pub kind: ProjectKind,
    pub kinds: Vec<ProjectKind>,
    pub is_workspace: bool,
    pub is_git: bool,
    pub is_worktree: bool,
    pub main_worktree: bool,
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub total_bytes: u64,
    pub build_bytes: u64,
    pub source_bytes: u64,
    pub deps_bytes: u64,
    pub other_bytes: u64,
    pub cleanable_bytes: u64,
    pub cleanable_count: usize,
    pub protected_bytes: u64,
    pub activity_ms: Option<Millis>,
    pub status: ProjectStatus,
    pub status_reasons: Vec<String>,
    pub protected_reasons: Vec<String>,
    pub rust: Option<RustAnalysis>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoredEntry {
    pub path: String,
    pub name: String,
    pub allocated_bytes: u64,
    pub size_bytes: u64,
    pub protected: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationLevel {
    Integrated,
    Suspect,
    Unmerged,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInfo {
    pub id: String,
    pub project_id: Option<String>,
    pub repo_root: String,
    pub repo_name: String,
    pub path: String,
    pub name: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub is_main: bool,
    pub locked: bool,
    pub locked_reason: Option<String>,
    pub detached: bool,
    pub prunable: bool,
    pub dirty_count: u32,
    pub staged_count: u32,
    pub untracked_count: u32,
    pub conflicted_count: u32,
    pub ignored_total: usize,
    pub ignored_protected: Vec<IgnoredEntry>,
    pub ignored_regen_count: usize,
    pub integration: IntegrationLevel,
    pub integration_evidence: String,
    pub base_ref: Option<String>,
    pub git_status_unknown: bool,
    pub active_agent: String,
    pub building: bool,
    pub build_state: BuildState,
    pub outside_roots: bool,
    pub accessible: bool,
    pub total_bytes: u64,
    pub build_bytes: u64,
    pub source_bytes: u64,
    pub other_bytes: u64,
    pub build_cleanable_bytes: u64,
    pub build_candidates: usize,
    pub protected_reasons: Vec<String>,
    pub is_rust: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanErrors {
    pub permission_denied: u64,
    pub not_found: u64,
    pub other: u64,
    pub metadata_failed: u64,
    pub samples: Vec<ScanErrorSample>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanErrorSample {
    pub path: String,
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanTotals {
    pub projects: usize,
    pub total_bytes: u64,
    pub build_bytes: u64,
    pub cleanable_bytes: u64,
    pub cleanable_candidates: usize,
    pub building_projects: usize,
    pub protected_projects: usize,
    pub worktrees: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSnapshot {
    pub scan_id: String,
    pub generation: u64,
    pub created_at_ms: Millis,
    pub duration_ms: u64,
    pub state: ScanState,
    pub roots: Vec<String>,
    pub projects: Vec<Project>,
    pub worktrees: Vec<WorktreeInfo>,
    pub errors: ScanErrors,
    pub incomplete: bool,
    pub totals: ScanTotals,
    #[serde(skip)]
    pub candidates: HashMap<String, Candidate>,
    /// Effective scan options used to evaluate plan-time protection.
    #[serde(skip)]
    pub authorized_roots: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct ScanProgress {
    pub phase: &'static str,
    pub entries_scanned: u64,
    pub projects_found: u64,
    pub candidates_found: u64,
    pub permission_denied: u64,
    pub errors_total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub candidate: Candidate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSkip {
    pub candidate_id: String,
    pub project_name: String,
    pub path: String,
    pub reason_code: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanTotals {
    pub item_count: usize,
    pub freed_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub id: String,
    pub scan_id: String,
    pub generation: u64,
    pub created_at_ms: Millis,
    pub expires_at_ms: Millis,
    pub confirm_token: String,
    pub items: Vec<PlanItem>,
    pub skipped: Vec<PlanSkip>,
    pub totals: PlanTotals,
    pub state: PlanState,
}

impl Plan {
    pub fn to_view(&self) -> PlanView {
        PlanView {
            id: self.id.clone(),
            scan_id: self.scan_id.clone(),
            created_at_ms: self.created_at_ms,
            expires_at_ms: self.expires_at_ms,
            confirm_token: self.confirm_token.clone(),
            items: self
                .items
                .iter()
                .map(|item| {
                    let c = &item.candidate;
                    PlanItemView {
                        candidate_id: c.id.clone(),
                        project_id: c.project_id.clone(),
                        project_name: c.project_name.clone(),
                        profile_label: c.profile_label.clone(),
                        triple: c.triple.clone(),
                        unit_path: c.unit_path.clone(),
                        profile_dir: c.profile_dir.clone(),
                        allocated_bytes: c.allocated_bytes,
                        reclaimable_bytes: c.reclaimable_bytes,
                        shared_hardlink_bytes: c.shared_hardlink_bytes,
                        files: c.files,
                        newest_mtime_ms: c.newest_mtime_ms,
                        action: "direct_delete".to_string(),
                        affected: "incremental_cache".to_string(),
                    }
                })
                .collect(),
            skipped: self.skipped.clone(),
            totals: self.totals.clone(),
        }
    }

    pub fn is_expired(&self, now_ms: Millis) -> bool {
        now_ms > self.expires_at_ms
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItemView {
    pub candidate_id: String,
    pub project_id: String,
    pub project_name: String,
    pub profile_label: String,
    pub triple: Option<String>,
    pub unit_path: String,
    pub profile_dir: String,
    pub allocated_bytes: u64,
    pub reclaimable_bytes: u64,
    pub shared_hardlink_bytes: u64,
    pub files: u64,
    pub newest_mtime_ms: Millis,
    pub action: String,
    pub affected: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanView {
    pub id: String,
    pub scan_id: String,
    pub created_at_ms: Millis,
    pub expires_at_ms: Millis,
    pub confirm_token: String,
    pub items: Vec<PlanItemView>,
    pub skipped: Vec<PlanSkip>,
    pub totals: PlanTotals,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemOutcome {
    pub candidate_id: String,
    pub project_id: String,
    pub project_name: String,
    pub profile_label: String,
    pub triple: Option<String>,
    pub unit_path: String,
    pub profile_dir: String,
    pub status: OutcomeStatus,
    pub reason_code: Option<String>,
    pub reason: Option<String>,
    pub freed_bytes: u64,
    pub planned_bytes: u64,
    pub allocated_bytes: u64,
    pub files_deleted: u64,
    pub files_remaining: u64,
    pub shared_hardlink_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecTotals {
    pub total: usize,
    pub processed: usize,
    pub completed: usize,
    pub partially_completed: usize,
    pub skipped: usize,
    pub blocked: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub deleted_count: usize,
    pub freed_bytes: u64,
    pub planned_bytes: u64,
    pub skipped_bytes: u64,
    pub failed_bytes: u64,
    pub shared_hardlink_bytes: u64,
    pub observed_volume_delta_bytes: Option<i64>,
    pub volume_before_bytes: Option<u64>,
    pub volume_after_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecReport {
    pub plan_id: String,
    pub status: PlanState,
    pub started_at_ms: Millis,
    pub finished_at_ms: Millis,
    pub outcomes: Vec<ItemOutcome>,
    pub totals: ExecTotals,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecProgress {
    pub plan_id: String,
    pub done_items: usize,
    pub total_items: usize,
    pub completed_items: usize,
    pub skipped_items: usize,
    pub failed_items: usize,
    pub freed_bytes: u64,
    pub current_project: Option<String>,
    pub current_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PlanError {
    pub code: &'static str,
    pub message: String,
}

impl PlanError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
