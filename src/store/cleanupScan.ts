// Unified cleanup scan coordinator (R9 Batch A).
//
// A full scan is a single backend job: the Rust Scan Coordinator syncs the
// persistent file index and drives disk → large → dupes → dev → smart itself.
// The frontend only submits one request, polls the small status payload,
// surfaces progress, and cancels; page switches never cancel or restart it.

import { create } from "zustand";
import { cleanupUnifiedApi, type UnifiedScanStatus } from "@/lib/cleanupUnifiedApi";
import { cleanupErrorCode, cleanupErrorText } from "@/lib/cleanupApi";
import { useCleanup } from "@/store/cleanup";
import { useCleanupR3 } from "@/store/cleanupR3";
import { useCleanupDisk } from "@/store/cleanupDisk";

export type FullScanPhase = "disk" | "large" | "dupes" | "dev" | "smart";
export type FullScanState =
  | "idle"
  | "running"
  | "completed"
  | "cancelled"
  | "failed";

interface FullScanStatus {
  state: FullScanState;
  phase: FullScanPhase | null;
  errorCode: string | null;
  errorMessage: string | null;
  startedAtMs: number | null;
  finishedAtMs: number | null;
}

interface ScanCoordinatorState extends FullScanStatus {
  cancelRequested: boolean;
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
    case "preparing":
    case "indexing":
    default:
      return "disk";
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
    });

    const finish = (state: FullScanState, error?: unknown) => {
      if (token !== runToken) return;
      const code = error ? cleanupErrorCode(error) : null;
      const message = error ? cleanupErrorText(error) : null;
      set({
        state,
        phase: null,
        errorCode: code,
        errorMessage: message,
        finishedAtMs: Date.now(),
        cancelRequested: false,
      });
    };

    try {
      // One backend request; scope resolution (explicit or saved setting,
      // default entire Mac) happens in Rust so the frontend never chains
      // disk → large → dupes → dev → smart phases.
      let status = await cleanupUnifiedApi.start(null, false);
      if (token !== runToken) return finish("cancelled");

      const deadline = Date.now() + 3 * 60 * 60 * 1000;
      while (status.state === "running") {
        if (get().cancelRequested) {
          await cleanupUnifiedApi.cancel().catch(() => false);
        }
        if (Date.now() > deadline) {
          await cleanupUnifiedApi.cancel().catch(() => false);
          throw { code: "TIMEOUT", message: "扫描超时" };
        }
        await sleep(300);
        if (token !== runToken) return finish("cancelled");
        const latest = await cleanupUnifiedApi.status();
        if (!latest) {
          throw { code: "SCAN_FAILED", message: "扫描任务状态丢失" };
        }
        status = latest;
        if (token === runToken) {
          set({ phase: mapPhase(status) });
        }
      }

      if (token !== runToken) return finish("cancelled");
      if (status.state === "cancelled" || get().cancelRequested) {
        return finish("cancelled");
      }
      if (status.state === "failed") {
        throw {
          code: status.errorCode ?? "SCAN_FAILED",
          message: status.errorMessage ?? "扫描失败",
        };
      }
      // completed or partial: module views hold authoritative per-module
      // status; partial module failures are surfaced through the module jobs.
      await refreshModuleViews();
      if (get().cancelRequested) return finish("cancelled");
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
  });
}
