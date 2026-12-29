import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithProviders } from "@/components/test-utils";
import { cleanupApi } from "@/lib/cleanupApi";
import { useCleanup } from "@/store/cleanup";
import type {
  AssetView,
  PlanView,
  Project,
  ScanSnapshot,
  WorktreeInfo,
} from "@/types/cleanup";
import { DevCleanupPage } from "./DevCleanupPage";
import { DiskBasicPage } from "./DiskBasicPage";
import { GlobalCachesPanel } from "./GlobalCachesPanel";
import { RustArtifactsPage } from "./RustArtifactsPage";
import { WorktreesPanel } from "./WorktreesPanel";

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

function makePlan(): PlanView {
  return {
    id: "plan-1",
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

const completedStatus = {
  scanId: "scan-1",
  generation: 1,
  state: "completed" as const,
  phase: "done",
  entriesScanned: 1,
  projectsFound: 1,
  candidatesFound: 1,
  permissionDenied: 0,
  errorsTotal: 0,
  startedAtMs: 1,
  finishedAtMs: 2,
  elapsedMs: 1,
  incomplete: false,
  errorMessage: null,
};

const settings = {
  devRoots: ["/repo"],
  keepDays: 7,
  scanConcurrency: 2,
  planTtlMinutes: 10,
  lastScanAtMs: null,
  lastScanState: null,
};

beforeEach(() => {
  localStorage.setItem("agentgate_locale", "en");
  useCleanup.setState(useCleanup.getInitialState(), true);
});
afterEach(() => {
  vi.restoreAllMocks();
  localStorage.removeItem("agentgate_locale");
});

describe("DevCleanupPage header select-all (F06) with unavailable projects", () => {
  it("selects all visible cleanable projects and clears on second click", () => {
    const empty = makeProject({
      id: "p2",
      name: "Empty",
      path: "/repo/empty",
      rust: null,
      kinds: ["node"],
      kind: "node",
      status: "idle",
      cleanableBytes: 0,
      cleanableCount: 0,
      totalBytes: 10,
      buildBytes: 0,
      sourceBytes: 10,
      depsBytes: 0,
      otherBytes: 0,
    });
    const snapshot = makeSnapshot({
      projects: [makeProject({ assets: [makeAsset()] }), empty],
      totals: { ...makeSnapshot().totals, projects: 2 },
    });
    useCleanup.setState({
      settings,
      status: completedStatus,
      scan: snapshot,
    });
    renderWithProviders(<DevCleanupPage />);
    const header = screen.getByRole("checkbox", {
      name: "Select all cleanable projects in the filtered results",
    }) as HTMLInputElement;
    const demo = screen.getByRole("checkbox", {
      name: "Select project Demo",
    }) as HTMLInputElement;
    const emptyBox = screen.getByRole("checkbox", {
      name: "Select project Empty",
    }) as HTMLInputElement;
    expect(emptyBox.disabled).toBe(true);
    expect(header.checked).toBe(false);
    expect(demo.checked).toBe(false);

    fireEvent.click(header);
    expect(header.checked).toBe(true);
    expect(demo.checked).toBe(true);
    expect(useCleanup.getState().selected.has("u1")).toBe(true);
    expect(useCleanup.getState().selected.has("a1")).toBe(true);

    fireEvent.click(header);
    expect(header.checked).toBe(false);
    expect(demo.checked).toBe(false);
    expect(useCleanup.getState().selected.size).toBe(0);
  });

  it("disables asset selection and plan creation on a stale snapshot (F03/F17)", () => {
    const project = makeProject({ assets: [makeAsset()] });
    const snapshot = makeSnapshot({
      projects: [project],
      stale: true,
    });
    useCleanup.setState({
      settings,
      status: completedStatus,
      scan: snapshot,
      selected: new Set(["u1"]),
      inspectorProjectId: "p1",
    });
    renderWithProviders(<DevCleanupPage />);
    expect(screen.getByText(/This scan result is stale/)).toBeTruthy();
    const assetBox = screen.getByRole("checkbox", {
      name: "node_modules",
    }) as HTMLInputElement;
    expect(assetBox.disabled).toBe(true);
    const planButton = screen.getByRole("button", {
      name: "Generate cleanup plan",
    }) as HTMLButtonElement;
    expect(planButton.disabled).toBe(true);
  });
});

describe("GlobalCachesPanel scoped selection and stale state (F01/F03)", () => {
  it("counts and sends only selected global caches", async () => {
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
    });
    useCleanup.setState({
      scan: snapshot,
      selected: new Set(["gc1", "u1"]),
      devTab: "caches",
    });
    renderWithProviders(<GlobalCachesPanel />);
    expect(screen.getByText(/1 selected ·/)).toBeTruthy();
    const create = screen.getByRole("button", {
      name: "Create cache plan",
    }) as HTMLButtonElement;
    expect(create.disabled).toBe(false);
    fireEvent.click(create);
    await waitFor(() => expect(planCreate).toHaveBeenCalledWith(["gc1"]));
  });

  it("shows stale banner and disables cache selection/plan on stale snapshot", () => {
    const snapshot = makeSnapshot({
      stale: true,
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
    });
    useCleanup.setState({
      scan: snapshot,
      selected: new Set(["gc1"]),
      devTab: "caches",
    });
    renderWithProviders(<GlobalCachesPanel />);
    expect(screen.getByText(/This scan result is stale/)).toBeTruthy();
    const cacheBox = screen.getByRole("checkbox", {
      name: "npm cache",
    }) as HTMLInputElement;
    expect(cacheBox.disabled).toBe(true);
    const create = screen.getByRole("button", {
      name: "Create cache plan",
    }) as HTMLButtonElement;
    expect(create.disabled).toBe(true);
  });
});

describe("WorktreesPanel stale snapshot (F03)", () => {
  it("shows stale banner and disables selection modes", () => {
    const snapshot = makeSnapshot({
      stale: true,
      worktrees: [makeWorktree()],
    });
    useCleanup.setState({ scan: snapshot, devTab: "worktrees" });
    renderWithProviders(<WorktreesPanel />);
    expect(screen.getByText(/This scan result is stale/)).toBeTruthy();
    const cleanMode = screen.getByRole("button", {
      name: "Clean caches/deps only",
    }) as HTMLButtonElement;
    const removeMode = screen.getByRole("button", {
      name: "Remove worktree (keep branch)",
    }) as HTMLButtonElement;
    const pruneMode = screen.getByRole("button", {
      name: "Prune stale registrations",
    }) as HTMLButtonElement;
    expect(cleanMode.disabled).toBe(true);
    expect(removeMode.disabled).toBe(true);
    expect(pruneMode.disabled).toBe(true);
  });
});

describe("RustArtifactsPage stale route (F03)", () => {
  it("shows stale banner and disables rows, modes and plan creation", () => {
    const snapshot = makeSnapshot({ stale: true });
    useCleanup.setState({
      scan: snapshot,
      selected: new Set(["u1"]),
      devTab: "projects",
    });
    renderWithProviders(<RustArtifactsPage />, {
      route: "/cleanup/dev/rust?project=p1",
    });
    expect(screen.getByText(/This scan result is stale/)).toBeTruthy();
    const row = screen.getByRole("checkbox", {
      name: "a/s-1 (debug)",
    }) as HTMLInputElement;
    expect(row.disabled).toBe(true);
    const light = screen.getByRole("button", {
      name: "Light",
    }) as HTMLButtonElement;
    expect(light.disabled).toBe(true);
    const planButton = screen.getByRole("button", {
      name: "Generate cleanup plan",
    }) as HTMLButtonElement;
    expect(planButton.disabled).toBe(true);
  });
});

describe("DiskBasicPage stale banner and table scroll (F03/F22)", () => {
  it("shows stale banner and keeps the table horizontally scrollable", () => {
    const snapshot = makeSnapshot({ stale: true });
    useCleanup.setState({ scan: snapshot });
    const { container } = renderWithProviders(<DiskBasicPage />);
    expect(screen.getByText(/This scan result is stale/)).toBeTruthy();
    const table = container.querySelector("table");
    expect(table?.className).toContain("min-w-[760px]");
    expect(table?.parentElement?.className).toContain("overflow-x-auto");
  });
});

describe("DevCleanupPage refresh metadata on non-project tabs (F12/F13)", () => {
  it("shows localized refresh scope and omits the elapsed placeholder when duration is absent", () => {
    const snapshot = makeSnapshot({
      refreshedAtMs: 5000,
      refreshScope: "global-caches",
      refreshDurationMs: null,
    });
    useCleanup.setState({
      settings,
      status: completedStatus,
      scan: snapshot,
      devTab: "caches",
    });
    renderWithProviders(<DevCleanupPage />);
    expect(screen.getByText(/Last local refresh/)).toBeTruthy();
    expect(screen.getByText(/Global caches/)).toBeTruthy();
    expect(screen.queryByText(/用时 —/)).toBeNull();
  });
});
