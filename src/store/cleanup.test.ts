import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanupApi } from "@/lib/cleanupApi";
import { useCleanup } from "./cleanup";
import type {
  AssetView,
  PlanView,
  Project,
  ScanSnapshot,
  WorktreeInfo,
} from "@/types/cleanup";

function makeProject(over: Partial<Project> = {}): Project {
  return {
    id: "p1",
    name: "Demo",
    path: "/repo/demo",
    root: "/repo",
    kind: "rust",
    kinds: ["rust"],
    isWorkspace: false,
    isGit: false,
    isWorktree: false,
    mainWorktree: false,
    repo: null,
    branch: null,
    head: null,
    totalBytes: 1000,
    buildBytes: 500,
    sourceBytes: 200,
    depsBytes: 100,
    otherBytes: 200,
    cleanableBytes: 100,
    cleanableCount: 1,
    protectedBytes: 0,
    activityMs: null,
    status: "cleanable",
    statusReasons: [],
    protectedReasons: [],
    rust: {
      manifestPath: "/repo/demo/Cargo.toml",
      workspaceRoot: "/repo/demo",
      targetDir: "/repo/demo/target",
      buildDir: "/repo/demo/target",
      sameDir: true,
      shared: false,
      outsideAuthorized: false,
      buildState: "idle",
      buildStateReasons: [],
      cargoVersion: "1.95.0",
      cargoVersionVerified: true,
      error: null,
      cleanableBytes: 100,
      cleanableCount: 1,
      profileCleanableBytes: 0,
      profileCleanableCount: 0,
      standardCleanableBytes: 0,
      standardCleanableCount: 0,
      customDir: false,
      profiles: [
        {
          dir: "/repo/demo/target/debug",
          label: "debug",
          triple: null,
          lockPath: "/repo/demo/target/debug/.cargo-lock",
          targetLockPath: null,
          buildState: "idle",
          buildStateReasons: [],
          incrementalBytes: 100,
          fingerprintBytes: 0,
          depsBytes: 0,
          buildBytes: 0,
          docBytes: 0,
          examplesBytes: 0,
          binaryBytes: 0,
          unknownBytes: 0,
          cleanableBytes: 100,
          cleanableCount: 1,
          rows: [
            {
              id: "r1",
              candidateId: "u1",
              kind: "incremental_unit",
              name: "a/s-1",
              path: "/repo/demo/target/debug/incremental/a/s-1",
              profile: "debug",
              triple: null,
              status: "cleanable",
              allocatedBytes: 100,
              reclaimableBytes: 100,
              sharedHardlinkBytes: 0,
              logicalBytes: 100,
              files: 1,
              newestMtimeMs: 1,
              reasons: [],
              defaultSelected: true,
              cleanupMode: "light",
              requiresRebuild: false,
            },
          ],
        },
      ],
    },
    ...over,
  };
}

function makeAsset(over: Partial<AssetView> = {}): AssetView {
  return {
    id: "a1",
    projectId: "p1",
    projectName: "Demo",
    root: "/repo/demo",
    ecosystem: "node",
    kind: "node_modules",
    scope: "project",
    displayName: "node_modules",
    path: "/repo/demo/node_modules",
    allocatedBytes: 200,
    reclaimableBytes: 200,
    sharedHardlinkBytes: 0,
    files: 10,
    newestMtimeMs: 1,
    cleanable: true,
    reasons: [],
    defaultSelected: false,
    requiresRebuild: false,
    requiresReinstall: true,
    requiresNetwork: true,
    risk: "medium",
    recovery: "Reinstall dependencies",
    evidence: [],
    commandAction: null,
    ...over,
  };
}

function makeWorktree(over: Partial<WorktreeInfo> = {}): WorktreeInfo {
  return {
    id: "w1",
    projectId: "p1",
    repoRoot: "/repo",
    repoName: "repo",
    repositoryId: "repo1",
    commonGitDir: "/repo/.git",
    gitDir: "/repo/.git/worktrees/w1",
    path: "/repo/w1",
    name: "w1",
    branch: "feature",
    branchFull: "refs/heads/feature",
    head: "abc123",
    isMain: false,
    locked: false,
    lockedReason: null,
    detached: false,
    prunable: false,
    dirtyCount: 0,
    stagedCount: 0,
    untrackedCount: 0,
    conflictedCount: 0,
    ignoredTotal: 0,
    ignoredProtected: [],
    ignoredRegenCount: 0,
    ignoredUnknownCount: 0,
    integration: "integrated",
    integrationEvidence: "",
    baseRef: "main",
    gitStatusUnknown: false,
    activeAgent: "none_managed",
    activeState: "managed_idle",
    building: false,
    buildState: "idle",
    outsideRoots: false,
    accessible: true,
    totalBytes: 100,
    buildBytes: 50,
    sourceBytes: 40,
    otherBytes: 10,
    buildCleanableBytes: 50,
    buildCandidates: 1,
    protectedReasons: [],
    isRust: true,
    removableState: "removable",
    ...over,
  };
}

function makeSnapshot(over: Partial<ScanSnapshot> = {}): ScanSnapshot {
  const asset = makeAsset();
  const project = makeProject({ assets: [asset] });
  return {
    scanId: "scan-1",
    generation: 1,
    createdAtMs: 1000,
    durationMs: 100,
    state: "completed",
    roots: ["/repo"],
    projects: [project],
    worktrees: [],
    assets: [asset],
    globalCaches: [],
    errors: {
      permissionDenied: 0,
      notFound: 0,
      other: 0,
      metadataFailed: 0,
      samples: [],
      truncated: false,
    },
    incomplete: false,
    totals: {
      projects: 1,
      totalBytes: 1000,
      buildBytes: 500,
      cleanableBytes: 300,
      cleanableCandidates: 2,
      buildingProjects: 0,
      protectedProjects: 0,
      worktrees: 0,
    },
    ...over,
  };
}

function makePlan(id = "plan-1"): PlanView {
  return {
    id,
    scanId: "scan-1",
    createdAtMs: 1,
    expiresAtMs: 2,
    confirmToken: "token",
    items: [],
    assetItems: [],
    worktreeItems: [],
    skipped: [],
    totals: { itemCount: 1, freedBytes: 100 },
  };
}

function runningStatus(over: Record<string, unknown> = {}) {
  return {
    scanId: "scan-2",
    generation: 2,
    state: "completed" as const,
    phase: "done",
    entriesScanned: 0,
    projectsFound: 1,
    candidatesFound: 1,
    permissionDenied: 0,
    errorsTotal: 0,
    startedAtMs: 1,
    finishedAtMs: 2,
    elapsedMs: 1,
    incomplete: false,
    errorMessage: null,
    ...over,
  };
}

beforeEach(() => {
  useCleanup.setState(useCleanup.getInitialState(), true);
  vi.spyOn(cleanupApi, "settingsGet").mockResolvedValue({
    devRoots: ["/repo"],
    keepDays: 7,
    scanConcurrency: 2,
    planTtlMinutes: 10,
    lastScanAtMs: null,
    lastScanState: null,
  });
  vi.spyOn(cleanupApi, "protectionsList").mockResolvedValue({
    user: [],
    builtin: [],
  });
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("cleanup store selection scoping (F01)", () => {
  it("filters createPlan ids by the active dev tab / worktree mode", async () => {
    const planCreate = vi
      .spyOn(cleanupApi, "planCreate")
      .mockResolvedValue(makePlan());
    const snapshot = makeSnapshot({
      globalCaches: [
        {
          id: "gc1",
          ecosystem: "npm",
          name: "npm cache",
          path: "/home/.npm",
          exists: true,
          state: "available",
          toolVersion: "10",
          allocatedBytes: 50,
          reclaimableBytes: 50,
          files: 2,
          cleanable: true,
          candidateId: "gc1",
          action: "tree_delete",
          requiresNetwork: false,
          notes: [],
          recovery: "",
        },
      ],
      worktrees: [makeWorktree()],
    });
    const selected = new Set(["u1", "a1", "gc1", "wt:w1"]);
    useCleanup.setState({
      scan: snapshot,
      selected,
      devTab: "projects",
    });
    await useCleanup.getState().createPlan();
    expect(planCreate).toHaveBeenLastCalledWith(["u1", "a1"]);

    useCleanup.setState({ devTab: "caches", selected: new Set(selected) });
    await useCleanup.getState().createPlan();
    expect(planCreate).toHaveBeenLastCalledWith(["gc1"]);

    useCleanup.setState({
      devTab: "worktrees",
      worktreeMode: "clean",
      selected: new Set(selected),
    });
    await useCleanup.getState().createPlan();
    expect(planCreate).toHaveBeenLastCalledWith(["u1", "a1"]);

    useCleanup.setState({
      worktreeMode: "remove",
      selected: new Set(selected),
    });
    await useCleanup.getState().createPlan();
    expect(planCreate).toHaveBeenLastCalledWith(["wt:w1"]);
  });

  it("clears selection on tab / worktree-mode switches", () => {
    useCleanup.setState({ selected: new Set(["u1"]) });
    useCleanup.getState().setDevTab("caches");
    expect(useCleanup.getState().selected.size).toBe(0);

    useCleanup.setState({ selected: new Set(["wt:w1"]) });
    useCleanup.getState().setWorktreeMode("remove");
    expect(useCleanup.getState().selected.size).toBe(0);
  });

  it("refuses to create heterogeneous plans with explicit invisible ids", async () => {
    const planCreate = vi
      .spyOn(cleanupApi, "planCreate")
      .mockResolvedValue(makePlan());
    useCleanup.setState({
      scan: makeSnapshot(),
      selected: new Set(["u1"]),
      devTab: "projects",
    });
    const ok = await useCleanup.getState().createPlan(["gc1", "wt:w1", "u1"]);
    expect(ok).toBe(true);
    expect(planCreate).toHaveBeenCalledWith(["u1"]);
  });
});

describe("cleanup store stale snapshot and scan lifecycle (F02/F16)", () => {
  it("marks an existing snapshot stale immediately when a scan starts and clears selection", async () => {
    vi.useFakeTimers();
    try {
      vi.spyOn(cleanupApi, "scanStart").mockResolvedValue({ scanId: "scan-2" });
      vi.spyOn(cleanupApi, "scanStatus").mockResolvedValue(
        runningStatus({ state: "running", finishedAtMs: null })
      );
      const snapshot = makeSnapshot();
      useCleanup.setState({
        scan: snapshot,
        status: runningStatus({ state: "completed", scanId: "scan-1" }),
        selected: new Set(["u1"]),
      });
      await useCleanup.getState().startScan();
      const state = useCleanup.getState();
      expect(state.scan?.stale).toBe(true);
      expect(state.selected.size).toBe(0);
      expect(state.scanLoading).toBe(false);
    } finally {
      vi.clearAllTimers();
      vi.useRealTimers();
    }
  });

  it("does not start a scan while a refresh is in flight", async () => {
    const scanStart = vi
      .spyOn(cleanupApi, "scanStart")
      .mockResolvedValue({ scanId: "scan-2" });
    useCleanup.setState({ refreshing: "project" });
    await useCleanup.getState().startScan();
    expect(scanStart).not.toHaveBeenCalled();
  });

  it("keeps old snapshot stale on cancelled / failed scan without re-reading it", async () => {
    const scanResult = vi
      .spyOn(cleanupApi, "scanResult")
      .mockResolvedValue(makeSnapshot());
    const snapshot = makeSnapshot();
    useCleanup.setState({
      scan: snapshot,
      status: runningStatus({ state: "running", scanId: "scan-2" }),
      selected: new Set(["u1"]),
    });
    await useCleanup.getState().handleScanFinished({
      scan_id: "scan-2",
      generation: 2,
      state: "cancelled",
      projects: 1,
      candidates: 1,
      incomplete: false,
      permission_denied: 0,
      errors_total: 0,
      elapsed_ms: 10,
      error_message: null,
    });
    const state = useCleanup.getState();
    expect(scanResult).not.toHaveBeenCalled();
    expect(state.scan?.stale).toBe(true);
    expect(state.selected.size).toBe(0);
  });

  it("resets scanLoading when a loadScanResult is superseded", async () => {
    let resolveFirst!: (value: ScanSnapshot) => void;
    const first = new Promise<ScanSnapshot>((resolve) => {
      resolveFirst = resolve;
    });
    vi.spyOn(cleanupApi, "scanResult")
      .mockReturnValueOnce(first)
      .mockResolvedValueOnce(makeSnapshot({ scanId: "scan-2" }));
    useCleanup.setState({
      status: runningStatus({ state: "completed", scanId: "scan-1" }),
    });
    const p1 = useCleanup.getState().loadScanResult();
    expect(useCleanup.getState().scanLoading).toBe(true);
    const p2 = useCleanup.getState().loadScanResult();
    await p2;
    expect(useCleanup.getState().scan?.scanId).toBe("scan-2");
    resolveFirst(makeSnapshot());
    await p1;
    expect(useCleanup.getState().scanLoading).toBe(false);
  });
});

describe("cleanup store batch protection (F10)", () => {
  it("refreshes protections once, marks scan stale and clears selection", async () => {
    const add = vi.spyOn(cleanupApi, "protectionsAdd").mockResolvedValue({
      id: "rule-1",
      kind: "path",
      value: "/a",
      note: "Bulk protection",
    });
    const list = vi.spyOn(cleanupApi, "protectionsList").mockResolvedValue({
      user: [
        { id: "rule-1", kind: "path", value: "/a", note: "Bulk protection" },
      ],
      builtin: [],
    });
    useCleanup.setState({
      scan: makeSnapshot(),
      selected: new Set(["u1"]),
      protections: { user: [], builtin: [] },
    });
    const result = await useCleanup
      .getState()
      .addProtectionsBatch([
        { kind: "path", value: "/a", note: "Bulk protection" },
      ]);
    expect(result).toEqual({ added: 1, duplicates: 0, failed: null });
    expect(add).toHaveBeenCalledTimes(1);
    expect(list).toHaveBeenCalledTimes(1);
    const state = useCleanup.getState();
    expect(state.scan?.stale).toBe(true);
    expect(state.selected.size).toBe(0);
    expect(state.protections?.user[0].value).toBe("/a");
  });

  it("classifies duplicates by error code without matching message text", async () => {
    const add = vi.spyOn(cleanupApi, "protectionsAdd").mockRejectedValue({
      code: "PROTECTION_EXISTS",
      message: "some unrelated text",
    });
    useCleanup.setState({
      scan: makeSnapshot(),
      protections: { user: [], builtin: [] },
    });
    const result = await useCleanup
      .getState()
      .addProtectionsBatch([{ kind: "path", value: "/b" }]);
    expect(result).toEqual({ added: 0, duplicates: 1, failed: null });
    expect(add).toHaveBeenCalledTimes(1);

    add.mockRejectedValueOnce({
      code: "PERMISSION_DENIED",
      message: "该保护规则已存在",
    });
    const failed = await useCleanup
      .getState()
      .addProtectionsBatch([{ kind: "path", value: "/c" }]);
    expect(failed.duplicates).toBe(0);
    expect(failed.failed?.code).toBe("PERMISSION_DENIED");
  });
});

describe("cleanup store plan polling terminal state (F07)", () => {
  it("enters executionLost on NOT_FOUND and blocks confirmation", async () => {
    const planExecute = vi
      .spyOn(cleanupApi, "planExecute")
      .mockResolvedValue(true);
    vi.spyOn(cleanupApi, "planResult").mockRejectedValue({
      code: "NOT_FOUND",
      message: "清理计划不存在或已失效",
    });
    useCleanup.setState({
      planDialogOpen: true,
      plan: makePlan(),
      executing: true,
      planBusy: true,
    });
    await useCleanup.getState().pollPlanResult("plan-1");
    let state = useCleanup.getState();
    expect(state.executionLost).toBe(true);
    expect(state.executing).toBe(false);
    expect(state.planBusy).toBe(false);
    expect(state.planError?.code).toBe("NOT_FOUND");

    await useCleanup.getState().confirmPlan();
    expect(planExecute).not.toHaveBeenCalled();
    state = useCleanup.getState();
    expect(state.executionLost).toBe(true);
  });

  it("enters executionLost after ten consecutive poll failures", async () => {
    vi.spyOn(cleanupApi, "planResult").mockRejectedValue({
      code: "INTERNAL_ERROR",
      message: "boom",
    });
    useCleanup.setState({
      planDialogOpen: true,
      plan: makePlan(),
      executing: true,
      planBusy: true,
    });
    for (let i = 0; i < 9; i += 1) {
      await useCleanup.getState().pollPlanResult("plan-1");
      expect(useCleanup.getState().executionLost).toBe(false);
    }
    await useCleanup.getState().pollPlanResult("plan-1");
    expect(useCleanup.getState().executionLost).toBe(true);
    expect(useCleanup.getState().executing).toBe(false);
  });
});
