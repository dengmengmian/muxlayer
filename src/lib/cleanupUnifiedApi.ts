// R9 Batch A unified scan coordinator + persistent index IPC wrapper.
// Uses invoke directly (commands registered in build_specta), keeping payload
// types local to this module; failures are normalized like cleanupR3Api.

import { invoke } from "@tauri-apps/api/core";
import type { FilePlanView } from "@/types/cleanupR3";
import type { AppError } from "@/lib/api";

function normalize(error: unknown): AppError {
  if (error && typeof error === "object" && "message" in error) {
    const e = error as Partial<AppError>;
    return {
      code: String(e.code ?? "UNKNOWN"),
      message: String(e.message ?? ""),
      detail: e.detail ?? undefined,
      suggestion: e.suggestion ?? undefined,
    };
  }
  if (typeof error === "string") return { code: "UNKNOWN", message: error };
  return { code: "UNKNOWN", message: "清理扫描操作失败" };
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    throw normalize(e);
  }
}

async function callJson<T>(
  cmd: string,
  args?: Record<string, unknown>
): Promise<T> {
  const raw = await call<string>(cmd, args);
  try {
    return JSON.parse(raw) as T;
  } catch {
    throw {
      code: "PAYLOAD_INVALID",
      message: "扫描索引返回了无法解析的数据",
    } as AppError;
  }
}

export interface PreviewDirectory {
  path: string;
  allocatedBytes: number;
  logicalBytes: number;
  files: number;
  dirs: number;
}

export interface PreviewFile {
  path: string;
  allocatedBytes: number;
  logicalBytes: number;
  modifiedMs: number | null;
}

export interface PreviewProject {
  path: string;
  markers: string[];
}

export interface PreviewCategory {
  key: string;
  allocatedBytes: number;
  logicalBytes: number;
  files: number;
}

/** Bounded preview of entries observed during the current real scan. */
export interface ProvisionalPreview {
  scope: string;
  state: string;
  sequence: number;
  updatedAtMs: number;
  elapsedMs: number;
  entries: number;
  files: number;
  dirs: number;
  symlinks: number;
  other: number;
  logicalBytes: number;
  allocatedBytes: number;
  unknownFiles: number;
  permissionDenied: number;
  topDirectories: PreviewDirectory[];
  topFiles: PreviewFile[];
  projectCount: number;
  projectCountCapped: boolean;
  projects: PreviewProject[];
  cacheCategories: PreviewCategory[];
}

export interface GlobalCandidateAccounting {
  logicalBytes: number;
  attributedBytes: number;
  allocatedBytes: number;
  sharedBytes: number;
  unknownBytes: number;
  protectedBytes: number;
  eligibleBytes: number;
  recommendedBytes: number;
  selectedBytes: number;
  estimatedReclaimableBytes: number;
  quarantinedBytes: number;
  purgedBytes: number;
  observedVolumeDeltaBytes: number | null;
  filesSelected: number;
  selectedCandidates: number;
  blockedCandidates: string[];
  confidence: string;
}

export interface GlobalCandidateView {
  candidateId: string;
  sourceModules: string[];
  matchedRules: string[];
  path: string;
  kind: "file" | "dir";
  risk: "low" | "medium" | "high";
  protection: "allowed" | "protected";
  eligible: boolean;
  defaultSelected: boolean;
  keepPath?: string | null;
  duplicateGroup?: string | null;
  accounting: {
    logicalBytes: number;
    allocatedBytes: number;
    estimatedReclaimableBytes: number;
    files: number;
    confidence: string;
  };
}

export interface GlobalCandidatesView {
  candidates: GlobalCandidateView[];
  accounting: GlobalCandidateAccounting;
  selectedIds: string[];
  sourceCounts: Record<string, number>;
  loadedSources: string[];
}

export async function globalCandidatesView(
  selectedIds?: string[]
): Promise<GlobalCandidatesView> {
  const raw = await call<string>("cleanup_global_candidates_view", {
    selectedIdsJson: selectedIds ? JSON.stringify(selectedIds) : null,
  });
  return JSON.parse(raw) as GlobalCandidatesView;
}

export async function globalSelectionSet(
  selectedIds: string[]
): Promise<GlobalCandidatesView> {
  const raw = await call<string>("cleanup_global_selection_set", {
    selectedIdsJson: JSON.stringify(selectedIds),
  });
  return JSON.parse(raw) as GlobalCandidatesView;
}

/** Create the authoritative unified cleanup plan from selected global
 * candidate ids (or the stored global selection when omitted). The returned
 * FilePlanView is consumed by the existing FilePlanDialog/execution flow. */
export async function globalPlanCreate(
  selectedIds?: string[]
): Promise<FilePlanView> {
  const raw = await call<string>("cleanup_global_plan_create", {
    selectedIdsJson:
      selectedIds === undefined ? null : JSON.stringify(selectedIds),
  });
  return JSON.parse(raw) as FilePlanView;
}

export type UnifiedModuleState =
  | "pending"
  | "running"
  | "done"
  | "failed"
  | "cancelled"
  | "skipped";

export interface ScanMetrics {
  scopeFingerprint?: string;
  scanMode?: string | null;
  indexElapsedMs?: number;
  directoriesEnumerated?: number;
  entriesObserved?: number;
  filesObserved?: number;
  uniqueFileObjects?: number;
  metadataBackfills?: number;
  bulkFallbackDirs?: number;
  duplicateDirectoryVisits?: number;
  indexErrors?: number;
  indexBytes?: number;
  externalSubprocessCount?: number;
  modulesSkippedUnchanged?: boolean;
  diskDerivedFromIndex?: boolean;
  firstResultMs?: number | null;
  firstProvisionalMs?: number | null;
  provisionalUpdates?: number;
  moduleMs?: Record<string, number>;
  filesystemAccess?: Record<string, unknown> | null;
  phaseMs?: Record<string, number>;
  eventsReceived?: number;
  eventsMerged?: number;
  eventsCoalesced?: number;
  eventsIgnoredInternal?: number;
  eventsIgnoredExcluded?: number;
  directoriesRefreshed?: number;
  subtreesRefreshed?: number;
  entriesRefreshed?: number;
  scopeReconciliations?: number;
  fullRebuilds?: number;
  fallbackReasons?: string[];
  accountingMode?: string | null;
}

export interface UnifiedScanStatus {
  jobId: string;
  state: "running" | "completed" | "partial" | "cancelled" | "failed";
  phase: string;
  scopeFingerprint?: string;
  startedAtMs: number;
  finishedAtMs: number | null;
  elapsedMs: number;
  errorCode: string | null;
  errorMessage: string | null;
  modules: Record<string, { state: UnifiedModuleState; message: string | null }>;
  indexGeneration: number | null;
  indexScopes: Array<{
    scopeFingerprint: string;
    rootPath: string;
    volumeId: string;
    activeGeneration: number;
    updatedMs: number;
  }>;
  accounting: AccountingSummary | null;
  indexMode: string | null;
  indexFellBackToFull: boolean;
  indexFallbackReason: string | null;
  watcherUnavailable?: boolean;
  watcherError?: string | null;
  coverage?: unknown[];
  metrics?: ScanMetrics;
  provisional?: ProvisionalPreview | null;
  cancelRequested?: boolean;
}

export interface AccountingSummary {
  accountingVersion: number;
  logicalBytes: number;
  attributedBytes: number;
  allocatedBytes: number;
  sharedBytes: number;
  unknownBytes: number;
  eligibleBytes: number;
  recommendedBytes: number;
  selectedBytes: number;
  /** Physical-layer estimate if the whole scope were removed; never a cleanup
   * recommendation and never shown as user-reclaimable space. */
  estimatedPhysicalReleasableBytes: number;
  quarantinedBytes: number;
  purgedBytes: number;
  observedVolumeDeltaBytes: number | null;
  confidence: string;
  files: number;
  dirs: number;
  symlinks: number;
  hardlinksDeduped: number;
  cloneAliases: number;
}

export interface IndexStatusView {
  available: boolean;
  path: string;
  dbBytes: number;
  schemaVersion?: number;
  scopes: Array<{
    scopeFingerprint: string;
    rootPath: string;
    volumeId: string;
    journalKind: string;
    activeGeneration: number;
    updatedMs: number;
    summary: AccountingSummary | null;
  }>;
  summary: AccountingSummary | null;
  updatedMs?: number;
}

export interface IndexChildrenPage {
  dirId: number;
  path: string;
  total: number;
  offset: number;
  limit: number;
  rows: Array<{
    name: string;
    kind: number;
    kindLabel: string;
    fileObjectId: number | null;
    childDirId: number | null;
    allocatedBytes: number;
    logicalBytes: number;
    totalAllocated: number;
    fileCount: number;
    dirCount: number;
    allocatedKnown: boolean;
  }>;
}

export interface IndexFileRow {
  fileId: number;
  dirId: number;
  name: string;
  path: string;
  allocatedBytes: number;
  logicalBytes: number;
  allocatedKnown: boolean;
  nlink: number;
  nlinkKnown: boolean;
  cloneShared: boolean;
  mtimeNs: number | null;
  entryCount: number;
}

export interface IndexFilesPage {
  offset: number;
  limit: number;
  total: number;
  rows: IndexFileRow[];
}

export interface IndexSyncInfo {
  scopes: UnifiedScanStatus["indexScopes"];
  accounting: AccountingSummary;
  generation: number | null;
  mode: string | null;
  fellBackToFull: boolean;
  fallbackReason: string | null;
}

export const cleanupUnifiedApi = {
  start: (scopeJson?: string | null, forceFull?: boolean) =>
    callJson<UnifiedScanStatus>("cleanup_unified_scan_start", {
      scopeJson: scopeJson ?? null,
      forceFull: forceFull ?? null,
    }),
  status: () =>
    callJson<UnifiedScanStatus | null>("cleanup_unified_scan_status"),
  cancel: () => call<boolean>("cleanup_unified_scan_cancel"),
  indexStatus: () => callJson<IndexStatusView>("cleanup_index_status"),
  indexSummary: () => callJson<AccountingSummary>("cleanup_index_summary"),
  indexChildren: (input: {
    scopeFingerprint?: string | null;
    path?: string | null;
    dirId?: number | null;
    offset?: number;
    limit?: number;
    sort?: string;
  }) =>
    callJson<IndexChildrenPage>("cleanup_index_children", {
      scopeFingerprint: input.scopeFingerprint ?? null,
      path: input.path ?? null,
      dirId: input.dirId ?? null,
      offset: input.offset ?? 0,
      limit: input.limit ?? 100,
      sort: input.sort ?? "size",
    }),
  indexFiles: (input: {
    scopeFingerprint?: string | null;
    offset?: number;
    limit?: number;
    minBytes?: number;
  }) =>
    callJson<IndexFilesPage>("cleanup_index_files", {
      scopeFingerprint: input.scopeFingerprint ?? null,
      offset: input.offset ?? 0,
      limit: input.limit ?? 100,
      minBytes: input.minBytes ?? 0,
    }),
  indexTop: (input: {
    scopeFingerprint?: string | null;
    kind: "files" | "dirs";
    limit?: number;
  }) =>
    callJson<unknown>("cleanup_index_top", {
      scopeFingerprint: input.scopeFingerprint ?? null,
      kind: input.kind,
      limit: input.limit ?? 100,
    }),
  indexLookup: (input: {
    scopeFingerprint?: string | null;
    identityHi?: number;
    identityLo: number;
  }) =>
    callJson<unknown | null>("cleanup_index_lookup", {
      scopeFingerprint: input.scopeFingerprint ?? null,
      identityHi: input.identityHi ?? 0,
      identityLo: input.identityLo,
    }),
  indexRefresh: (scopeJson?: string | null) =>
    callJson<IndexSyncInfo>("cleanup_index_refresh", {
      scopeJson: scopeJson ?? null,
    }),
  indexReset: () => call<boolean>("cleanup_index_reset"),
};
