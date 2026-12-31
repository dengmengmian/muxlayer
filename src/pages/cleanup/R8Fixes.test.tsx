import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { I18nProvider } from "@/lib/i18n";
import { cleanupApi } from "@/lib/cleanupApi";
import { cleanupR3Api } from "@/lib/cleanupR3Api";
import { useCleanup } from "@/store/cleanup";
import { useCleanupR3 } from "@/store/cleanupR3";
import { useCleanupDisk } from "@/store/cleanupDisk";
import { LargeFilesPage } from "@/pages/cleanup/LargeFilesPage";
import { DevCleanupPage } from "@/pages/cleanup/DevCleanupPage";
import type { OverviewView, DupesView, LargeView } from "@/types/cleanupR3";

function wrap(ui: React.ReactElement) {
  return render(
    <I18nProvider>
      <MemoryRouter>{ui}</MemoryRouter>
    </I18nProvider>
  );
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const largeView = (over: Partial<LargeView> = {}): LargeView =>
  ({
    job: {
      scanId: "s1",
      state: "completed",
      generation: 1,
      stale: false,
      startedAtMs: 1,
      finishedAtMs: 2,
      elapsedMs: 1,
      phase: "done",
      message: null,
      scanned: 10,
      total: 10,
      matched: 10,
      bytes: 0,
      errors: 0,
      warnings: 0,
    },
    scannedAtMs: 100,
    stale: false,
    generation: 1,
    loaded: true,
    state: "completed",
    cancelled: false,
    durationMs: 1,
    roots: ["/"],
    minSizeBytes: 100 * 1024 * 1024,
    scannedFiles: 1000,
    totalFound: 450,
    truncated: false,
    warnings: [],
    invalidRoots: [],
    errors: { permissionDenied: 0, notFound: 0, other: 0, skippedDirs: 0 },
    query: {
      items: [
        {
          id: "f1",
          path: "/tmp/big.bin",
          name: "big.bin",
          dir: "/tmp",
          root: "/",
          sizeBytes: 500,
          logicalBytes: 500,
          mtimeMs: 1,
          fileType: "other",
          extension: "bin",
          protected: false,
          protectedReasons: [],
          warningTags: [],
          selectable: true,
          dev: 1,
          ino: 1,
          nlink: 1,
          blocks: 1,
        },
      ],
      total: 450,
      offset: 0,
      limit: 200,
      sort: "size_desc",
      selectableTotalBytes: 0,
      allTotalBytes: 0,
    },
    typeKeys: ["other"],
    sizePresets: [100 * 1024 * 1024, 500 * 1024 * 1024],
    maxCandidates: 50000,
    ...over,
  }) as LargeView;

const dupesView = (over: Partial<DupesView> = {}): DupesView =>
  ({
    job: {
      scanId: "d1",
      state: "completed",
      generation: 1,
      stale: false,
      startedAtMs: 1,
      finishedAtMs: 2,
      elapsedMs: 1,
      phase: "done",
      message: null,
      scanned: 1,
      total: 1,
      matched: 1,
      bytes: 0,
      errors: 0,
      warnings: 0,
    },
    scannedAtMs: 200,
    stale: false,
    generation: 1,
    loaded: true,
    state: "completed",
    cancelled: false,
    durationMs: 1,
    roots: ["/"],
    minSizeBytes: 4,
    totalGroups: 2,
    duplicateFileCount: 4,
    reclaimableEstimatedBytes: 1000,
    totalHardlinkGroups: 0,
    candidatesScanned: 10,
    unconfirmedCount: 0,
    bytesHashed: 100,
    truncated: false,
    maxGroups: 1000,
    warnings: [],
    invalidRoots: [],
    errors: {
      permissionDenied: 0,
      notFound: 0,
      other: 0,
      skippedDirs: 0,
      unconfirmed: 0,
    },
    cloneUncertain: false,
    groups: [],
    hardlinkGroups: [],
    offset: 0,
    limit: 20,
    query: "",
    ...over,
  }) as DupesView;

beforeEach(() => {
  localStorage.setItem("agentgate_locale", "en");
  useCleanup.setState(useCleanup.getInitialState(), true);
  useCleanupR3.setState(useCleanupR3.getInitialState(), true);
  useCleanupDisk.setState(useCleanupDisk.getInitialState(), true);
});
afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
});

describe("R8 large files pagination (BUG-01)", () => {
  it("passes the next-page offset instead of resetting to 0", async () => {
    const view = largeView();
    useCleanupDisk.setState({
      large: view,
      largeQuery: { sort: "size_desc", offset: 0, limit: 200 },
    });
    const spy = vi
      .spyOn(cleanupR3Api, "largeView")
      .mockResolvedValue(largeView());
    wrap(<LargeFilesPage />);
    await waitFor(() => expect(spy).toHaveBeenCalled());
    spy.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    await waitFor(() =>
      expect(spy).toHaveBeenCalledWith(
        expect.objectContaining({ offset: 200, limit: 200 })
      )
    );
  });
});

describe("R8 duplicates selection across pages (BUG-03)", () => {
  it("keeps selections from other pages and sends them when creating a plan", async () => {
    const page1 = dupesView({
      groups: [
        {
          id: "g1",
          sha256: "abc",
          sizeBytes: 100,
          totalLogicalBytes: 300,
          totalAllocatedBytes: 300,
          reclaimableEstimatedBytes: 200,
          cloneUncertain: false,
          keepIndex: 0,
          copies: [
            {
              path: "/a.txt",
              name: "a.txt",
              dir: "/",
              sizeBytes: 100,
              allocatedBytes: 100,
              mtimeMs: 1,
              identity: {
                dev: 1,
                ino: 1,
                size: 100,
                mtimeNs: 1,
                nlink: 1,
                blocks: 1,
                regular: true,
              },
              warningTags: [],
              selectable: true,
              recommendedKeep: true,
            },
            {
              path: "/b.txt",
              name: "b.txt",
              dir: "/",
              sizeBytes: 100,
              allocatedBytes: 100,
              mtimeMs: 1,
              identity: {
                dev: 1,
                ino: 2,
                size: 100,
                mtimeNs: 1,
                nlink: 1,
                blocks: 1,
                regular: true,
              },
              warningTags: [],
              selectable: true,
              recommendedKeep: false,
            },
          ],
        },
      ],
    });
    const page2 = dupesView({
      offset: 20,
      totalGroups: 21,
      groups: [
        {
          id: "g2",
          sha256: "def",
          sizeBytes: 50,
          totalLogicalBytes: 100,
          totalAllocatedBytes: 100,
          reclaimableEstimatedBytes: 50,
          cloneUncertain: false,
          keepIndex: 0,
          copies: [
            {
              path: "/c.txt",
              name: "c.txt",
              dir: "/",
              sizeBytes: 50,
              allocatedBytes: 50,
              mtimeMs: 1,
              identity: {
                dev: 1,
                ino: 3,
                size: 50,
                mtimeNs: 1,
                nlink: 1,
                blocks: 1,
                regular: true,
              },
              warningTags: [],
              selectable: true,
              recommendedKeep: true,
            },
            {
              path: "/d.txt",
              name: "d.txt",
              dir: "/",
              sizeBytes: 50,
              allocatedBytes: 50,
              mtimeMs: 1,
              identity: {
                dev: 1,
                ino: 4,
                size: 50,
                mtimeNs: 1,
                nlink: 1,
                blocks: 1,
                regular: true,
              },
              warningTags: [],
              selectable: true,
              recommendedKeep: false,
            },
          ],
        },
      ],
    });
    const viewSpy = vi
      .spyOn(cleanupR3Api, "dupesView")
      .mockImplementation(async (offset: number) =>
        offset >= 20 ? page2 : page1
      );
    const planSpy = vi
      .spyOn(cleanupR3Api, "dupesPlanCreate")
      .mockResolvedValue({
        id: "fp1",
        token: "t",
        createdAtMs: 1,
        expiresAtMs: 2,
        source: "duplicates",
        title: "Duplicates",
        state: "pending",
        items: [],
        totals: { items: 0, allocatedBytes: 0, logicalBytes: 0, files: 0 },
        notes: [],
      });

    await useCleanupDisk.getState().loadDupesView(0);
    expect(viewSpy).toHaveBeenCalledWith(0, 20, "");
    useCleanupDisk.getState().toggleDupesCopy("g1", "/b.txt", true);
    expect(useCleanupDisk.getState().dupesSelected.has("g1:/b.txt")).toBe(true);

    // Move to page 2: selection from page 1 must survive.
    await useCleanupDisk.getState().loadDupesView(20);
    expect(useCleanupDisk.getState().dupesSelected.has("g1:/b.txt")).toBe(true);

    // Selecting on page 2 and creating a plan includes both pages.
    useCleanupDisk.getState().toggleDupesCopy("g2", "/d.txt", true);
    await useCleanupDisk.getState().createDupesPlan();
    expect(planSpy).toHaveBeenCalledWith([
      { groupId: "g1", keepPath: "/a.txt", removePaths: ["/b.txt"] },
      { groupId: "g2", keepPath: "/c.txt", removePaths: ["/d.txt"] },
    ]);
  });
});

describe("R8 async response attribution (BUG-05)", () => {
  it("keeps the newer overview response when an older one resolves later", async () => {
    const first = deferred<OverviewView>();
    const second = deferred<OverviewView>();
    const spy = vi
      .spyOn(cleanupR3Api, "overview")
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    const a = useCleanupR3.getState().loadOverview();
    const b = useCleanupR3.getState().loadOverview();
    expect(spy).toHaveBeenCalledTimes(2);
    const newest = { generation: 2 } as unknown as OverviewView;
    second.resolve(newest);
    await b;
    expect(useCleanupR3.getState().overview).toBe(newest);
    first.resolve({ generation: 1 } as unknown as OverviewView);
    await a;
    expect(useCleanupR3.getState().overview).toBe(newest);
  });

  it("keeps the newer large-file response when an older one resolves later", async () => {
    const first = deferred<LargeView>();
    const second = deferred<LargeView>();
    vi.spyOn(cleanupR3Api, "largeView")
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);
    const a = useCleanupDisk.getState().loadLargeView({ offset: 0 });
    const b = useCleanupDisk.getState().loadLargeView({ offset: 200 });
    const newest = largeView({ scannedAtMs: 200 });
    second.resolve(newest);
    await b;
    expect(useCleanupDisk.getState().large?.scannedAtMs).toBe(200);
    first.resolve(largeView({ scannedAtMs: 100 }));
    await a;
    expect(useCleanupDisk.getState().large?.scannedAtMs).toBe(200);
  });
});

describe("R8 file plan result recovery (BUG-04/BUG-07)", () => {
  const plan = {
    id: "plan-1",
    token: "tok",
    createdAtMs: 1,
    expiresAtMs: 2,
    source: "smart",
    title: "Smart cleanup",
    state: "pending",
    items: [],
    totals: { items: 0, allocatedBytes: 0, logicalBytes: 0, files: 0 },
    notes: [],
  };

  it("enters an unknown terminal state instead of re-enabling confirm", async () => {
    useCleanupR3.setState({
      filePlan: plan,
      filePlanOpen: true,
      filePlanExecuting: true,
      filePlanPollFailures: 19,
    });
    vi.spyOn(cleanupR3Api, "filePlanResult").mockRejectedValue({
      code: "TIMEOUT",
      message: "timeout",
    });
    const executeSpy = vi.spyOn(cleanupR3Api, "filePlanExecute");
    await useCleanupR3.getState().pollFilePlanResult("plan-1");
    const state = useCleanupR3.getState();
    expect(state.filePlanExecuting).toBe(false);
    expect(state.filePlanUnknown).toBe(true);
    expect(state.filePlanError?.code).toBe("TIMEOUT");
    await useCleanupR3.getState().confirmFilePlan();
    expect(executeSpy).not.toHaveBeenCalled();
  });

  it("refreshes other modules after a result even without the dialog mounted", async () => {
    const overviewSpy = vi
      .spyOn(cleanupR3Api, "overview")
      .mockResolvedValue({ generation: 1 } as unknown as OverviewView);
    const statusSpy = vi
      .spyOn(cleanupApi, "scanStatus")
      .mockResolvedValue(null);
    vi.spyOn(cleanupR3Api, "filePlanResult").mockResolvedValue({
      planId: "plan-1",
      source: "smart",
      title: "Smart cleanup",
      status: "completed",
      startedAtMs: 1,
      finishedAtMs: 2,
      outcomes: [],
      totals: {
        items: 0,
        completed: 0,
        partiallyCompleted: 0,
        skipped: 0,
        blocked: 0,
        failed: 0,
        cancelled: 0,
        freedBytes: 0,
        quarantinedBytes: 0,
        skippedBytes: 0,
        failedBytes: 0,
        filesDeleted: 0,
      },
      observedVolumeDeltaBytes: null,
      historyError: null,
      errorMessage: null,
    });
    vi.spyOn(cleanupR3Api, "quarantineList").mockResolvedValue({
      entries: [],
      count: 0,
      activeCount: 0,
      activeBytes: 0,
      autoPurgeDays: 0,
    });
    vi.spyOn(cleanupApi, "historyList").mockResolvedValue([]);
    vi.spyOn(cleanupApi, "scanResult").mockRejectedValue({ code: "NOT_FOUND" });
    vi.spyOn(cleanupApi, "settingsGet").mockRejectedValue({
      code: "UNKNOWN",
    });
    vi.spyOn(cleanupApi, "protectionsList").mockRejectedValue({
      code: "UNKNOWN",
    });
    useCleanupR3.setState({
      filePlan: plan,
      filePlanOpen: true,
      filePlanExecuting: true,
    });
    await useCleanupR3.getState().pollFilePlanResult("plan-1");
    await waitFor(() => expect(overviewSpy).toHaveBeenCalled());
    expect(statusSpy).toHaveBeenCalled();
  });
});

describe("R8 developer cleanup defaults", () => {
  it("offers scan without any configured dev roots", async () => {
    const scanStart = vi
      .spyOn(cleanupApi, "scanStart")
      .mockResolvedValue({ scanId: "s1" });
    vi.spyOn(cleanupApi, "scanStatus").mockResolvedValue(null);
    useCleanup.setState({
      settings: {
        devRoots: [],
        keepDays: 7,
        scanConcurrency: 2,
        planTtlMinutes: 10,
        largeFileThresholdMb: 100,
        duplicateMinSizeMb: 4,
        quarantineAutoPurgeDays: 0,
        appExtraDirs: [],
        smartScopeJson: "",
        lastScanAtMs: null,
        lastScanState: null,
      },
      status: null,
      scan: null,
    });
    wrap(<DevCleanupPage />);
    expect(screen.queryByText(/Add folder/i)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Start scan" }));
    await waitFor(() => expect(scanStart).toHaveBeenCalledTimes(1));
  });
});
