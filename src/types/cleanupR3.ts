// R3–Final cleanup wire types (mirror serde JSON from muxlayer-cleanup and
// the Tauri cleanup adapter; all payloads are camelCase).

export interface JobView {
  scanId: string | null;
  state: string;
  generation: number;
  stale: boolean;
  startedAtMs: number;
  finishedAtMs: number | null;
  elapsedMs: number;
  phase: string;
  message: string | null;
  scanned: number;
  total: number;
  matched: number;
  bytes: number;
  errors: number;
  warnings: number;
}

// ---------------- Applications (R3) ----------------

export interface AppSize {
  allocatedBytes: number;
  logicalBytes: number;
  files: number;
  sizeKnown: boolean;
}

export interface AppInfo {
  id: string;
  name: string;
  bundleId: string | null;
  version: string | null;
  buildVersion: string | null;
  path: string;
  bundleDir: string;
  isSystem: boolean;
  isSelf: boolean;
  isRunning: boolean;
  runningKnown: boolean;
  size: AppSize;
  signed: boolean | null;
  teamId: string | null;
  signer: string | null;
  source: string;
  sourceDetail: string | null;
  lastUsedMs: number | null;
  officialUninstall: boolean;
  officialReasons: string[];
  incompleteBundle: boolean;
  hasMasReceipt: boolean;
  sensitive: boolean;
  protected: boolean;
  protectedReason: string | null;
  blockedReasons: string[];
  uninstallable: boolean;
  batchEligible: boolean;
  sameBundleCopies: string[];
  evidenceState:
    | "discovered"
    | "ownership_verified"
    | "running"
    | "shared"
    | "conflicting"
    | "unknown"
    | "stale";
}

export interface AppsView {
  apps: AppInfo[];
  scannedAtMs: number | null;
  runningKnown: boolean;
  stale: boolean;
  errors: string[];
  generation: number;
  loaded: boolean;
  enriched: boolean;
}

export interface AssociationItem {
  id: string;
  path: string;
  label: string;
  category: string;
  evidence: string;
  confidence: string;
  tier: string;
  kind: string;
  risk: string;
  sizeKnown: boolean;
  accessible: boolean;
  allocatedBytes: number;
  logicalBytes: number;
  files: number;
  mtimeMs: number | null;
  selectable: boolean;
  defaultSelectedDeep: boolean;
  batchAllowed: boolean;
  shared: boolean;
  sharedReasons: string[];
  protected: boolean;
  protectedReason: string | null;
  systemLevel: boolean;
  reason: string;
  notes: string[];
}

export interface AssociationScan {
  appId: string;
  appPath: string;
  appRunning: boolean;
  runningKnown: boolean;
  scannedAtMs: number;
  items: AssociationItem[];
  warnings: string[];
  groupClaimsComplete: boolean;
}

export interface AssociationView {
  app: AppInfo;
  scan: AssociationScan;
  stale: boolean;
  generation: number;
}

export interface LeftoverItem {
  id: string;
  path: string;
  label: string;
  category: string;
  evidence: string;
  confidence: string;
  risk: string;
  kind: string;
  sizeKnown: boolean;
  accessible: boolean;
  allocatedBytes: number;
  logicalBytes: number;
  files: number;
  mtimeMs: number | null;
  selectable: boolean;
  shared: boolean;
  protected: boolean;
  protectedReason: string | null;
  systemLevel: boolean;
  reason: string;
  notes: string[];
}

export interface LeftoverScan {
  items: LeftoverItem[];
  scannedAtMs: number;
  warnings: string[];
  truncated: boolean;
}

export interface LeftoverView {
  scan: LeftoverScan;
  stale: boolean;
  generation: number;
  scannedAtMs: number;
}

// ---------------- Smart cleanup (R4) ----------------

export interface RuleDef {
  id: string;
  version: number;
  category: string;
  nameKey: string;
  tier: string;
  defaultMode: string;
  batchAllowed: boolean;
  recoverable: boolean;
  action: string;
  minAgeDays: number;
  explanationKey: string;
  platform: string;
}

export interface SmartScope {
  temp: boolean;
  appCache: boolean;
  cacheGeneric: boolean;
  logs: boolean;
  crashReports: boolean;
  browserCache: boolean;
  installers: boolean;
  leftovers: boolean;
}

export interface SmartItem {
  id: string;
  ruleId: string;
  ruleVersion: number;
  category: string;
  name: string;
  path: string;
  kind: string;
  tier: string;
  risk: string;
  evidence: string;
  confidence: string;
  defaultSelected: boolean;
  batchAllowed: boolean;
  selectable: boolean;
  recoverable: boolean;
  action: string;
  sizeKnown: boolean;
  accessible: boolean;
  allocatedBytes: number;
  logicalBytes: number;
  files: number;
  mtimeMs: number | null;
  scanIdentity?: {
    dev: number;
    ino: number;
    size: number;
    blocks: number;
    mtimeMs: number;
    regular: boolean;
  } | null;
  reason: string;
  impact: string;
  guard: string;
  appBundleId: string | null;
  blocked: boolean;
  blockedReason: string | null;
  protected: boolean;
  notes: string[];
}

export interface CategorySummary {
  category: string;
  itemCount: number;
  selectableCount: number;
  defaultCount: number;
  defaultBytes: number;
  selectableBytes: number;
  totalBytes: number;
  ruleIds: string[];
}

export interface TrashInfo {
  path: string;
  exists: boolean;
  sizeKnown: boolean;
  accessible: boolean;
  allocatedBytes: number;
  logicalBytes: number;
  files: number;
  warning: string | null;
}

export interface SmartScan {
  scanId: string;
  scannedAtMs: number;
  rulesVersion: string;
  items: SmartItem[];
  categories: CategorySummary[];
  warnings: string[];
  runningKnown: boolean;
  protectedCount: number;
  inaccessibleCount: number;
  blockedCount: number;
  defaultBytes: number;
  selectableBytes: number;
  totalBytes: number;
  trash: TrashInfo;
}

export interface SmartView {
  job: JobView;
  stale: boolean;
  generation: number;
  scan: SmartScan | null;
  rules: RuleDef[];
  scope: SmartScope;
}

export interface TrashPurgeHistory {
  id: string;
  status: string;
  freedBytes: number;
  skipped: number;
  failed: number;
  cancelled: boolean;
  entries: number;
}

// ---------------- Disk analysis (R5-A) ----------------

export interface VolumeInfo {
  path: string;
  mountPoint: string;
  device: string | null;
  fsType: string;
  totalBytes: number;
  freeBytes: number;
  availableBytes: number;
  usedBytes: number;
  readOnly: boolean;
  local: boolean;
  network: boolean;
}

export interface DiskErrorCounts {
  permissionDenied: number;
  notFound: number;
  other: number;
  skippedMounts?: number;
  skippedDirs?: number;
  truncated?: boolean;
  samples?: DiskErrorSample[];
  skippedSpecialPaths?: number;
  skippedCloudPlaceholders?: number;
  hardlinkAliases?: number;
}

export interface DiskErrorSample {
  path: string;
  kind: string;
  message: string;
}

export interface DiskSnapshotMeta {
  scanId: string;
  root: string;
  scannedAtMs: number;
  durationMs: number;
  state: string;
  cancelled: boolean;
  totalLogicalBytes: number;
  totalAllocatedBytes: number;
  totalFiles: number;
  totalDirs: number;
  totalSymlinks: number;
  inaccessibleDirs: number;
  errors: DiskErrorCounts;
  cloneUncertain: boolean;
  fsType: string;
  readOnlyVolume: boolean;
  localVolume: boolean;
  networkVolume: boolean;
  refreshedAtMs: number | null;
  version: number;
  coverage?: ScanCoverage;
}

export interface DiskOverview {
  volume: VolumeInfo | null;
  volumes: VolumeInfo[];
  homeVolume: VolumeInfo | null;
  snapshotMeta: DiskSnapshotMeta | null;
}

export interface DiskStateView {
  job: JobView;
  stale: boolean;
  generation: number;
  meta: DiskSnapshotMeta | null;
  overview: DiskOverview;
  scope?: ResolvedScope | null;
}

export interface DiskCategoryBytes {
  key: string;
  allocatedBytes: number;
}

export interface DiskCrumb {
  id: number;
  name: string;
  path: string;
}

export interface DiskNodeView {
  id: number;
  path: string;
  name: string;
  parent: number | null;
  depth: number;
  allocatedBytes: number;
  logicalBytes: number;
  hardlinkedBytes: number;
  fileCount: number;
  dirCount: number;
  symlinkCount: number;
  inaccessibleCount: number;
  package: boolean;
  mountPoint: boolean;
  childCount: number;
  categories: DiskCategoryBytes[];
  crumbs: DiskCrumb[];
  isRoot: boolean;
}

export interface DiskChildView {
  id: number;
  name: string;
  path: string;
  kind: string;
  allocatedBytes: number;
  logicalBytes: number;
  fileCount: number;
  dirCount: number;
  share: number;
  package: boolean;
  mountPoint: boolean;
  inaccessibleCount: number;
}

export interface DiskChildrenView {
  node: DiskNodeView;
  children: DiskChildView[];
  total: number;
  offset: number;
  limit: number;
  sort: string;
}

export interface DiskNodeResponse {
  job: JobView;
  stale: boolean;
  meta: DiskSnapshotMeta;
  view: DiskChildrenView;
}

// ---------------- Large files (R5-B) ----------------

export interface LargeFile {
  id: string;
  path: string;
  name: string;
  dir: string;
  root: string;
  sizeBytes: number;
  logicalBytes: number;
  mtimeMs: number;
  fileType: string;
  extension: string;
  protected: boolean;
  protectedReasons: string[];
  warningTags: string[];
  selectable: boolean;
  dev: number;
  ino: number;
  nlink: number;
  blocks: number;
}

export interface LargeQueryResult {
  items: LargeFile[];
  total: number;
  offset: number;
  limit: number;
  sort: string;
  selectableTotalBytes: number;
  allTotalBytes: number;
}

export interface LargeView {
  job: JobView;
  scannedAtMs?: number;
  stale: boolean;
  generation: number;
  loaded: boolean;
  state: string;
  cancelled: boolean;
  durationMs: number;
  roots: string[];
  minSizeBytes: number;
  scannedFiles: number;
  totalFound: number;
  truncated: boolean;
  warnings: string[];
  invalidRoots: string[];
  errors: DiskErrorCounts;
  query: LargeQueryResult;
  typeKeys: string[];
  sizePresets: number[];
  maxCandidates: number;
  coverage?: ScanCoverage | null;
  counters?: ScanCounters;
  scope?: ResolvedScope | null;
  fingerprintStats?: DupFingerprintStats;
}

export interface DupFingerprintStats {
  cacheUsed: boolean;
  sampleHits: number;
  sampleMisses: number;
  fullHits: number;
  fullMisses: number;
  fullHashReads: number;
  bytesHashed: number;
  bytesReusedEstimate: number;
  bytesSkippedCompare: number;
  entriesUpdated: number;
}

export interface LargeQuery {
  minSizeBytes?: number;
  maxSizeBytes?: number;
  modifiedAfterMs?: number;
  modifiedBeforeMs?: number;
  typeFilter?: string;
  query?: string;
  sort?: string;
  offset?: number;
  limit?: number;
}

// ---------------- Duplicates (R5-C) ----------------

export interface FileIdentity {
  dev: number;
  ino: number;
  size: number;
  mtimeNs: number;
  nlink: number;
  blocks: number;
  regular: boolean;
}

export interface DupCopy {
  path: string;
  name: string;
  dir: string;
  sizeBytes: number;
  allocatedBytes: number;
  mtimeMs: number;
  identity: FileIdentity;
  warningTags: string[];
  /** Other paths that are hard links to the same file object (not copies). */
  hardlinkPaths?: string[];
  selectable: boolean;
  recommendedKeep: boolean;
}

export interface DupGroup {
  id: string;
  sha256: string;
  sizeBytes: number;
  totalLogicalBytes: number;
  totalAllocatedBytes: number;
  reclaimableEstimatedBytes: number;
  cloneUncertain: boolean;
  keepIndex: number;
  copies: DupCopy[];
}

export interface DupHardlinkGroup {
  id: string;
  dev: number;
  ino: number;
  sizeBytes: number;
  allocatedBytes: number;
  paths: string[];
  note: string;
}

export interface DupErrorCounts {
  permissionDenied: number;
  notFound: number;
  other: number;
  skippedDirs: number;
  unconfirmed: number;
  skippedSpecialPaths?: number;
  skippedCloudPlaceholders?: number;
  skippedScanExcluded?: number;
}

export interface DupesView {
  job: JobView;
  scannedAtMs?: number;
  stale: boolean;
  generation: number;
  loaded: boolean;
  state: string;
  cancelled: boolean;
  durationMs: number;
  roots: string[];
  minSizeBytes: number;
  totalGroups: number;
  duplicateFileCount: number;
  reclaimableEstimatedBytes: number;
  totalHardlinkGroups: number;
  candidatesScanned: number;
  unconfirmedCount: number;
  bytesHashed: number;
  truncated: boolean;
  maxGroups: number;
  warnings: string[];
  invalidRoots: string[];
  errors: DupErrorCounts;
  cloneUncertain: boolean;
  groups: DupGroup[];
  hardlinkGroups: DupHardlinkGroup[];
  offset: number;
  limit: number;
  query: string;
  coverage?: ScanCoverage | null;
  counters?: ScanCounters;
  scope?: ResolvedScope | null;
}

export interface DupRemovalRequest {
  groupId: string;
  keepPath: string;
  removePaths: string[];
}

// ---------------- File plans / quarantine ----------------

export interface FilePlanItemView {
  id: string;
  title: string;
  path: string;
  kind: string;
  source: string;
  ruleId: string;
  category: string;
  risk: string;
  tier: string;
  reason: string;
  evidence: string;
  recoverable: boolean;
  allocatedBytes: number;
  logicalBytes: number;
  files: number;
  mode: string;
  groupId: string | null;
  appBundleId: string | null;
  entryId: string | null;
}

export interface FilePlanTotals {
  items: number;
  allocatedBytes: number;
  logicalBytes: number;
  files: number;
}

export interface FilePlanView {
  id: string;
  token: string;
  createdAtMs: number;
  expiresAtMs: number;
  source: string;
  title: string;
  state: string;
  items: FilePlanItemView[];
  totals: FilePlanTotals;
  notes: string[];
}

export interface FilePlanOutcome {
  seq: number;
  itemId: string;
  title: string;
  path: string;
  action: string;
  status: string;
  freedBytes: number;
  quarantinedBytes: number;
  filesDeleted: number;
  reasonCode: string | null;
  reason: string | null;
  entryId: string | null;
  groupId: string | null;
}

export interface FilePlanResultTotals {
  items: number;
  completed: number;
  partiallyCompleted: number;
  skipped: number;
  blocked: number;
  failed: number;
  cancelled: number;
  freedBytes: number;
  quarantinedBytes: number;
  skippedBytes: number;
  failedBytes: number;
  filesDeleted: number;
}

export interface FilePlanResult {
  planId: string;
  source: string;
  title: string;
  status: string;
  startedAtMs: number;
  finishedAtMs: number;
  outcomes: FilePlanOutcome[];
  totals: FilePlanResultTotals;
  observedVolumeDeltaBytes: number | null;
  historyError: string | null;
  errorMessage: string | null;
}

export interface QuarantineEntryView {
  entryId: string;
  planId: string;
  itemId: string;
  kind: string;
  source: string;
  title: string;
  category: string;
  ruleId: string;
  risk: string;
  reason: string;
  originalPath: string;
  quarantinePath: string;
  bytes: number;
  logicalBytes: number;
  files: number;
  state: string;
  error: string | null;
  createdAt: string;
  restoredAt: string | null;
  purgedAt: string | null;
  present: boolean;
  recoverable: boolean;
}

export interface QuarantineListView {
  entries: QuarantineEntryView[];
  count: number;
  totalCount?: number;
  activeCount: number;
  activeBytes: number;
  autoPurgeDays: number;
}

// ---------------- Startup (R6) ----------------

export interface StartupItem {
  id: string;
  name: string;
  label: string | null;
  kind: string;
  domain: string;
  path: string;
  program: string | null;
  associatedApp: string | null;
  bundleId: string | null;
  appInstalled: boolean | null;
  isSystem: boolean;
  signer: string | null;
  teamId: string | null;
  signed: boolean | null;
  state: string;
  statusKnown: boolean;
  runningPid: number | null;
  attention: boolean;
  attentionReasons: string[];
  runAtLoad: boolean | null;
  keepAlive: boolean | null;
  btmStatus: string | null;
  launchType: string;
  capability: string;
  actionHint: string;
  notes: string[];
}

export interface StartupCounts {
  total: number;
  running: number;
  loadedNotRunning: number;
  notLoaded: number;
  orphan: number;
  targetMissing: number;
  invalid: number;
  unknown: number;
  enabledLoginItems: number;
  disabledLoginItems: number;
  attention: number;
  userAgents: number;
  globalAgents: number;
  daemons: number;
  appComponents: number;
  loginItems: number;
  systemItems: number;
}

export interface CapabilityRow {
  capability: string;
  descriptionKey: string;
  appliesTo: string[];
  status: string;
}

export interface StartupScan {
  scanId: string;
  scannedAtMs: number;
  durationMs: number;
  items: StartupItem[];
  counts: StartupCounts;
  warnings: string[];
  btmReadable: boolean;
  btmRecordCount: number;
  guiStatusKnown: boolean;
  capabilities: CapabilityRow[];
  osVersion: string | null;
}

export interface StartupView {
  scan: StartupScan;
  stale: boolean;
  generation: number;
  uid: number;
  loginItemsGuidanceOnly: boolean;
}

// ---------------- Overview ----------------

export interface ModuleStatus {
  loaded: boolean;
  stale: boolean;
  lastScanAtMs: number | null;
  state: string;
}

export interface OverviewView {
  volume: VolumeInfo | null;
  quarantineCount: number;
  quarantineBytes: number;
  trash: TrashInfo;
  recentHistory: import("./cleanup").HistorySummary[];
  apps: ModuleStatus;
  appsCount: number;
  smart: ModuleStatus;
  smartDefaultBytes: number;
  smartSelectableBytes: number;
  smartDefaultCount: number;
  smartItemCount: number;
  dev: ModuleStatus;
  devProjectCount: number;
  devProjectBytes: number;
  devRecommendedBytes: number;
  devProtectedProjects: number;
  recommendedCleanupBytes: number;
  diskScan: ModuleStatus;
  diskRoot: string | null;
  diskTotalAllocatedBytes: number;
  diskInaccessible: number;
  large: ModuleStatus;
  largeTotalFound: number;
  largeTotalBytes: number;
  dupes: ModuleStatus;
  dupesGroups: number;
  dupesReclaimableBytes: number;
  startup: ModuleStatus;
  startupTotal: number;
  startupAttention: number;
  devSnapshotSavedAt: string | null;
  protectionsCount: number;
  generation: number;
  warnings: string[];
}

// ---------------- R7 unified scope / coverage / cache ----------------

export type ScanScopeKind = "entireMac" | "home" | "volumes" | "directories";

export interface ScanScope {
  kind: ScanScopeKind;
  volumes: string[];
  directories: string[];
  exclusions: string[];
}

export interface VolumeView {
  id: string;
  name: string;
  mountPoint: string;
  path: string;
  device: string | null;
  fsType: string;
  totalBytes: number;
  freeBytes: number;
  availableBytes: number;
  usedBytes: number;
  readOnly: boolean;
  local: boolean;
  network: boolean;
  internal: boolean;
  external: boolean;
  system: boolean;
  data: boolean;
  virtualFs: boolean;
  timeMachine: boolean;
  mounted: boolean;
  accessible: boolean;
  selectable: boolean;
  role: string;
  volumeGroup: string | null;
  skipReason: string | null;
}

export interface ResolvedScope {
  kind: ScanScopeKind;
  labelKey: string;
  roots: string[];
  rootsDisplay: string[];
  volumeIds: string[];
  exclusions: string[];
  skippedVolumes: VolumeView[];
  warnings: string[];
  fingerprint: string;
}

export interface ScopeInfoView {
  scope: ScanScope;
  resolved: ResolvedScope;
  fallbackUsed: boolean;
}

export interface PermissionDeniedGroup {
  category: string;
  count: number;
  samples: string[];
}

export interface PhaseTiming {
  phase: string;
  elapsedMs: number;
}

export interface ScanCounters {
  directoriesEnumerated: number;
  filesEnumerated: number;
  metadataLookups: number;
  cacheHits: number;
  cacheMisses: number;
  bytesRead: number;
  hashBytesRead: number;
  snapshotReused: boolean;
  snapshotReuseReason: string | null;
  fullRescanCount: number;
  incrementalRefreshCount: number;
  ipcBytes: number;
  elapsedMs: number;
  phases: PhaseTiming[];
}

export interface ScanCoverage {
  scopeKind: string;
  scopeLabelKey: string;
  scopeFingerprint: string;
  rootsScanned: string[];
  rootsDisplay: string[];
  volumeIds: string[];
  volumesDiscovered: number;
  volumesScanned: number;
  skippedVolumes: string[];
  exclusions: string[];
  directoriesChecked: number;
  filesChecked: number;
  totalAllocatedBytes: number;
  totalLogicalBytes: number;
  skippedItems: number;
  permissionDeniedDirs: number;
  systemProtectedSkips: number;
  userExcludedItems: number;
  cloudPlaceholders: number;
  specialPathSkips: number;
  unknownUnattributedBytes: number | null;
  complete: boolean;
  partialReason: string | null;
  permissionGroups: PermissionDeniedGroup[];
  snapshotId: string | null;
  snapshotMinRecordedBytes: number;
  recordedFiles?: number;
  recordedAllocatedBytes?: number;
  recordedLogicalBytes?: number;
  totalsBasis?: string;
  treeTruncated?: boolean;
  treeNodesMaterialized?: number;
  treeNodesOmitted?: number;
  snapshotTruncated?: boolean;
  counters: ScanCounters;
}

export interface SnapshotStatusView {
  loaded: boolean;
  meta: Record<string, unknown> | null;
  valid: boolean;
  invalidReason: string | null;
  counters: ScanCounters | null;
  resolved: ResolvedScope | null;
  recordCount: number;
}

export interface IncrementalRefreshStats {
  dirsEnumerated: number;
  filesChecked: number;
  addedFiles: number;
  removedFiles: number;
  updatedFiles: number;
  addedDirs: number;
  removedDirs: number;
  durationMs: number;
  version: number;
}

export interface IncrementalRefreshResult {
  stats: IncrementalRefreshStats;
  meta: Record<string, unknown>;
}
