// R3–Final cleanup IPC wrapper. Uses `invoke` directly (commands are
// registered in Rust `collect_commands!`); payloads cross IPC as JSON strings
// in the same convention as the existing cleanupApi module.

import { invoke } from "@tauri-apps/api/core";
import type { AppError } from "@/lib/api";
import type { ProtectionRule } from "@/types/cleanup";
import type {
  AppsView,
  AssociationView,
  CapabilityRow,
  DiskNodeResponse,
  DiskStateView,
  DupRemovalRequest,
  IncrementalRefreshResult,
  DupesView,
  FilePlanResult,
  FilePlanView,
  JobView,
  LargeQuery,
  LargeView,
  LeftoverView,
  OverviewView,
  QuarantineEntryView,
  QuarantineListView,
  ResolvedScope,
  ScanScope,
  ScopeInfoView,
  SmartView,
  SnapshotStatusView,
  StartupView,
  TrashInfo,
  TrashPurgeHistory,
  VolumeView,
} from "@/types/cleanupR3";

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
  return { code: "UNKNOWN", message: "清理操作失败" };
}

async function call<T>(
  cmd: string,
  args?: Record<string, unknown>
): Promise<T> {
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
      message: "清理功能返回了无法解析的数据",
    } as AppError;
  }
}

export function appErrorText(error: unknown): string {
  const e = normalize(error);
  return e.message || "操作失败";
}

export function appErrorCode(error: unknown): string {
  return normalize(error).code;
}

export function appErrorInfo(error: unknown): AppError {
  return normalize(error);
}

export const cleanupR3Api = {
  // Overview
  overview: () => callJson<OverviewView>("cleanup_overview"),
  // Apps
  appsRefresh: () => callJson<AppsView>("cleanup_apps_refresh"),
  appsRefreshLight: () => callJson<AppsView>("cleanup_apps_refresh_light"),
  appsEnrich: (appIds: string[]) =>
    callJson<AppsView>("cleanup_apps_enrich", { appIds }),
  appsView: () => callJson<AppsView>("cleanup_apps_view"),
  appsAssociations: (appId: string) =>
    callJson<AssociationView>("cleanup_apps_associations", { appId }),
  appsPlanCreate: (input: { appId: string; itemIds: string[] }) =>
    callJson<FilePlanView>("cleanup_apps_plan_create", {
      inputJson: JSON.stringify(input),
    }),
  leftoversScan: () => callJson<LeftoverView>("cleanup_leftovers_scan"),
  leftoversPlanCreate: (itemIds: string[]) =>
    callJson<FilePlanView>("cleanup_leftovers_plan_create", { itemIds }),
  appIcon: (path: string) => call<string | null>("cleanup_app_icon", { path }),
  // Smart cleanup
  smartScanStart: () => callJson<JobView>("cleanup_smart_scan_start"),
  smartScanStatus: () => callJson<JobView>("cleanup_smart_scan_status"),
  smartScanCancel: () => call<boolean>("cleanup_smart_scan_cancel"),
  smartView: () => callJson<SmartView>("cleanup_smart_view"),
  smartPlanCreate: (itemIds: string[]) =>
    callJson<FilePlanView>("cleanup_smart_plan_create", { itemIds }),
  smartTrashInfo: () => callJson<TrashInfo>("cleanup_smart_trash_info"),
  trashPurge: (confirm: boolean) =>
    callJson<TrashPurgeHistory>("cleanup_trash_purge", { confirm }),
  // Disk analysis
  diskState: () => callJson<DiskStateView>("cleanup_disk_state"),
  diskScanStart: (root: string | null, scopeJson?: string | null) =>
    callJson<JobView>("cleanup_disk_scan_start", {
      root,
      scopeJson: scopeJson ?? null,
    }),
  diskScanCancel: () => call<boolean>("cleanup_disk_scan_cancel"),
  diskNode: (
    nodeId: number | null,
    offset: number,
    limit: number,
    sort: string
  ) =>
    callJson<DiskNodeResponse>("cleanup_disk_node", {
      nodeId,
      offset,
      limit,
      sort,
    }),
  diskRefresh: (nodeId: number, sort = "size") =>
    callJson<DiskNodeResponse>("cleanup_disk_refresh", { nodeId, sort }),
  diskRefreshCancel: () => call<boolean>("cleanup_disk_refresh_cancel"),
  // Large files
  largeScanStart: (
    roots: string[],
    minSizeMb: number | null,
    scopeJson?: string | null
  ) =>
    callJson<JobView>("cleanup_large_scan_start", {
      roots,
      minSizeMb,
      scopeJson: scopeJson ?? null,
    }),
  largeStatus: () => callJson<JobView>("cleanup_large_status"),
  largeCancel: () => call<boolean>("cleanup_large_cancel"),
  largeView: (query: LargeQuery | null) =>
    callJson<LargeView>("cleanup_large_view", {
      queryJson: query ? JSON.stringify(query) : null,
    }),
  largePlanCreate: (itemIds: string[]) =>
    callJson<FilePlanView>("cleanup_large_plan_create", { itemIds }),
  largeAddExclusion: (path: string) =>
    callJson<ProtectionRule>("cleanup_large_add_exclusion", { path }),
  // Duplicates
  dupesScanStart: (
    roots: string[],
    minSizeMb: number | null,
    scopeJson?: string | null
  ) =>
    callJson<JobView>("cleanup_dupes_scan_start", {
      roots,
      minSizeMb,
      scopeJson: scopeJson ?? null,
    }),
  dupesStatus: () => callJson<JobView>("cleanup_dupes_status"),
  dupesCancel: () => call<boolean>("cleanup_dupes_cancel"),
  dupesView: (offset: number, limit: number, query: string | null) =>
    callJson<DupesView>("cleanup_dupes_view", { offset, limit, query }),
  dupesPlanCreate: (removals: DupRemovalRequest[]) =>
    callJson<FilePlanView>("cleanup_dupes_plan_create", {
      removalsJson: JSON.stringify(removals),
    }),
  // File plans & quarantine
  filePlanExecute: (planId: string, confirmToken: string) =>
    call<boolean>("cleanup_file_plan_execute", { planId, confirmToken }),
  filePlanCancel: (planId: string) =>
    call<boolean>("cleanup_file_plan_cancel", { planId }),
  filePlanResult: (planId: string) =>
    callJson<FilePlanResult | null>("cleanup_file_plan_result", { planId }),
  quarantineList: (offset = 0, limit = 200) =>
    callJson<QuarantineListView>("cleanup_quarantine_list", { offset, limit }),
  quarantineRestore: (entryId: string) =>
    callJson<QuarantineEntryView>("cleanup_quarantine_restore", { entryId }),
  quarantinePurgeCreate: (entryIds: string[]) =>
    callJson<FilePlanView>("cleanup_quarantine_purge_create", { entryIds }),
  // Startup
  startupScan: () => callJson<StartupView>("cleanup_startup_scan"),
  startupLast: () => callJson<StartupView | null>("cleanup_startup_last"),
  startupOpenLoginItems: () =>
    call<boolean>("cleanup_startup_open_login_items"),
  startupCapabilities: () =>
    callJson<CapabilityRow[]>("cleanup_startup_capabilities"),
  // R7 unified ScanScope / shared snapshot
  scopeVolumes: () => callJson<VolumeView[]>("cleanup_scope_volumes"),
  scopeGet: () => callJson<ScopeInfoView>("cleanup_scope_get"),
  scopeSet: (scope: ScanScope) =>
    callJson<ScopeInfoView>("cleanup_scope_set", {
      scopeJson: JSON.stringify(scope),
    }),
  scopeResolve: (scope: ScanScope) =>
    callJson<ResolvedScope>("cleanup_scope_resolve", {
      scopeJson: JSON.stringify(scope),
    }),
  scopeSnapshotStatus: () =>
    callJson<SnapshotStatusView>("cleanup_scope_snapshot_status"),
  scopeIncrementalRefresh: () =>
    callJson<IncrementalRefreshResult>("cleanup_scope_incremental_refresh"),
  scopeIncrementalRefreshCancel: () =>
    call<boolean>("cleanup_scope_incremental_refresh_cancel"),
  openFullDiskAccessSettings: () =>
    call<boolean>("cleanup_open_full_disk_access_settings"),
  // Navigation helpers (user-initiated)
  openPath: (path: string) => call<boolean>("cleanup_open_path", { path }),
  quicklook: (path: string) => call<boolean>("cleanup_quicklook", { path }),
};
