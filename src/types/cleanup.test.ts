import { describe, expect, it } from "vitest";
import {
  candidateIdsForProject,
  cleanableRows,
  worktreeRemovableState,
  type Project,
  type WorktreeInfo,
} from "./cleanup";

function project(rust: Project["rust"]): Project {
  return {
    id: "p1",
    name: "demo",
    path: "/tmp/demo",
    root: "/tmp",
    kind: "rust",
    kinds: ["rust"],
    isWorkspace: false,
    isGit: false,
    isWorktree: false,
    mainWorktree: false,
    repo: null,
    branch: null,
    head: null,
    totalBytes: 0,
    buildBytes: 0,
    sourceBytes: 0,
    depsBytes: 0,
    otherBytes: 0,
    cleanableBytes: 0,
    cleanableCount: 0,
    protectedBytes: 0,
    activityMs: null,
    status: "cleanable",
    statusReasons: [],
    protectedReasons: [],
    rust,
  };
}

describe("cleanup selection helpers", () => {
  it("only exposes verified cleanable rows with candidate ids", () => {
    const p = project({
      manifestPath: "/tmp/demo/Cargo.toml",
      workspaceRoot: "/tmp/demo",
      targetDir: "/tmp/demo/target",
      buildDir: "/tmp/demo/target",
      sameDir: true,
      shared: false,
      outsideAuthorized: false,
      buildState: "idle",
      buildStateReasons: [],
      cargoVersion: "1.95.0",
      cargoVersionVerified: true,
      error: null,
      cleanableBytes: 1024,
      cleanableCount: 1,
      profileCleanableBytes: 0,
      profileCleanableCount: 0,
      standardCleanableBytes: 0,
      standardCleanableCount: 0,
      customDir: false,
      profiles: [
        {
          dir: "/tmp/demo/target/debug",
          label: "debug",
          triple: null,
          lockPath: "/tmp/demo/target/debug/.cargo-lock",
          targetLockPath: null,
          buildState: "idle",
          buildStateReasons: [],
          incrementalBytes: 2048,
          fingerprintBytes: 0,
          depsBytes: 0,
          buildBytes: 0,
          docBytes: 0,
          examplesBytes: 0,
          binaryBytes: 0,
          unknownBytes: 0,
          cleanableBytes: 1024,
          cleanableCount: 1,
          rows: [
            {
              id: "r1",
              candidateId: "u1",
              kind: "incremental_unit",
              name: "a/s-1",
              path: "/tmp/demo/target/debug/incremental/a/s-1",
              profile: "debug",
              triple: null,
              status: "cleanable",
              allocatedBytes: 1024,
              reclaimableBytes: 1024,
              sharedHardlinkBytes: 0,
              logicalBytes: 512,
              files: 2,
              newestMtimeMs: 1,
              reasons: [],
              defaultSelected: true,
              cleanupMode: "light",
              requiresRebuild: false,
            },
            {
              id: "r2",
              candidateId: "u2",
              kind: "incremental_unit",
              name: "b/s-2",
              path: "/tmp/demo/target/debug/incremental/b/s-2",
              profile: "debug",
              triple: null,
              status: "protected",
              allocatedBytes: 2048,
              reclaimableBytes: 2048,
              sharedHardlinkBytes: 0,
              logicalBytes: 2048,
              files: 1,
              newestMtimeMs: 1,
              reasons: ["保护"],
              defaultSelected: false,
              cleanupMode: "light",
              requiresRebuild: false,
            },
          ],
        },
      ],
    });
    expect(cleanableRows(p).map((r) => r.candidateId)).toEqual(["u1"]);
    expect(candidateIdsForProject(p)).toEqual(["u1"]);
    expect(candidateIdsForProject(null)).toEqual([]);
    expect(cleanableRows(project(null))).toEqual([]);
  });
});

function wt(over: Partial<WorktreeInfo>): WorktreeInfo {
  return {
    id: "d1",
    projectId: null,
    repoRoot: "/tmp/repo",
    repoName: "repo",
    repositoryId: "repo1",
    commonGitDir: "/tmp/repo/.git",
    gitDir: "/tmp/repo/.git/worktrees/w",
    path: "/tmp/w",
    name: "w",
    branch: "w",
    branchFull: "refs/heads/w",
    head: "abc",
    baseRef: "main",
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
    gitStatusUnknown: false,
    activeAgent: "none_managed",
    activeState: "managed_idle",
    building: false,
    buildState: "idle",
    outsideRoots: false,
    accessible: true,
    totalBytes: 0,
    buildBytes: 0,
    sourceBytes: 0,
    otherBytes: 0,
    buildCleanableBytes: 0,
    buildCandidates: 0,
    protectedReasons: [],
    isRust: false,
    ...over,
  };
}

describe("worktreeRemovableState (legacy snapshot fallback)", () => {
  it("maps exclusive primary states consistently with the backend model", () => {
    expect(
      worktreeRemovableState(wt({ isMain: true, removableState: undefined }))
    ).toBe("not_applicable");
    expect(worktreeRemovableState(wt({ removableState: undefined }))).toBe(
      "removable"
    );
    expect(
      worktreeRemovableState(
        wt({ outsideRoots: true, removableState: undefined })
      )
    ).toBe("inaccessible");
    expect(
      worktreeRemovableState(wt({ prunable: true, removableState: undefined }))
    ).toBe("prunable");
    expect(
      worktreeRemovableState(wt({ dirtyCount: 1, removableState: undefined }))
    ).toBe("blocked");
    expect(
      worktreeRemovableState(
        wt({
          detached: true,
          branch: null,
          branchFull: null,
          integration: "unknown",
          removableState: undefined,
        })
      )
    ).toBe("needs_review");
    expect(
      worktreeRemovableState(
        wt({ integration: "unknown", removableState: undefined })
      )
    ).toBe("needs_review");
    expect(
      worktreeRemovableState(
        wt({ integration: "unmerged", removableState: undefined })
      )
    ).toBe("blocked");
    expect(
      worktreeRemovableState(
        wt({
          ignoredUnknownCount: 2,
          buildCandidates: 1,
          removableState: undefined,
        })
      )
    ).toBe("pre_clean");
    expect(
      worktreeRemovableState(
        wt({
          ignoredUnknownCount: 2,
          buildCandidates: 0,
          removableState: undefined,
        })
      )
    ).toBe("blocked");
    // Backend-provided state always wins.
    expect(worktreeRemovableState(wt({ removableState: "pre_clean" }))).toBe(
      "pre_clean"
    );
  });
});

describe("candidateIdsForProject parity (F05)", () => {
  it("includes cleanable profile/unit rows and project-scope assets", () => {
    const base = project({
      manifestPath: "/tmp/demo/Cargo.toml",
      workspaceRoot: "/tmp/demo",
      targetDir: "/tmp/demo/target",
      buildDir: "/tmp/demo/target",
      sameDir: true,
      shared: false,
      outsideAuthorized: false,
      buildState: "idle",
      buildStateReasons: [],
      cargoVersion: "1.95.0",
      cargoVersionVerified: true,
      error: null,
      cleanableBytes: 2048,
      cleanableCount: 2,
      profileCleanableBytes: 1024,
      profileCleanableCount: 1,
      standardCleanableBytes: 0,
      standardCleanableCount: 0,
      customDir: false,
      profiles: [
        {
          dir: "/tmp/demo/target/debug",
          label: "debug",
          triple: null,
          lockPath: "/tmp/demo/target/debug/.cargo-lock",
          targetLockPath: null,
          buildState: "idle",
          buildStateReasons: [],
          incrementalBytes: 0,
          fingerprintBytes: 1024,
          depsBytes: 0,
          buildBytes: 0,
          docBytes: 0,
          examplesBytes: 0,
          binaryBytes: 0,
          unknownBytes: 0,
          cleanableBytes: 1024,
          cleanableCount: 1,
          rows: [
            {
              id: "pf1-row",
              candidateId: "pf1",
              kind: "profile_artifacts",
              name: "deps + fingerprint + build",
              path: "/tmp/demo/target/debug",
              profile: "debug",
              triple: null,
              status: "cleanable",
              allocatedBytes: 1024,
              reclaimableBytes: 1024,
              sharedHardlinkBytes: 0,
              logicalBytes: 1024,
              files: 5,
              newestMtimeMs: 1,
              reasons: [],
              defaultSelected: true,
              cleanupMode: "full",
              requiresRebuild: true,
            },
          ],
        },
      ],
    });
    const withAsset = {
      ...base,
      assets: [
        {
          id: "a1",
          projectId: "p1",
          projectName: "demo",
          root: "/tmp/demo",
          ecosystem: "node",
          kind: "node_modules",
          scope: "project" as const,
          displayName: "node_modules",
          path: "/tmp/demo/node_modules",
          allocatedBytes: 1024,
          reclaimableBytes: 1024,
          sharedHardlinkBytes: 0,
          files: 3,
          newestMtimeMs: 1,
          cleanable: true,
          reasons: [],
          defaultSelected: false,
          requiresRebuild: false,
          requiresReinstall: true,
          requiresNetwork: true,
          risk: "medium" as const,
          recovery: "",
          evidence: [],
          commandAction: null,
        },
      ],
    };
    expect(candidateIdsForProject(withAsset)).toEqual(["pf1", "a1"]);
  });
});
