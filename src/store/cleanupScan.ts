// Unified cleanup scan coordinator (R9 Batch A / A.1).
//
// A full scan is a single backend job: the Rust Scan Coordinator syncs the
// persistent file index and runs disk/dev/smart concurrently, then large/dupes
// once the shared disk snapshot exists. The frontend submits one request,
// polls the small status payload, refreshes each module view as soon as that
// module finishes (streaming partial results, R9-045), maps partial/failed/
// cancelled states faithfully (R9-039), and cancels through the backend.

import { create } from "zustand";
import {
  cleanupUnifiedApi,
  type ProvisionalPreview,
  type UnifiedScanStatus,
} from "@/lib/cleanupUnifiedApi";
import { cleanupErrorCode, cleanupErrorText } from "@/lib/cleanupApi";
import { useCleanup } from "@/store/cleanup";
import { useCleanupR3 } from "@/store/cleanupR3";
import { useCleanupDisk } from "@/store/cleanupDisk";

export type FullScanPhase = "disk" | "large" | "dupes" | "dev" | "smart";
export type FullScanState =
  | "idle"
  | "running"
  | "completed"
  | "partial"
  | "cancelled"
  | "failed";

interface FullScanStatus {
  state: FullScanState;
  phase: FullScanPhase | null;
  errorCode: string | null;
  errorMessage: string | null;
  startedAtMs: number | null;
  finishedAtMs: number | null;
  modules: Record<string, string>;
}

interface ScanCoordinatorState extends FullScanStatus {
  cancelRequested: boolean;
  /** Live provisional preview from the running scan; cleared on completion. */
  provisional: ProvisionalPreview | null;
  startFullScan(): Promise<void>;
  cancelFullScan(): Promise<void>;
}

let runToken = 0;

function sleep(ms: number) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function mapPhase(status: UnifiedScanStatus | null): FullScanPhase {
  switch (status?.phase) {
    case "large":
      return "large";
    case "dupes":
      return "dupes";
    case "dev":
      return "dev";
    case "smart":
      return "smart";
    case "disk":
    case "indexing":
    case "modules":
    case "preparing":
    default:
      return "disk";
  }
}

async function refreshModuleView(name: string) {
  switch (name) {
    case "disk":
      await useCleanupDisk.getState().loadDiskState();
      break;
    case "large":
      await useCleanupDisk.getState().loadLargeView({ offset: 0 });
      break;
    case "dupes":
      await useCleanupDisk.getState().loadDupesView(0);
      break;
    case "smart":
      await Promise.allSettled([
        useCleanupR3.getState().loadSmartView(),
        useCleanupR3.getState().loadOverview(),
      ]);
      break;
    case "dev":
      await useCleanup
        .getState()
        .refreshStatus()
        .then(() => useCleanup.getState().loadScanResult());
      break;
    default:
      break;
  }
}

async function refreshModuleViews() {
  await Promise.allSettled([
    useCleanupDisk.getState().loadDiskState(),
    useCleanupDisk.getState().loadLargeView({ offset: 0 }),
    useCleanupDisk.getState().loadDupesView(0),
    useCleanupR3.getState().loadSmartView(),
    useCleanup
      .getState()
      .refreshStatus()
      .then(() => useCleanup.getState().loadScanResult()),
    useCleanupR3.getState().loadOverview(),
    useCleanupR3.getState().loadQuarantine(),
    useCleanup.getState().loadHistory(),
  ]);
}

export const useCleanupScan = create<ScanCoordinatorState>((set, get) => ({
  state: "idle",
  phase: null,
  errorCode: null,
  errorMessage: null,
  startedAtMs: null,
  finishedAtMs: null,
  cancelRequested: false,
  modules: {},
  provisional: null,

  async startFullScan() {
    if (get().state === "running") return;
    const token = ++runToken;
    const startedAtMs = Date.now();
    set({
      state: "running",
      phase: "disk",
      errorCode: null,
      errorMessage: null,
      startedAtMs,
      finishedAtMs: null,
      cancelRequested: false,
      modules: {},
      provisional: null,
    });

    const finish = (
      state: FullScanState,
      error?: unknown,
      fallbackMessage?: string | null
    ) => {
      if (token !== runToken) return;
      const code = error ? cleanupErrorCode(error) : null;
      const message = error
        ? cleanupErrorText(error)
        : fallbackMessage ?? null;
      set({
        state,
        phase: null,
        errorCode: code,
        errorMessage: message,
        finishedAtMs: Date.now(),
        cancelRequested: false,
        provisional: null,
      });
    };

    try {
      // One backend request; scope resolution (explicit or saved setting,
      // default entire Mac) happens in Rust so the frontend never chains
      // disk → large → dupes → dev → smart phases.
      let status = await cleanupUnifiedApi.start(null, false);
      if (token !== runToken) return finish("cancelled");
      if (status.provisional) {
        set({ provisional: status.provisional });
      }

      const refreshedModules = new Set<string>();
      let lastGeneration: number | null = null;
      const deadline = Date.now() + 3 * 60 * 60 * 1000;
      while (status.state === "running") {
        if (get().cancelRequested) {
          await cleanupUnifiedApi.cancel().catch(() => false);
        }
        if (Date.now() > deadline) {
          await cleanupUnifiedApi.cancel().catch(() => false);
          throw { code: "TIMEOUT", message: "扫描超时" };
        }
        const modules: Record<string, string> = {};
        for (const [name, mod] of Object.entries(status.modules ?? {})) {
          modules[name] = mod.state;
        }
        if (token === runToken) {
          set({
            phase: mapPhase(status),
            modules,
            // Provisional data is only shown while the backend reports the
            // scan as running; it is never promoted to a final result.
            provisional: status.provisional ?? null,
          });
        }
        // The index generation is published before modules complete: refresh
        // the overview so space totals appear as early as possible and each
        // module view updates the moment its module reports done.
        if (
          status.indexGeneration != null &&
          status.indexGeneration !== lastGeneration
        ) {
          lastGeneration = status.indexGeneration;
          void useCleanupR3.getState().loadOverview().catch(() => {});
        }
        for (const [name, mod] of Object.entries(status.modules ?? {})) {
          // "skipped" (unchanged / unaffected_by_changes) still carries a
          // valid cache whose generation was rebased; refresh its view too so
          // stale flags clear without waiting for the final refresh.
          if (
            (mod.state === "done" || mod.state === "skipped") &&
            !refreshedModules.has(name)
          ) {
            refreshedModules.add(name);
            void refreshModuleView(name).catch(() => {});
          }
        }
        await sleep(300);
        if (token !== runToken) return finish("cancelled");
        const latest = await cleanupUnifiedApi.status();
        if (!latest) {
          throw { code: "SCAN_FAILED", message: "扫描任务状态丢失" };
        }
        status = latest;
      }

      if (token !== runToken) return finish("cancelled");
      if (status.state === "cancelled") {
        return finish("cancelled");
      }
      if (status.state === "failed") {
        throw {
          code: status.errorCode ?? "SCAN_FAILED",
          message: status.errorMessage ?? "扫描失败",
        };
      }
      // Backend state is authoritative: a late cancel click after completion
      // must show completed results, not a cancelled scan. A backend `partial`
      // result is never promoted to `completed` (R9-039).
      await refreshModuleViews();
      if (token !== runToken) return finish("cancelled");
      if (status.state === "partial") {
        return finish(
          "partial",
          {
            code: status.errorCode ?? "PARTIAL",
            message: status.errorMessage ?? "部分内容未能扫描",
          },
          status.errorMessage
        );
      }
      finish("completed");
    } catch (error) {
      if (get().cancelRequested) {
        finish("cancelled");
        return;
      }
      await cleanupUnifiedApi.cancel().catch(() => false);
      finish("failed", error);
    }
  },

  async cancelFullScan() {
    if (get().state !== "running") return;
    set({ cancelRequested: true });
    await cleanupUnifiedApi.cancel().catch(() => false);
  },
}));

export function resetFullScanForTests() {
  runToken += 1;
  useCleanupScan.setState({
    state: "idle",
    phase: null,
    errorCode: null,
    errorMessage: null,
    startedAtMs: null,
    finishedAtMs: null,
    cancelRequested: false,
    modules: {},
    provisional: null,
  });
}
