// Cleanup Center wire types. Mirrors the serde JSON produced by
// `crates/muxlayer-cleanup` (fields camelCase, enum values snake_case) parsed
// from JSON-string command payloads in cleanupApi.ts.

export type ProjectKind =
  | "rust"
  | "node"
  | "go"
  | "python"
  | "swift"
  | "git"
  | "other";

export type BuildState = "idle" | "building" | "unknown" | "not_applicable";
export type RowStatus =
  | "cleanable"
  | "stat"
  | "protected"
  | "blocked"
  | "unknown";
export type RowKind =
  | "incremental_unit"
  | "profile_artifacts"
  | "unit_artifacts"
  | "fingerprint"
  | "deps"
  | "build"
  | "doc"
  | "examples"
  | "binary"
  | "unknown";
export type ProjectStatus =
  | "cleanable"
  | "building"
  | "protected"
  | "unknown"
  | "idle"
  | "analyzing";
export type ScanState = "running" | "completed" | "cancelled" | "failed";
export type PlanState =
  | "pending"
  | "running"
  | "completed"
  | "partially_completed"
  | "cancelled"
  | "failed"
  | "expired"
  | "recovery_required";
export type OutcomeStatus =
  | "completed"
  | "partially_completed"
  | "skipped"
  | "blocked"
  | "failed"
  | "cancelled"
  | "interrupted";
export type IntegrationLevel =
  | "integrated"
  | "suspect"
  | "unmerged"
  | "unknown"
  | "not_applicable";

export interface RustRow {
  id: string;
  candidateId: string | null;
  kind: RowKind;
  name: string;
  path: string;
  profile: string;
  triple: string | null;
  status: RowStatus;
  allocatedBytes: number;
  reclaimableBytes: number;
  sharedHardlinkBytes: number;
  logicalBytes: number;
  files: number;
  newestMtimeMs: number | null;
  reasons: string[];
  defaultSelected: boolean;
  cleanupMode: string;
  requiresRebuild: boolean;
  unitCount?: number;
}

export interface RustProfile {
  dir: string;
  label: string;
  triple: string | null;
  lockPath: string;
  targetLockPath: string | null;
  buildState: BuildState;
  buildStateReasons: string[];
  incrementalBytes: number;
  fingerprintBytes: number;
  depsBytes: number;
  buildBytes: number;
  docBytes: number;
  examplesBytes: number;
  binaryBytes: number;
  unknownBytes: number;
  cleanableBytes: number;
  cleanableCount: number;
  rows: RustRow[];
}

export interface RustAnalysis {
  manifestPath: string;
  workspaceRoot: string;
  targetDir: string | null;
  buildDir: string | null;
  sameDir: boolean;
  shared: boolean;
  outsideAuthorized: boolean;
  buildState: BuildState;
  buildStateReasons: string[];
  cargoVersion: string;
  cargoVersionVerified: boolean;
  error: string | null;
  profiles: RustProfile[];
  cleanableBytes: number;
  cleanableCount: number;
  profileCleanableBytes: number;
  profileCleanableCount: number;
  standardCleanableBytes: number;
  standardCleanableCount: number;
  customDir: boolean;
  effectiveCargoVersion?: string;
  toolchainPin?: string | null;
  fullyRegenerableDirs?: string[];
}

export interface AssetView {
  id: string;
  projectId: string | null;
  projectName: string;
  root: string;
  ecosystem: string;
  kind: string;
  scope: "project" | "global";
  displayName: string;
  path: string;
  allocatedBytes: number;
  reclaimableBytes: number;
  sharedHardlinkBytes: number;
  files: number;
  newestMtimeMs: number | null;
  cleanable: boolean;
  reasons: string[];
  defaultSelected: boolean;
  requiresRebuild: boolean;
  requiresReinstall: boolean;
  requiresNetwork: boolean;
  risk: "low" | "medium" | "high";
  recovery: string;
  evidence: string[];
  commandAction: string | null;
  unitCount?: number;
  residualUnknownBytes?: number;
  residualProtectedBytes?: number;
}

export interface GlobalCacheInfo {
  id: string;
  ecosystem: string;
  name: string;
  path: string;
  exists: boolean;
  state: "available" | "tool_missing" | "unsupported" | "unknown";
  toolVersion: string | null;
  allocatedBytes: number;
  reclaimableBytes: number;
  files: number;
  cleanable: boolean;
  candidateId: string | null;
  action: "read_only" | "official_command" | "tree_delete";
  requiresNetwork: boolean;
  notes: string[];
  recovery: string;
}

export interface Project {
  id: string;
  name: string;
  path: string;
  root: string;
  kind: ProjectKind;
  kinds: ProjectKind[];
  isWorkspace: boolean;
  isGit: boolean;
  isWorktree: boolean;
  mainWorktree: boolean;
  repo: string | null;
  branch: string | null;
  head: string | null;
  totalBytes: number;
  buildBytes: number;
  sourceBytes: number;
  depsBytes: number;
  otherBytes: number;
  cleanableBytes: number;
  cleanableCount: number;
  protectedBytes: number;
  activityMs: number | null;
  status: ProjectStatus;
  statusReasons: string[];
  protectedReasons: string[];
  rust: RustAnalysis | null;
  /** Populated by the store from ScanSnapshot.assets for UI helpers. */
  assets?: AssetView[];
}

export interface IgnoredEntry {
  path: string;
  name: string;
  allocatedBytes: number;
  sizeBytes: number;
  protected: boolean;
  reason: string | null;
  /** protected | unknown | regenerable */
  class?: string;
}

export interface WorktreeInfo {
  id: string;
  projectId: string | null;
  repoRoot: string;
  repoName: string;
  repositoryId: string;
  commonGitDir: string;
  gitDir: string;
  path: string;
  name: string;
  branch: string | null;
  head: string | null;
  isMain: boolean;
  locked: boolean;
  lockedReason: string | null;
  detached: boolean;
  prunable: boolean;
  dirtyCount: number;
  stagedCount: number;
  untrackedCount: number;
  conflictedCount: number;
  ignoredTotal: number;
  ignoredProtected: IgnoredEntry[];
  ignoredRegenCount: number;
  ignoredUnknownCount?: number;
  integration: IntegrationLevel;
  integrationEvidence: string;
  baseRef: string | null;
  branchFull: string | null;
  gitStatusUnknown: boolean;
  activeAgent: string;
  activeState: "active" | "managed_idle" | "unknown" | string;
  building: boolean;
  buildState: BuildState;
  outsideRoots: boolean;
  accessible: boolean;
  totalBytes: number;
  buildBytes: number;
  sourceBytes: number;
  otherBytes: number;
  buildCleanableBytes: number;
  buildCandidates: number;
  protectedReasons: string[];
  isRust: boolean;
  removableState?: string;
  hasSubmodule?: boolean;
  verifiedRegenRoots?: string[];
}

export interface ScanErrors {
  permissionDenied: number;
  notFound: number;
  other: number;
  metadataFailed: number;
  samples: { path: string; kind: string; message: string }[];
  truncated: boolean;
}

export interface ScanTotals {
  projects: number;
  totalBytes: number;
  buildBytes: number;
  cleanableBytes: number;
  cleanableCandidates: number;
  buildingProjects: number;
  protectedProjects: number;
  worktrees: number;
  repositories?: number;
  mainWorktrees?: number;
  linkedWorktrees?: number;
  linkedIntegrated?: number;
  linkedRemovable?: number;
}

export interface ScanStats {
  discoveryMs: number;
  metadataMs: number;
  sizingMs: number;
  worktreesMs: number;
  analysisMs: number;
  globalMs: number;
  finalizeMs: number;
  totalMs: number;
  entriesDiscovered: number;
  entriesSized: number;
  metadataProbes: number;
  metadataFailures: number;
  rustProjects: number;
  subprocessCommands: number;
}

export interface ScanPartialView {
  scanId: string;
  generation: number;
  phase: string;
  projects: Project[];
}

export interface ScanSnapshot {
  scanId: string;
  generation: number;
  createdAtMs: number;
  durationMs: number;
  refreshedAtMs?: number | null;
  refreshScope?: string | null;
  /** Restored from local persistence after restart; display-only. */
  historical?: boolean;
  /** No longer matches current roots/rules/version; display-only. */
  stale?: boolean;
  stats?: ScanStats;
  /** Stats/duration of the most recent scoped local refresh (not a full scan). */
  refreshStats?: ScanStats | null;
  refreshDurationMs?: number | null;
  state: ScanState;
  roots: string[];
  projects: Project[];
  worktrees: WorktreeInfo[];
  assets: AssetView[];
  globalCaches: GlobalCacheInfo[];
  errors: ScanErrors;
  incomplete: boolean;
  totals: ScanTotals;
}

export interface ScanStatusView {
  scanId: string | null;
  generation: number;
  state: ScanState;
  phase: string;
  entriesScanned: number;
  projectsFound: number;
  candidatesFound: number;
  permissionDenied: number;
  errorsTotal: number;
  startedAtMs: number;
  finishedAtMs: number | null;
  elapsedMs: number;
  incomplete: boolean;
  errorMessage: string | null;
}

export interface CleanupSettingsView {
  devRoots: string[];
  keepDays: number;
  scanConcurrency: number;
  planTtlMinutes: number;
  largeFileThresholdMb?: number;
  duplicateMinSizeMb?: number;
  quarantineAutoPurgeDays?: number;
  appExtraDirs?: string[];
  smartScopeJson?: string;
  lastScanAtMs: number | null;
  lastScanState: string | null;
}

export interface CleanupSettingsInput {
  keepDays?: number;
  scanConcurrency?: number;
  planTtlMinutes?: number;
  largeFileThresholdMb?: number;
  duplicateMinSizeMb?: number;
  quarantineAutoPurgeDays?: number;
  appExtraDirs?: string[];
  smartScopeJson?: string;
}

export interface ProtectionRule {
  id: string;
  kind: string;
  value: string;
  note: string | null;
}

export interface BuiltinProtectionView {
  id: string;
  kind: string;
  value: string;
  note: string;
}

export interface ProtectionsView {
  user: ProtectionRule[];
  builtin: BuiltinProtectionView[];
}

export interface PlanItemView {
  candidateId: string;
  projectId: string;
  projectName: string;
  profileLabel: string;
  triple: string | null;
  unitPath: string;
  profileDir: string;
  allocatedBytes: number;
  reclaimableBytes: number;
  sharedHardlinkBytes: number;
  files: number;
  newestMtimeMs: number;
  action: string;
  affected: string;
}

export interface AssetPlanItemView {
  candidateId: string;
  projectId: string | null;
  projectName: string;
  ecosystem: string;
  kind: string;
  scope: "project" | "global";
  displayName: string;
  path: string;
  allocatedBytes: number;
  reclaimableBytes: number;
  sharedHardlinkBytes: number;
  files: number;
  newestMtimeMs: number | null;
  risk: "low" | "medium" | "high";
  requiresRebuild: boolean;
  requiresReinstall: boolean;
  requiresNetwork: boolean;
  recovery: string;
  evidence: string[];
}

export interface WorktreeRemovalItemView {
  worktreeId: string;
  action: "remove" | "prune";
  projectId: string | null;
  repoRoot: string;
  repoName: string;
  path: string;
  name: string;
  branch: string | null;
  head: string | null;
  baseRef: string | null;
  integrationEvidence: string;
  totalBytes: number;
  reclaimableBytes: number;
  activeState: string;
  branchPreserved: boolean;
}

export interface PlanSkip {
  candidateId: string;
  projectName: string;
  path: string;
  reasonCode: string;
  reason: string;
}

export interface PlanView {
  id: string;
  scanId: string;
  createdAtMs: number;
  expiresAtMs: number;
  confirmToken: string;
  items: PlanItemView[];
  assetItems: AssetPlanItemView[];
  worktreeItems: WorktreeRemovalItemView[];
  skipped: PlanSkip[];
  totals: { itemCount: number; freedBytes: number };
}

export interface ItemOutcome {
  candidateId: string;
  projectId: string;
  projectName: string;
  itemKind: string;
  profileLabel: string;
  triple: string | null;
  unitPath: string;
  profileDir: string;
  status: OutcomeStatus;
  reasonCode: string | null;
  reason: string | null;
  freedBytes: number;
  plannedBytes: number;
  allocatedBytes: number;
  filesDeleted: number;
  filesRemaining: number;
  sharedHardlinkBytes: number;
}

export interface ExecTotals {
  total: number;
  processed: number;
  completed: number;
  partiallyCompleted: number;
  skipped: number;
  blocked: number;
  failed: number;
  cancelled: number;
  interrupted: number;
  deletedCount: number;
  freedBytes: number;
  plannedBytes: number;
  skippedBytes: number;
  failedBytes: number;
  sharedHardlinkBytes: number;
  observedVolumeDeltaBytes: number | null;
  volumeBeforeBytes: number | null;
  volumeAfterBytes: number | null;
}

export interface ExecutionResultView {
  planId: string;
  status: PlanState;
  startedAtMs: number;
  finishedAtMs: number;
  outcomes: ItemOutcome[];
  totals: ExecTotals;
  historyError: string | null;
  errorMessage: string | null;
}

export interface HistorySummary {
  id: string;
  kind: string;
  status: string;
  startedAt: string;
  finishedAt: string | null;
  itemsTotal: number;
  itemsCompleted: number;
  itemsSkipped: number;
  itemsFailed: number;
  freedBytes: number;
  quarantinedBytes: number;
  skippedBytes: number;
  failedBytes: number;
  observedVolumeDeltaBytes: number | null;
  hardlinkSharedBytes: number;
  summary: string | null;
}

export interface HistoryItemView {
  seq: number;
  candidateId: string;
  projectName: string;
  profileLabel: string;
  path: string;
  status: string;
  freedBytes: number;
  quarantinedBytes: number;
  plannedBytes: number;
  filesDeleted: number;
  action: string | null;
  source: string | null;
  reasonCode: string | null;
  reason: string | null;
}

export interface HistoryDetail {
  summary: HistorySummary;
  items: HistoryItemView[];
}

/** Cleanable incremental session rows of a project (single source of truth). */
export function cleanableRows(project: Project | null | undefined): RustRow[] {
  if (!project?.rust) return [];
  return project.rust.profiles.flatMap((profile) =>
    profile.rows.filter(
      (row) =>
        row.kind === "incremental_unit" &&
        row.status === "cleanable" &&
        row.candidateId !== null
    )
  );
}

/** All verified cleanable Rust rows (incremental, profile and build units). */
export function allCleanableRows(
  project: Project | null | undefined
): RustRow[] {
  if (!project?.rust) return [];
  return project.rust.profiles.flatMap((profile) =>
    profile.rows.filter(
      (row) => row.status === "cleanable" && row.candidateId !== null
    )
  );
}

const candidateIdsCache = new WeakMap<Project, string[]>();
const candidateBytesCache = new WeakMap<Project, Map<string, number>>();

export function candidateIdsForProject(
  project: Project | null | undefined
): string[] {
  if (!project) return [];
  const cached = candidateIdsCache.get(project);
  if (cached) return cached;
  const ids = new Set<string>();
  for (const row of allCleanableRows(project)) {
    if (row.candidateId) ids.add(row.candidateId);
  }
  for (const asset of project.assets ?? []) {
    if (asset.cleanable && asset.scope === "project") ids.add(asset.id);
  }
  const result = Array.from(ids);
  candidateIdsCache.set(project, result);
  return result;
}

export function assetsForProject(
  project: Project | null | undefined
): AssetView[] {
  return project?.assets ?? [];
}

export function candidateBytesForProject(
  project: Project
): Map<string, number> {
  const cached = candidateBytesCache.get(project);
  if (cached) return cached;
  const map = new Map<string, number>();
  for (const row of allCleanableRows(project)) {
    if (row.candidateId) map.set(row.candidateId, row.reclaimableBytes);
  }
  for (const asset of project.assets ?? []) {
    if (asset.cleanable && asset.scope === "project") {
      map.set(asset.id, asset.reclaimableBytes);
    }
  }
  candidateBytesCache.set(project, map);
  return map;
}

/**
 * Exclusive primary operation state for a worktree record. Prefers the
 * backend-computed value and falls back to an equivalent client derivation
 * for historical snapshots created before R2.2.
 */
export function worktreeRemovableState(w: WorktreeInfo): string {
  if (w.removableState) return w.removableState;
  if (w.isMain) return "not_applicable";
  if (w.outsideRoots) return "inaccessible";
  if (w.prunable) return "prunable";
  if (!w.accessible) return "inaccessible";
  const protectedIgnored = w.ignoredProtected.filter(
    (e) => (e.class ?? (e.protected ? "protected" : "unknown")) === "protected"
  ).length;
  const unknownIgnored =
    (w.ignoredUnknownCount ?? 0) > 0
      ? (w.ignoredUnknownCount as number)
      : w.ignoredProtected.filter(
          (e) =>
            (e.class ?? (e.protected ? "protected" : "unknown")) !== "protected"
        ).length;
  if (
    w.locked ||
    w.conflictedCount > 0 ||
    w.dirtyCount > 0 ||
    w.stagedCount > 0 ||
    w.untrackedCount > 0 ||
    protectedIgnored > 0 ||
    w.building ||
    w.activeState === "active" ||
    w.hasSubmodule === true
  ) {
    return "blocked";
  }
  if (w.detached || !w.branch || !w.branchFull) return "needs_review";
  if (w.integration === "suspect" || w.integration === "unknown")
    return "needs_review";
  if (w.integration === "unmerged") return "blocked";
  if (w.integration === "not_applicable") return "not_applicable";
  if (w.gitStatusUnknown) return "needs_review";
  if (unknownIgnored > 0)
    return w.buildCandidates > 0 ? "pre_clean" : "blocked";
  if (w.activeState !== "managed_idle") return "needs_review";
  if (!w.baseRef || !w.head) return "needs_review";
  return "removable";
}

export function findProjectById(
  scan: ScanSnapshot | null,
  id: string | null | undefined
): Project | null {
  if (!scan || !id) return null;
  return scan.projects.find((project) => project.id === id) ?? null;
}

export function candidateRowById(
  project: Project | null | undefined,
  candidateId: string
): RustRow | null {
  return (
    cleanableRows(project).find((row) => row.candidateId === candidateId) ??
    null
  );
}

export function formatAssetKindLabel(kind: string, locale = "en"): string {
  const zh: Record<string, string> = {
    rust_profile_artifacts: "Rust Profile 构建产物",
    rust_build_artifacts: "Rust 已验证构建单元",
    node_modules: "Node.js 依赖目录 node_modules",
    node_cache: "Node.js 工具缓存",
    python_venv: "Python 虚拟环境",
    python_cache: "Python 缓存",
    swift_build: "SwiftPM .build",
    global_pnpm: "pnpm Store",
    global_npm: "npm 缓存",
    global_cargo: "Cargo 缓存",
    global_go_build: "Go 构建缓存",
    global_pip: "pip 缓存",
    global_uv: "uv 缓存",
    electron_cache: "Electron 缓存",
    xcode_derived_data: "Xcode DerivedData",
  };
  const en: Record<string, string> = {
    rust_profile_artifacts: "Rust build artifacts",
    rust_build_artifacts: "Rust verified build units",
    node_modules: "Node.js node_modules",
    node_cache: "Node.js tool cache",
    python_venv: "Python virtualenv",
    python_cache: "Python cache",
    swift_build: "SwiftPM .build",
    global_pnpm: "pnpm Store",
    global_npm: "npm cache",
    global_cargo: "Cargo cache",
    global_go_build: "Go Build Cache",
    global_pip: "pip Cache",
    global_uv: "uv cache",
    electron_cache: "Electron cache",
    xcode_derived_data: "Xcode DerivedData",
  };
  const table = locale === "zh" ? zh : en;
  if (table[kind]) return table[kind];
  return kind.replace(/_/g, " ");
}
