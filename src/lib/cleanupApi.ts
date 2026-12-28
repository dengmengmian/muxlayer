// Cleanup Center API wrapper: unwraps specta command Results and parses the
// JSON-string payloads into typed models. Mirrors the existing networkApi
// pattern; no types are hand-redeclared for the command signatures.

import { commands } from "./bindings";
import type { Result } from "./bindings";
import type { AppError } from "./api";
import type {
  CleanupSettingsInput,
  CleanupSettingsView,
  ExecutionResultView,
  HistoryDetail,
  HistorySummary,
  PlanView,
  Project,
  ProtectionRule,
  ProtectionsView,
  ScanPartialView,
  ScanSnapshot,
  ScanStatusView,
  CleanupSettingsView as SettingsView,
} from "@/types/cleanup";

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
  return { code: "UNKNOWN", message: "清理中心操作失败" };
}

function parse<T>(raw: string): T {
  try {
    return JSON.parse(raw) as T;
  } catch {
    throw { code: "PAYLOAD_INVALID", message: "清理中心返回了无法解析的数据" };
  }
}

async function unwrap<T>(promise: Promise<Result<T, unknown>>): Promise<T> {
  const result = await promise;
  if (result.status === "ok") return result.data;
  throw normalize(result.error);
}

async function unwrapJson<T>(
  promise: Promise<Result<string, unknown>>
): Promise<T> {
  return parse<T>(await unwrap(promise));
}

export function cleanupErrorText(error: unknown): string {
  const e = normalize(error);
  const message = e.message;
  return message || "操作失败";
}

export function cleanupErrorCode(error: unknown): string {
  return normalize(error).code;
}

export const cleanupApi = {
  devRootsGet: () => unwrapJson<string[]>(commands.cleanupDevRootsGet()),
  devRootsSet: (roots: string[]) =>
    unwrapJson<string[]>(commands.cleanupDevRootsSet(roots)),
  settingsGet: () =>
    unwrapJson<CleanupSettingsView>(commands.cleanupSettingsGet()),
  settingsSet: (input: CleanupSettingsInput) =>
    unwrapJson<SettingsView>(
      commands.cleanupSettingsSet(JSON.stringify(input))
    ),
  protectionsList: () =>
    unwrapJson<ProtectionsView>(commands.cleanupProtectionsList()),
  protectionsAdd: (kind: string, value: string, note?: string | null) =>
    unwrapJson<ProtectionRule>(
      commands.cleanupProtectionsAdd(kind, value, note ?? null)
    ),
  protectionsRemove: (id: string) =>
    unwrap<boolean>(commands.cleanupProtectionsRemove(id)),
  scanStart: () => unwrapJson<{ scanId: string }>(commands.cleanupScanStart()),
  scanCancel: (scanId?: string | null) =>
    unwrap<boolean>(commands.cleanupScanCancel(scanId ?? null)),
  scanStatus: () =>
    unwrapJson<ScanStatusView | null>(commands.cleanupScanStatus()),
  scanResult: () => unwrapJson<ScanSnapshot>(commands.cleanupScanResult()),
  scanPartial: () => unwrapJson<ScanPartialView>(commands.cleanupScanPartial()),
  refreshProject: (projectId: string) =>
    unwrapJson<ScanSnapshot>(commands.cleanupRefreshProject(projectId)),
  refreshRepo: (repoRoot: string) =>
    unwrapJson<ScanSnapshot>(commands.cleanupRefreshRepo(repoRoot)),
  refreshRoot: (root: string) =>
    unwrapJson<ScanSnapshot>(commands.cleanupRefreshRoot(root)),
  refreshGlobal: () =>
    unwrapJson<ScanSnapshot>(commands.cleanupRefreshGlobal()),
  rustProbe: (projectId: string) =>
    unwrapJson<Project>(commands.cleanupRustProbe(projectId)),
  planCreate: (selectedIds: string[]) =>
    unwrapJson<PlanView>(commands.cleanupPlanCreate(selectedIds)),
  planExecute: (planId: string, confirmToken: string) =>
    unwrap<boolean>(commands.cleanupPlanExecute(planId, confirmToken)),
  planCancel: (planId: string) =>
    unwrap<boolean>(commands.cleanupPlanCancel(planId)),
  planResult: (planId: string) =>
    unwrapJson<ExecutionResultView | null>(commands.cleanupPlanResult(planId)),
  historyList: (limit?: number) =>
    unwrapJson<HistorySummary[]>(commands.cleanupHistoryList(limit ?? null)),
  historyGet: (id: string) =>
    unwrapJson<HistoryDetail>(commands.cleanupHistoryGet(id)),
  pickFolder: () => unwrapJson<string | null>(commands.cleanupPickFolder()),
  revealInFinder: (path: string) =>
    unwrap<boolean>(commands.cleanupRevealInFinder(path)),
};
