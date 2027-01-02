import { beforeEach, describe, expect, it, vi } from "vitest";

const unifiedMock = vi.hoisted(() => ({
  start: vi.fn(),
  status: vi.fn(),
  cancel: vi.fn(async () => true),
}));

const diskMock = vi.hoisted(() => ({
  loadDiskState: vi.fn(async () => {}),
  loadLargeView: vi.fn(async () => {}),
  loadDupesView: vi.fn(async () => {}),
}));

const cleanupMock = vi.hoisted(() => ({
  refreshStatus: vi.fn(async () => {}),
  loadScanResult: vi.fn(async () => {}),
  loadHistory: vi.fn(async () => {}),
}));

vi.mock("@/lib/cleanupUnifiedApi", () => ({
  cleanupUnifiedApi: unifiedMock,
}));

vi.mock("@/lib/cleanupApi", () => ({
  cleanupErrorCode: (e: { code?: string }) => e?.code ?? "ERR",
  cleanupErrorText: (e: { message?: string }) => e?.message ?? "error",
}));

vi.mock("@/store/cleanup", () => ({
  useCleanup: {
    getState: () => cleanupMock,
  },
}));

vi.mock("@/store/cleanupR3", () => ({
  useCleanupR3: {
    getState: () => ({
      loadSmartView: async () => {},
      loadOverview: async () => {},
      loadQuarantine: async () => {},
    }),
  },
}));

vi.mock("@/store/cleanupDisk", () => ({
  useCleanupDisk: {
    getState: () => diskMock,
  },
}));

import { resetFullScanForTests, useCleanupScan } from "./cleanupScan";

function discSpiesClear() {
  diskMock.loadDiskState.mockClear();
  diskMock.loadLargeView.mockClear();
  diskMock.loadDupesView.mockClear();
  cleanupMock.refreshStatus.mockClear();
  cleanupMock.loadScanResult.mockClear();
}

const baseStatus = {
  jobId: "job-1",
  state: "running",
  phase: "disk",
  startedAtMs: 1,
  finishedAtMs: null,
  elapsedMs: 10,
  errorCode: null,
  errorMessage: null,
  modules: {},
  indexGeneration: 1,
  indexScopes: [],
  accounting: null,
  indexMode: "full",
  indexFallBackReason: null,
  indexFellBackToFull: false,
} as const;

describe("cleanupScan unified coordinator store", () => {
  beforeEach(() => {
    resetFullScanForTests();
    unifiedMock.start.mockReset();
    unifiedMock.status.mockReset();
    unifiedMock.cancel.mockClear();
    discSpiesClear();
  });

  it("submits one unified backend request instead of chaining five phases", async () => {
    unifiedMock.start.mockResolvedValue({ ...baseStatus });
    unifiedMock.status
      .mockResolvedValueOnce({ ...baseStatus, phase: "dev", state: "running" })
      .mockResolvedValueOnce({ ...baseStatus, phase: "done", state: "completed" });

    await useCleanupScan.getState().startFullScan();
    expect(unifiedMock.start).toHaveBeenCalledTimes(1);
    expect(unifiedMock.start).toHaveBeenCalledWith(null, false);
    expect(useCleanupScan.getState().state).toBe("completed");
    expect(unifiedMock.cancel).not.toHaveBeenCalled();
  });

  it("maps backend phase progress and surfaces failures", async () => {
    unifiedMock.start.mockResolvedValue({ ...baseStatus });
    unifiedMock.status.mockResolvedValueOnce({
      ...baseStatus,
      state: "failed",
      errorCode: "SCAN_FAILED",
      errorMessage: "boom",
    });
    await useCleanupScan.getState().startFullScan();
    expect(useCleanupScan.getState().state).toBe("failed");
    expect(useCleanupScan.getState().errorCode).toBe("SCAN_FAILED");
    expect(useCleanupScan.getState().errorMessage).toBe("boom");
  });

  it("keeps backend partial state instead of promoting it to completed", async () => {
    unifiedMock.start.mockResolvedValue({ ...baseStatus });
    unifiedMock.status.mockResolvedValueOnce({
      ...baseStatus,
      state: "partial",
      phase: "done",
      errorCode: "PARTIAL_COVERAGE",
      errorMessage: "coverage partial",
      modules: {
        disk: { state: "done", message: null },
        smart: { state: "failed", message: "failed" },
      },
    });
    await useCleanupScan.getState().startFullScan();
    expect(useCleanupScan.getState().state).toBe("partial");
    expect(useCleanupScan.getState().errorCode).toBe("PARTIAL_COVERAGE");
  });

  it("refreshes each module view as soon as its module finishes", async () => {
    unifiedMock.start.mockResolvedValue({ ...baseStatus });
    unifiedMock.status
      .mockResolvedValueOnce({
        ...baseStatus,
        phase: "modules",
        modules: {
          disk: { state: "done", message: null },
          dev: { state: "running", message: null },
        },
      })
      .mockResolvedValueOnce({
        ...baseStatus,
        state: "partial",
        phase: "done",
        modules: {
          disk: { state: "done", message: null },
          dev: { state: "done", message: null },
          smart: { state: "failed", message: "boom" },
        },
      });
    // Use fake timers to skip the 300ms poll delay.
    vi.useFakeTimers();
    try {
      const run = useCleanupScan.getState().startFullScan();
      await vi.advanceTimersByTimeAsync(1200);
      await run;
    } finally {
      vi.useRealTimers();
    }
    expect(useCleanupScan.getState().state).toBe("partial");
    expect(diskMock.loadDiskState).toHaveBeenCalled();
    expect(cleanupMock.loadScanResult).toHaveBeenCalled();
  });

  it("refreshes views for selectively skipped modules too", async () => {
    unifiedMock.start.mockResolvedValue({ ...baseStatus });
    unifiedMock.status
      .mockResolvedValueOnce({
        ...baseStatus,
        phase: "modules",
        modules: {
          disk: { state: "done", message: null },
          large: { state: "skipped", message: "unaffected_by_changes" },
          dev: { state: "skipped", message: "unaffected_by_changes" },
        },
      })
      .mockResolvedValueOnce({
        ...baseStatus,
        state: "completed",
        phase: "done",
        modules: {
          disk: { state: "done", message: null },
          large: { state: "skipped", message: "unaffected_by_changes" },
          dev: { state: "skipped", message: "unaffected_by_changes" },
        },
      });
    vi.useFakeTimers();
    try {
      const run = useCleanupScan.getState().startFullScan();
      await vi.advanceTimersByTimeAsync(1200);
      await run;
    } finally {
      vi.useRealTimers();
    }
    expect(diskMock.loadLargeView).toHaveBeenCalled();
    expect(cleanupMock.loadScanResult).toHaveBeenCalled();
    expect(useCleanupScan.getState().state).toBe("completed");
  });

  it("shows a real provisional preview while running and clears it when done", async () => {
    const provisional = {
      scope: "/Users/test",
      state: "provisional",
      sequence: 2,
      updatedAtMs: 10,
      elapsedMs: 500,
      entries: 3,
      files: 2,
      dirs: 1,
      symlinks: 0,
      other: 0,
      logicalBytes: 1024,
      allocatedBytes: 4096,
      unknownFiles: 0,
      permissionDenied: 1,
      topDirectories: [
        { path: "/Users/test/data", allocatedBytes: 4096, logicalBytes: 1024, files: 2, dirs: 0 },
      ],
      topFiles: [
        { path: "/Users/test/data/a.bin", allocatedBytes: 4096, logicalBytes: 1024, modifiedMs: 1 },
      ],
      projectCount: 1,
      projectCountCapped: false,
      projects: [{ path: "/Users/test/proj", markers: ["Cargo.toml"] }],
      cacheCategories: [{ key: "node_modules", allocatedBytes: 2048, logicalBytes: 512, files: 1 }],
    };
    unifiedMock.start.mockResolvedValue({ ...baseStatus });
    let resolveSecond: (v: unknown) => void = () => {};
    unifiedMock.status
      .mockResolvedValueOnce({ ...baseStatus, provisional })
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveSecond = resolve;
          })
      );
    vi.useFakeTimers();
    try {
      const run = useCleanupScan.getState().startFullScan();
      // Poll 1 resolves with provisional data; the next loop iteration
      // applies it and then sleeps before polling again.
      await vi.advanceTimersByTimeAsync(350);
      expect(useCleanupScan.getState().state).toBe("running");
      expect(useCleanupScan.getState().provisional?.state).toBe("provisional");
      expect(useCleanupScan.getState().provisional?.topFiles[0].path).toBe(
        "/Users/test/data/a.bin"
      );
      // Advance past the second poll sleep so the pending status call is
      // created, then resolve it as completed.
      await vi.advanceTimersByTimeAsync(350);
      resolveSecond({
        ...baseStatus,
        state: "completed",
        phase: "done",
        provisional: null,
      });
      await vi.advanceTimersByTimeAsync(50);
      await run;
    } finally {
      vi.useRealTimers();
    }
    expect(useCleanupScan.getState().state).toBe("completed");
    expect(useCleanupScan.getState().provisional).toBeNull();
  });

  it("cancels through the unified backend", async () => {
    unifiedMock.start.mockResolvedValue({ ...baseStatus });
    let resolveStatus: (v: unknown) => void = () => {};
    unifiedMock.status
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveStatus = resolve;
          })
      )
      .mockResolvedValue({ ...baseStatus, state: "cancelled", phase: "done" });

    const run = useCleanupScan.getState().startFullScan();
    await vi.waitFor(() => expect(unifiedMock.status).toHaveBeenCalled());
    await useCleanupScan.getState().cancelFullScan();
    resolveStatus({ ...baseStatus, state: "cancelled", phase: "done" });
    await run;
    expect(unifiedMock.cancel).toHaveBeenCalled();
    expect(useCleanupScan.getState().state).toBe("cancelled");
  });
});
