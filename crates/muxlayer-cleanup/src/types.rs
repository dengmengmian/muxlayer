//! Shared data models for the Cleanup Center core.
//!
//! The Tauri adapter serializes these structs to JSON strings; the React
//! frontend mirrors them in `src/types/cleanup.ts`. All paths are UTF-8
//! strings for display/IPC; file-system operations use `PathBuf` internally.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub type Millis = i64;

fn default_remove_action() -> String {
    "remove".to_string()
}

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
    ProfileArtifacts,
    UnitArtifacts,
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
    /// Streaming placeholder while a scan is still analysing the project.
    Analyzing,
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
    Interrupted,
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
            OutcomeStatus::Interrupted => "interrupted",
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

/// Lightweight identity captured by scans that do not read nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanIdentity {
    pub dev: u64,
    pub ino: u64,
    /// High 64 bits of a 128-bit file object identity (Windows FileIdExtd).
    /// Zero on platforms whose native inode fits in 64 bits.
    #[serde(default)]
    pub ino_hi: u64,
    pub size: u64,
    pub blocks: u64,
    pub mtime_ms: i64,
    pub regular: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileIdentity {
    pub dev: u64,
    pub ino: u64,
    /// High 64 bits of a 128-bit file object identity (Windows FileIdExtd).
    #[serde(default)]
    pub ino_hi: u64,
    pub size: u64,
    pub mtime_ns: i64,
    pub nlink: u64,
    pub blocks: u64,
    pub regular: bool,
}

/// Version of one indexed root consumed by a derived result. `storage_key`
/// and `generation` identify the immutable published row set; `volume_id`
/// scopes physical object identity across roots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryScopeVersion {
    pub scope_fingerprint: String,
    pub root: String,
    pub volume_id: String,
    pub storage_key: String,
    pub generation: u64,
    pub root_dir_id: i64,
    pub coverage_partial: bool,
}

/// Complete version tuple captured while deriving business results from the
/// shared inventory. Results must be validated against this tuple before
/// publication; it is never replaced by a newer in-process generation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InventoryVersion {
    pub scopes: Vec<InventoryScopeVersion>,
    #[serde(default)]
    pub protection_revision: u64,
    #[serde(default)]
    pub configuration_revision: u64,
}

impl InventoryVersion {
    /// Stable non-zero u64 for snapshot validation / diagnostics. For a
    /// single scope this equals the published generation; for multiple
    /// scopes it mixes all (scope, storage key, generation) tuples so any
    /// scope advancing changes the value.
    pub fn generation_mix(&self) -> u64 {
        if self.scopes.len() == 1 {
            return self.scopes[0].generation.max(1);
        }
        let mut h: u64 = 0xcbf29ce484222325;
        for s in &self.scopes {
            for b in s
                .scope_fingerprint
                .as_bytes()
                .iter()
                .chain(s.storage_key.as_bytes())
                .chain(s.generation.to_le_bytes().iter())
            {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x100000001b3);
            }
        }
        h.max(1)
    }
}

/// Lossless physical file object identity: volume + unsigned 128-bit object id.
/// Never collapse unknown identities to zero; callers must gate dedup on
/// `Option<ObjectIdentity>` / `identity_known`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectIdentity {
    pub volume: u64,
    pub object_hi: u64,
    pub object_lo: u64,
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
    /// Every Cargo lock file observed for this build/target profile at scan
    /// time (default layout can expose three). All must stay idle and
    /// unchanged, and all are acquired during execution.
    #[serde(default)]
    pub locks: Vec<LockSnapshot>,
    pub allocated_bytes: u64,
    pub reclaimable_bytes: u64,
    pub shared_hardlink_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub newest_mtime_ms: i64,
    pub default_selected: bool,
    pub evidence_level: String,
    pub cargo_version: String,
    /// Canonical pinned-toolchain descriptor observed at scan time (None when
    /// the project has no rust-toolchain config). Revalidated before cleanup.
    #[serde(default)]
    pub toolchain_pin: Option<String>,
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
    /// UI grouping / cleanup mode hint: `light`, `standard`, `full`, `custom`, `profile`.
    #[serde(default)]
    pub cleanup_mode: String,
    #[serde(default)]
    pub requires_rebuild: bool,
    /// Number of verified build units represented by a `unit_artifacts` row.
    #[serde(default)]
    pub unit_count: usize,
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
    /// Profile-level generated artifact candidates (deps/fingerprint/build/...).
    #[serde(default)]
    pub profile_cleanable_bytes: u64,
    #[serde(default)]
    pub profile_cleanable_count: usize,
    /// Standard-mode stale generated artifacts (older than keep_days).
    #[serde(default)]
    pub standard_cleanable_bytes: u64,
    #[serde(default)]
    pub standard_cleanable_count: usize,
    /// True when the project was analyzed from a non-default target/build-dir.
    pub custom_dir: bool,
    /// Cargo version that determines the build layout capability for this
    /// project (pinned toolchain version when a verified pinned toolchain is
    /// configured, otherwise the active toolchain).
    #[serde(default)]
    pub effective_cargo_version: String,
    /// Canonical pinned-toolchain descriptor observed statically.
    #[serde(default)]
    pub toolchain_pin: Option<String>,
    /// Directory paths (profile dirs, or the whole target dir when every child
    /// is verified) whose entire content is verified regenerable Cargo output.
    #[serde(default)]
    pub fully_regenerable_dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeTarget {
    pub path: String,
    pub snapshot: crate::tree::TreeSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetCandidate {
    pub id: String,
    pub project_id: Option<String>,
    pub project_name: String,
    pub root: String,
    /// rust | node | npm | pnpm | yarn | go | python | pip | uv | electron | swift | xcode
    pub ecosystem: String,
    /// rust_profile_artifacts | node_modules | node_cache | python_venv | python_cache |
    /// electron_cache | swift_build | xcode_derived_data | global_cargo | global_npm |
    /// global_pnpm | global_yarn | global_go_build | global_go_module | global_pip | global_uv
    pub kind: String,
    /// project | global
    pub scope: String,
    pub display_name: String,
    pub path: String,
    pub targets: Vec<TreeTarget>,
    pub allocated_bytes: u64,
    pub reclaimable_bytes: u64,
    pub shared_hardlink_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub newest_mtime_ms: Option<i64>,
    pub cleanable: bool,
    pub reasons: Vec<String>,
    pub default_selected: bool,
    pub requires_rebuild: bool,
    pub requires_reinstall: bool,
    pub requires_network: bool,
    /// low | medium | high
    pub risk: String,
    pub recovery: String,
    pub evidence: Vec<String>,
    /// Cargo lock snapshots for Rust profile artifact cleanup.
    #[serde(default)]
    pub lock: Option<LockSnapshot>,
    #[serde(default)]
    pub target_lock: Option<LockSnapshot>,
    /// All Cargo locks observed at scan time (build + target profile dirs).
    #[serde(default)]
    pub locks: Vec<LockSnapshot>,
    #[serde(default)]
    pub cargo_version: Option<String>,
    #[serde(default)]
    pub manifest_path: Option<String>,
    #[serde(default)]
    pub workspace_root: Option<String>,
    #[serde(default)]
    pub target_dir: Option<String>,
    #[serde(default)]
    pub build_dir: Option<String>,
    /// Official tool action (`go_clean_cache`, `pnpm_store_prune`, `pip_cache_purge`)
    /// when the deletion is performed by an allow-listed official command instead
    /// of the fd-relative tree executor.
    pub command_action: Option<String>,
    /// The exact cache directory resolved during scan; command actions re-resolve
    /// and must match this path before running.
    pub command_cache_path: Option<String>,
    /// Pinned rust-toolchain descriptor for Rust profile assets (None otherwise).
    #[serde(default)]
    pub toolchain_pin: Option<String>,
    /// `rust_build_artifacts`: exact snapshot of each profile sub-directory
    /// root that build-unit entries are deleted from.
    #[serde(default)]
    pub unit_roots: Vec<TreeTarget>,
    /// `rust_build_artifacts`: verified Cargo build units.
    #[serde(default)]
    pub units: Vec<RustBuildUnit>,
    #[serde(default)]
    pub residual_unknown_bytes: u64,
    #[serde(default)]
    pub residual_unknown_files: u64,
    #[serde(default)]
    pub residual_protected_bytes: u64,
    #[serde(default)]
    pub residual_protected_files: u64,
}

/// One artifact entry owned by a verified Cargo build unit, addressed
/// relative to a profile sub-directory root (`deps` | `.fingerprint` |
/// `build`). Directories are deleted together with their exact snapshot
/// subtree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnitArtifactEntry {
    pub root: String,
    pub rel_path: String,
    pub kind: String,
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i64,
    pub nlink: u64,
    pub blocks: u64,
}

/// A verified Cargo build unit (fingerprint unit hash + target identity) or a
/// verified loose incremental-object group (cdylib/staticlib CGU objects).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RustBuildUnit {
    pub id: String,
    pub hash: Option<String>,
    pub label: String,
    pub kinds: Vec<String>,
    /// FINGERPRINT_UNIT | OBJECT_CGU_MARKER
    pub evidence_level: String,
    pub entries: Vec<UnitArtifactEntry>,
    pub allocated_bytes: u64,
    pub reclaimable_bytes: u64,
    pub shared_hardlink_bytes: u64,
    pub files: u64,
    pub newest_mtime_ms: Option<i64>,
}

/// Serialized (lightweight) asset view for the UI; full snapshots stay backend-only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetView {
    pub id: String,
    pub project_id: Option<String>,
    pub project_name: String,
    pub root: String,
    pub ecosystem: String,
    pub kind: String,
    pub scope: String,
    pub display_name: String,
    pub path: String,
    pub allocated_bytes: u64,
    pub reclaimable_bytes: u64,
    pub shared_hardlink_bytes: u64,
    pub files: u64,
    pub newest_mtime_ms: Option<i64>,
    pub cleanable: bool,
    pub reasons: Vec<String>,
    pub default_selected: bool,
    pub requires_rebuild: bool,
    pub requires_reinstall: bool,
    pub requires_network: bool,
    pub risk: String,
    pub recovery: String,
    pub evidence: Vec<String>,
    pub command_action: Option<String>,
    #[serde(default)]
    pub unit_count: usize,
    #[serde(default)]
    pub residual_unknown_bytes: u64,
    #[serde(default)]
    pub residual_protected_bytes: u64,
}

impl AssetCandidate {
    pub fn to_view(&self) -> AssetView {
        AssetView {
            id: self.id.clone(),
            project_id: self.project_id.clone(),
            project_name: self.project_name.clone(),
            root: self.root.clone(),
            ecosystem: self.ecosystem.clone(),
            kind: self.kind.clone(),
            scope: self.scope.clone(),
            display_name: self.display_name.clone(),
            path: self.path.clone(),
            allocated_bytes: self.allocated_bytes,
            reclaimable_bytes: self.reclaimable_bytes,
            shared_hardlink_bytes: self.shared_hardlink_bytes,
            files: self.files,
            newest_mtime_ms: self.newest_mtime_ms,
            cleanable: self.cleanable,
            reasons: self.reasons.clone(),
            default_selected: self.default_selected,
            requires_rebuild: self.requires_rebuild,
            requires_reinstall: self.requires_reinstall,
            requires_network: self.requires_network,
            risk: self.risk.clone(),
            recovery: self.recovery.clone(),
            evidence: self.evidence.clone(),
            command_action: self.command_action.clone(),
            unit_count: self.units.len(),
            residual_unknown_bytes: self.residual_unknown_bytes,
            residual_protected_bytes: self.residual_protected_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalCacheInfo {
    pub id: String,
    pub ecosystem: String,
    pub name: String,
    pub path: String,
    pub exists: bool,
    /// available | tool_missing | unsupported | unknown
    pub state: String,
    pub tool_version: Option<String>,
    pub allocated_bytes: u64,
    pub reclaimable_bytes: u64,
    pub files: u64,
    pub cleanable: bool,
    pub candidate_id: Option<String>,
    /// read_only | official_command | tree_delete
    pub action: String,
    pub requires_network: bool,
    pub notes: Vec<String>,
    pub recovery: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetPlanItem {
    pub candidate: AssetCandidate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemovalItem {
    pub worktree_id: String,
    /// `remove` (git worktree remove) or `prune` (repo-level stale registration prune).
    #[serde(default = "default_remove_action")]
    pub action: String,
    pub project_id: Option<String>,
    pub repo_root: String,
    pub repo_name: String,
    pub path: String,
    pub name: String,
    pub branch: Option<String>,
    pub branch_full: Option<String>,
    pub head: Option<String>,
    pub base_ref: Option<String>,
    pub integration_evidence: String,
    pub git_dir: String,
    pub common_git_dir: String,
    pub total_bytes: u64,
    pub reclaimable_bytes: u64,
    pub active_state: String,
    pub branch_preserved: bool,
    /// Scan-time verified regenerable roots inside this worktree. Live
    /// revalidation may only accept ignored content under roots that were both
    /// proven at scan time and still verify now (never expands the scope).
    #[serde(default)]
    pub verified_regen_roots: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemovalItemView {
    pub worktree_id: String,
    pub action: String,
    pub project_id: Option<String>,
    pub repo_root: String,
    pub repo_name: String,
    pub path: String,
    pub name: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub base_ref: Option<String>,
    pub integration_evidence: String,
    pub total_bytes: u64,
    pub reclaimable_bytes: u64,
    pub active_state: String,
    pub branch_preserved: bool,
}

impl WorktreeRemovalItem {
    pub fn to_view(&self) -> WorktreeRemovalItemView {
        WorktreeRemovalItemView {
            worktree_id: self.worktree_id.clone(),
            action: self.action.clone(),
            project_id: self.project_id.clone(),
            repo_root: self.repo_root.clone(),
            repo_name: self.repo_name.clone(),
            path: self.path.clone(),
            name: self.name.clone(),
            branch: self.branch.clone(),
            head: self.head.clone(),
            base_ref: self.base_ref.clone(),
            integration_evidence: self.integration_evidence.clone(),
            total_bytes: self.total_bytes,
            reclaimable_bytes: self.reclaimable_bytes,
            active_state: self.active_state.clone(),
            branch_preserved: self.branch_preserved,
        }
    }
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
    /// `protected` (permanent user/secret data), `unknown` (cannot prove
    /// regenerable) or `regenerable` (verified build output of a known unit).
    #[serde(default)]
    pub class: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationLevel {
    Integrated,
    Suspect,
    Unmerged,
    Unknown,
    /// Main worktree: removal decisions do not apply.
    NotApplicable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInfo {
    pub id: String,
    pub project_id: Option<String>,
    pub repo_root: String,
    pub repo_name: String,
    #[serde(default)]
    pub repository_id: String,
    #[serde(default)]
    pub common_git_dir: String,
    #[serde(default)]
    pub git_dir: String,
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
    /// Ignored entries that are neither verified regenerable nor permanently
    /// protected (block removal until resolved).
    #[serde(default)]
    pub ignored_unknown_count: usize,
    pub integration: IntegrationLevel,
    pub integration_evidence: String,
    pub base_ref: Option<String>,
    #[serde(default)]
    pub branch_full: Option<String>,
    pub git_status_unknown: bool,
    /// active:<agent> | none_managed | unknown
    pub active_agent: String,
    #[serde(default)]
    pub active_state: String,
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
    /// Exclusive primary action conclusion:
    /// `not_applicable` (main worktree) | `prunable` (stale registration) |
    /// `inaccessible` (outside authorized roots / missing / unreadable) |
    /// `pre_clean` (blocked only by ignorable build artifacts with cleanable
    /// candidates) | `removable` | `needs_review` (uncertain integration /
    /// detached / unknown activity) | `blocked` (hard block).
    #[serde(default)]
    pub removable_state: String,
    /// True when the worktree contains a Git submodule (gitlink / .gitmodules).
    /// Submodule-internal ignored/untracked data is not covered by top-level
    /// status probes, so such worktrees are never auto-removed.
    #[serde(default)]
    pub has_submodule: bool,
    /// Scan-time verified regenerable ignored roots (under this worktree).
    #[serde(default)]
    pub verified_regen_roots: Vec<String>,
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
    #[serde(default)]
    pub repositories: usize,
    #[serde(default)]
    pub main_worktrees: usize,
    #[serde(default)]
    pub linked_worktrees: usize,
    #[serde(default)]
    pub linked_integrated: usize,
    #[serde(default)]
    pub linked_removable: usize,
    /// Exclusive primary-state partition of linked worktrees (sums to
    /// `linked_worktrees`).
    #[serde(default)]
    pub linked_pre_clean: usize,
    #[serde(default)]
    pub linked_needs_review: usize,
    #[serde(default)]
    pub linked_blocked: usize,
    #[serde(default)]
    pub linked_inaccessible: usize,
    #[serde(default)]
    pub linked_prunable: usize,
    #[serde(default)]
    pub main_worktrees_outside: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStats {
    pub discovery_ms: u64,
    pub metadata_ms: u64,
    pub sizing_ms: u64,
    pub worktrees_ms: u64,
    pub analysis_ms: u64,
    pub global_ms: u64,
    pub finalize_ms: u64,
    pub total_ms: u64,
    pub entries_discovered: u64,
    pub entries_sized: u64,
    pub metadata_probes: u64,
    pub metadata_failures: u64,
    pub rust_projects: u64,
    pub subprocess_commands: u64,
    /// True when this result came from an object-level incremental project
    /// refresh (only affected dependency closure re-analysed).
    #[serde(default)]
    pub incremental_projects: bool,
    /// Projects invalidated by the change set for this incremental refresh.
    #[serde(default)]
    pub affected_projects: u64,
    /// Projects actually re-analysed in this incremental refresh.
    #[serde(default)]
    pub reanalyzed_projects: u64,
    /// Projects reused from the previous snapshot without re-analysis.
    #[serde(default)]
    pub reused_projects: u64,
    /// Why the incremental path was used or rejected (diagnostics).
    #[serde(default)]
    pub project_reuse_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSnapshot {
    pub scan_id: String,
    pub generation: u64,
    pub created_at_ms: Millis,
    pub duration_ms: u64,
    #[serde(default)]
    pub refreshed_at_ms: Option<Millis>,
    #[serde(default)]
    pub refresh_scope: Option<String>,
    /// True when restored from the local SQLite snapshot after an app restart
    /// (display-only; planning requires a fresh scan or local refresh).
    #[serde(default)]
    pub historical: bool,
    /// True when the snapshot no longer matches current roots/rules/settings
    /// or the app version; viewable but never usable for planning.
    #[serde(default)]
    pub stale: bool,
    #[serde(default)]
    pub stats: ScanStats,
    /// Stats of the most recent scoped local refresh (kept separate from the
    /// full-scan `stats`/`duration_ms`; never presented as full-scan timing).
    #[serde(default)]
    pub refresh_stats: Option<ScanStats>,
    #[serde(default)]
    pub refresh_duration_ms: Option<u64>,
    pub state: ScanState,
    pub roots: Vec<String>,
    pub projects: Vec<Project>,
    pub worktrees: Vec<WorktreeInfo>,
    #[serde(default)]
    pub assets: Vec<AssetView>,
    #[serde(default)]
    pub global_caches: Vec<GlobalCacheInfo>,
    pub errors: ScanErrors,
    pub incomplete: bool,
    pub totals: ScanTotals,
    #[serde(skip)]
    pub candidates: HashMap<String, Candidate>,
    /// Full ecosystem/profile asset candidates; snapshots never cross IPC.
    #[serde(skip)]
    pub asset_candidates: HashMap<String, AssetCandidate>,
    /// Effective scan options used to evaluate plan-time protection.
    #[serde(skip)]
    pub authorized_roots: Vec<PathBuf>,
}

impl ScanSnapshot {
    /// Clone only the serializable (IPC / SQLite) fields. Backend-only
    /// candidates and full asset snapshots are never copied here, keeping
    /// large scans cheap to render and persist.
    pub fn display_view(&self, stale: bool) -> ScanSnapshot {
        ScanSnapshot {
            scan_id: self.scan_id.clone(),
            generation: self.generation,
            created_at_ms: self.created_at_ms,
            duration_ms: self.duration_ms,
            refreshed_at_ms: self.refreshed_at_ms,
            refresh_scope: self.refresh_scope.clone(),
            historical: self.historical,
            stale: stale || self.stale,
            stats: self.stats.clone(),
            refresh_stats: self.refresh_stats.clone(),
            refresh_duration_ms: self.refresh_duration_ms,
            state: self.state,
            roots: self.roots.clone(),
            projects: self.projects.clone(),
            worktrees: self.worktrees.clone(),
            assets: self.assets.clone(),
            global_caches: self.global_caches.clone(),
            errors: self.errors.clone(),
            incomplete: self.incomplete,
            totals: self.totals.clone(),
            candidates: HashMap::new(),
            asset_candidates: HashMap::new(),
            authorized_roots: Vec::new(),
        }
    }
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
    #[serde(default)]
    pub asset_items: Vec<AssetPlanItem>,
    #[serde(default)]
    pub worktree_items: Vec<WorktreeRemovalItem>,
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
            asset_items: self
                .asset_items
                .iter()
                .map(|item| {
                    let c = &item.candidate;
                    AssetPlanItemView {
                        candidate_id: c.id.clone(),
                        project_id: c.project_id.clone(),
                        project_name: c.project_name.clone(),
                        ecosystem: c.ecosystem.clone(),
                        kind: c.kind.clone(),
                        scope: c.scope.clone(),
                        display_name: c.display_name.clone(),
                        path: c.path.clone(),
                        allocated_bytes: c.allocated_bytes,
                        reclaimable_bytes: c.reclaimable_bytes,
                        shared_hardlink_bytes: c.shared_hardlink_bytes,
                        files: c.files,
                        newest_mtime_ms: c.newest_mtime_ms,
                        risk: c.risk.clone(),
                        requires_rebuild: c.requires_rebuild,
                        requires_reinstall: c.requires_reinstall,
                        requires_network: c.requires_network,
                        recovery: c.recovery.clone(),
                        evidence: c.evidence.clone(),
                    }
                })
                .collect(),
            worktree_items: self
                .worktree_items
                .iter()
                .map(WorktreeRemovalItem::to_view)
                .collect(),
            skipped: self.skipped.clone(),
            totals: self.totals.clone(),
        }
    }

    pub fn total_item_count(&self) -> usize {
        self.items.len() + self.asset_items.len() + self.worktree_items.len()
    }

    pub fn has_worktree_removals(&self) -> bool {
        self.worktree_items.iter().any(|i| i.action == "remove")
    }

    pub fn has_worktree_prunes(&self) -> bool {
        self.worktree_items.iter().any(|i| i.action == "prune")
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
pub struct AssetPlanItemView {
    pub candidate_id: String,
    pub project_id: Option<String>,
    pub project_name: String,
    pub ecosystem: String,
    pub kind: String,
    pub scope: String,
    pub display_name: String,
    pub path: String,
    pub allocated_bytes: u64,
    pub reclaimable_bytes: u64,
    pub shared_hardlink_bytes: u64,
    pub files: u64,
    pub newest_mtime_ms: Option<Millis>,
    pub risk: String,
    pub requires_rebuild: bool,
    pub requires_reinstall: bool,
    pub requires_network: bool,
    pub recovery: String,
    pub evidence: Vec<String>,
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
    #[serde(default)]
    pub asset_items: Vec<AssetPlanItemView>,
    #[serde(default)]
    pub worktree_items: Vec<WorktreeRemovalItemView>,
    pub skipped: Vec<PlanSkip>,
    pub totals: PlanTotals,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemOutcome {
    pub candidate_id: String,
    pub project_id: String,
    pub project_name: String,
    #[serde(default)]
    pub item_kind: String,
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
    #[serde(default)]
    pub interrupted: usize,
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
