import { describe, expect, it } from "vitest";
import {
  worktreePruneBlocker,
  worktreeRemovalBlocker,
} from "@/pages/cleanup/WorktreesPanel";
import type { WorktreeInfo } from "@/types/cleanup";

const t = (key: string) => key;

function wt(over: Partial<WorktreeInfo> = {}): WorktreeInfo {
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
    totalBytes: 0,
    buildBytes: 0,
    sourceBytes: 0,
    otherBytes: 0,
    buildCleanableBytes: 0,
    buildCandidates: 0,
    protectedReasons: [],
    isRust: false,
    removableState: undefined,
    ...over,
  };
}

describe("worktree remove/prune blockers follow backend removableState (F04)", () => {
  it("disables removal except for the backend removable state", () => {
    expect(
      worktreeRemovalBlocker(wt({ removableState: "removable" }), t)
    ).toBeNull();
    // Backend primary state wins over stale/dirty client fields.
    expect(
      worktreeRemovalBlocker(
        wt({ removableState: "removable", dirtyCount: 3, locked: true }),
        t
      )
    ).toBeNull();
    expect(worktreeRemovalBlocker(wt({ removableState: "blocked" }), t)).toBe(
      "cleanup.wt.block.blocked"
    );
    expect(
      worktreeRemovalBlocker(
        wt({ removableState: "needs_review", detached: true }),
        t
      )
    ).toBe("cleanup.wt.block.detached");
    expect(
      worktreeRemovalBlocker(
        wt({ removableState: "inaccessible", outsideRoots: true }),
        t
      )
    ).toBe("cleanup.wt.block.outside");
    expect(worktreeRemovalBlocker(wt({ removableState: "prunable" }), t)).toBe(
      "cleanup.wt.block.prunable"
    );
    expect(worktreeRemovalBlocker(wt({ removableState: "pre_clean" }), t)).toBe(
      "cleanup.wt.block.pre_clean"
    );
    expect(
      worktreeRemovalBlocker(wt({ removableState: "not_applicable" }), t)
    ).toBe("cleanup.wt.block.not_applicable");
    expect(
      worktreeRemovalBlocker(
        wt({ removableState: "not_applicable", isMain: true }),
        t
      )
    ).toBe("cleanup.wt.block.main");
  });

  it("syncs removal blockers with localized protectedReasons", () => {
    expect(
      worktreeRemovalBlocker(
        wt({
          removableState: "blocked",
          protectedReasons: ["命中保护规则：用户保护目录"],
        }),
        t,
        "en"
      )
    ).toBe("Matches protection rule: user-protected directory");
    expect(
      worktreeRemovalBlocker(
        wt({ removableState: "blocked", dirtyCount: 1 }),
        t
      )
    ).toBe("cleanup.wt.block.dirty");
  });

  it("enables prune only for prunable records that also pass repo/protection/outside checks", () => {
    expect(
      worktreePruneBlocker(
        wt({ removableState: "prunable", prunable: true }),
        t
      )
    ).toBeNull();
    expect(worktreePruneBlocker(wt(), t)).toBe("cleanup.wt.block.not_prunable");
    expect(
      worktreePruneBlocker(
        wt({ removableState: "prunable", prunable: true, locked: true }),
        t
      )
    ).toBe("cleanup.wt.block.locked");
    expect(
      worktreePruneBlocker(
        wt({
          removableState: "inaccessible",
          prunable: true,
          outsideRoots: true,
        }),
        t
      )
    ).toBe("cleanup.wt.block.outside");
    expect(
      worktreePruneBlocker(
        wt({
          removableState: "prunable",
          prunable: true,
          path: "/Volumes/External/worktree",
        }),
        t
      )
    ).toBe("cleanup.wt.block.mount");
    expect(
      worktreePruneBlocker(
        wt({
          removableState: "prunable",
          prunable: true,
          protectedReasons: ["命中保护规则：用户保护目录"],
        }),
        t,
        "en"
      )
    ).toBe("Matches protection rule: user-protected directory");
    expect(
      worktreePruneBlocker(
        wt({
          removableState: "prunable",
          prunable: true,
          protectedReasons: ["主仓库命中保护规则：用户保护目录"],
        }),
        t,
        "en"
      )
    ).toBe("Main repository matches protection rule: user-protected directory");
    // Informational stale-registration note does not block prune.
    expect(
      worktreePruneBlocker(
        wt({
          removableState: "prunable",
          prunable: true,
          protectedReasons: ["失效的 Worktree 注册记录（不自动 prune）"],
        }),
        t,
        "en"
      )
    ).toBeNull();
  });
});
