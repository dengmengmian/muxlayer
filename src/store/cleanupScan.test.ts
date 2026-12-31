import { beforeEach, describe, expect, it, vi } from "vitest";

const unifiedMock = vi.hoisted(() => ({
  start: vi.fn(),
  status: vi.fn(),
  cancel: vi.fn(async () => true),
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
    getState: () => ({
      refreshStatus: async () => {},
      loadScanResult: async () => {},
      loadHistory: async () => {},
    }),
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
    getState: () => ({
      loadDiskState: async () => {},
      loadLargeView: async () => {},
      loadDupesView: async () => {},
    }),
  },
}));

import { resetFullScanForTests, useCleanupScan } from "./cleanupScan";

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
