// Unified cleanup scan coordinator (R8).
//
// A full scan runs the existing backend jobs in sequence: the disk scan
// builds the shared filesystem snapshot, large/duplicate discovery derive
// from that snapshot, the developer scan discovers projects across the same
// scope, and smart cleanup checks caches/temp/logs. The lifecycle lives in
// this module-level store (not in a page component), so switching pages or
// MuxLayer modules never cancels or loses progress.

import { create } from "zustand";
import {
  cleanupApi,
  cleanupErrorCode,
  cleanupErrorText,
} from "@/lib/cleanupApi";
import { cleanupR3Api } from "@/lib/cleanupR3Api";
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

async function cancelPhase(phase: FullScanPhase | null) {
  try {
    if (phase === "disk") await cleanupR3Api.diskScanCancel();
    else if (phase === "large") await cleanupR3Api.largeCancel();
    else if (phase === "dupes") await cleanupR3Api.dupesCancel();
    else if (phase === "dev") await cleanupApi.scanCancel(null);
    else if (phase === "smart") await cleanupR3Api.smartScanCancel();
  } catch {
    // Best effort; the final status read reports the authoritative state.
  }
}

async function waitUntil(
  token: number,
  isRunning: () => Promise<boolean>,
  isCancelled: () => boolean,
  maxWaitMs = 30 * 60 * 1000
): Promise<"done" | "cancelled" | "timeout"> {
  const started = Date.now();
  for (;;) {
    if (token !== runToken) return "cancelled";
    if (isCancelled()) return "cancelled";
    const running = await isRunning();
    if (!running) return "done";
    if (Date.now() - started > maxWaitMs) return "timeout";
    await sleep(300);
  }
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

    const setPhase = (phase: FullScanPhase) => {
      if (token === runToken) set({ phase });
    };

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
      // Scope is resolved by the backend; default is entire Mac. Never widen
      // a saved custom scope (or failed lookup) to EntireMac silently.
      const info = await cleanupR3Api.scopeGet();
      if (info.fallbackUsed) {
        throw {
          code: "SCOPE_FALLBACK",
          message: "扫描范围已失效，请在设置中重新选择扫描范围",
        };
      }
      const scopeJson = JSON.stringify(info.scope);

      // 1. Disk scan -> shared filesystem snapshot
      setPhase("disk");
      if (token !== runToken) return finish("cancelled");
      await cleanupR3Api.diskScanStart(null, scopeJson);
      const diskResult = await waitUntil(
        token,
        async () => (await cleanupR3Api.diskState()).job.state === "running",
        () => get().cancelRequested
      );
      if (diskResult !== "done") {
        if (diskResult === "timeout") {
          throw { code: "TIMEOUT", message: "扫描超时" };
        }
        await cleanupR3Api.diskScanCancel().catch(() => false);
        const state = await cleanupR3Api.diskState().catch(() => null);
        if (state?.job.state === "failed") {
          throw { code: "SCAN_FAILED", message: state.job.message ?? "" };
        }
        return finish("cancelled");
      }
      const diskState = await cleanupR3Api.diskState();
      if (diskState.job.state === "failed") {
        throw {
          code: "SCAN_FAILED",
          message: diskState.job.message ?? "磁盘扫描失败",
        };
      }
      if (diskState.job.state === "cancelled") {
        return finish("cancelled");
      }

      // 2. Large files derived from the shared snapshot
      setPhase("large");
      if (token !== runToken) return finish("cancelled");
      await cleanupR3Api.largeScanStart([], null, scopeJson);
      const largeResult = await waitUntil(
        token,
        async () => (await cleanupR3Api.largeStatus()).state === "running",
        () => get().cancelRequested
      );
      if (largeResult !== "done") {
        if (largeResult === "timeout") {
          throw { code: "TIMEOUT", message: "扫描超时" };
        }
        await cleanupR3Api.largeCancel().catch(() => false);
        const status = await cleanupR3Api.largeStatus().catch(() => null);
        if (status?.state === "failed") {
          throw { code: "SCAN_FAILED", message: status.message ?? "" };
        }
        return finish("cancelled");
      }
      const largeStatus = await cleanupR3Api.largeStatus();
      if (largeStatus.state === "failed") {
        throw {
          code: "SCAN_FAILED",
          message: largeStatus.message ?? "大文件扫描失败",
        };
      }
      if (largeStatus.state === "cancelled") {
        return finish("cancelled");
      }

      // 3. Duplicate discovery derived from the shared snapshot
      setPhase("dupes");
      if (token !== runToken) return finish("cancelled");
      await cleanupR3Api.dupesScanStart([], null, scopeJson);
      const dupesResult = await waitUntil(
        token,
        async () => (await cleanupR3Api.dupesStatus()).state === "running",
        () => get().cancelRequested
      );
      if (dupesResult !== "done") {
        if (dupesResult === "timeout") {
          throw { code: "TIMEOUT", message: "扫描超时" };
        }
        await cleanupR3Api.dupesCancel().catch(() => false);
        const status = await cleanupR3Api.dupesStatus().catch(() => null);
        if (status?.state === "failed") {
          throw { code: "SCAN_FAILED", message: status.message ?? "" };
        }
        return finish("cancelled");
      }
      const dupesStatus = await cleanupR3Api.dupesStatus();
      if (dupesStatus.state === "failed") {
        throw {
          code: "SCAN_FAILED",
          message: dupesStatus.message ?? "重复文件扫描失败",
        };
      }
      if (dupesStatus.state === "cancelled") {
        return finish("cancelled");
      }

      // 4. Developer projects across the whole scope
      setPhase("dev");
      if (token !== runToken) return finish("cancelled");
      await cleanupApi.scanStart();
      const devResult = await waitUntil(
        token,
        async () => (await cleanupApi.scanStatus())?.state === "running",
        () => get().cancelRequested
      );
      if (devResult !== "done") {
        if (devResult === "timeout") {
          throw { code: "TIMEOUT", message: "扫描超时" };
        }
        await cleanupApi.scanCancel(null).catch(() => false);
        const status = await cleanupApi.scanStatus().catch(() => null);
        if (status?.state === "failed") {
          throw {
            code: "SCAN_FAILED",
            message: status.errorMessage ?? "开发项目扫描失败",
          };
        }
        return finish("cancelled");
      }
      const devStatus = await cleanupApi.scanStatus();
      if (devStatus?.state === "failed") {
        throw {
          code: "SCAN_FAILED",
          message: devStatus.errorMessage ?? "开发项目扫描失败",
        };
      }
      if (devStatus?.state === "cancelled") {
        return finish("cancelled");
      }

      // 5. Smart cleanup (caches, temp, logs)
      setPhase("smart");
      if (token !== runToken) return finish("cancelled");
      await cleanupR3Api.smartScanStart();
      const smartResult = await waitUntil(
        token,
        async () => (await cleanupR3Api.smartScanStatus()).state === "running",
        () => get().cancelRequested
      );
      if (smartResult !== "done") {
        if (smartResult === "timeout") {
          throw { code: "TIMEOUT", message: "扫描超时" };
        }
        await cleanupR3Api.smartScanCancel().catch(() => false);
        return finish("cancelled");
      }
      const smartStatus = await cleanupR3Api.smartScanStatus();
      if (smartStatus.state === "failed") {
        throw {
          code: "SCAN_FAILED",
          message: smartStatus.message ?? "智能清理扫描失败",
        };
      }
      if (smartStatus.state === "cancelled") {
        return finish("cancelled");
      }

      // Refresh every module view from backend truth.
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
      if (get().cancelRequested) return finish("cancelled");
      finish("completed");
    } catch (error) {
      if (get().cancelRequested) {
        finish("cancelled");
        return;
      }
      // A timeout or polling error must not leave a backend job running.
      await cancelPhase(get().phase);
      finish("failed", error);
    }
  },

  async cancelFullScan() {
    if (get().state !== "running") return;
    set({ cancelRequested: true });
    await cancelPhase(get().phase);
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
