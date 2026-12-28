import { screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { renderWithProviders } from "@/components/test-utils";
import type { ExecutionResultView, PlanView } from "@/types/cleanup";
import { useCleanup } from "@/store/cleanup";
import { PlanDialog } from "./PlanDialog";

const plan: PlanView = {
  id: "plan-1",
  scanId: "scan-1",
  createdAtMs: 1,
  expiresAtMs: 2,
  confirmToken: "token",
  items: [],
  skipped: [],
  totals: { itemCount: 2, freedBytes: 8 },
};

const result: ExecutionResultView = {
  planId: "plan-1",
  status: "cancelled",
  startedAtMs: 1,
  finishedAtMs: 2,
  outcomes: [
    {
      candidateId: "c1",
      projectId: "p1",
      projectName: "demo",
      profileLabel: "debug",
      triple: null,
      unitPath: "/tmp/demo/a",
      profileDir: "/tmp/demo",
      status: "completed",
      reasonCode: "COMPLETED",
      reason: "已删除增量缓存",
      freedBytes: 28,
      plannedBytes: 28,
      allocatedBytes: 28,
      filesDeleted: 3,
      filesRemaining: 0,
      sharedHardlinkBytes: 0,
    },
    {
      candidateId: "c2",
      projectId: "p1",
      projectName: "demo",
      profileLabel: "debug",
      triple: null,
      unitPath: "/tmp/demo/b",
      profileDir: "/tmp/demo",
      status: "partially_completed",
      reasonCode: "CANCELLED",
      reason: "清理被取消，已删除的文件不会恢复",
      freedBytes: 8,
      plannedBytes: 100,
      allocatedBytes: 100,
      filesDeleted: 1,
      filesRemaining: 10,
      sharedHardlinkBytes: 0,
    },
  ],
  totals: {
    total: 2,
    processed: 2,
    completed: 1,
    partiallyCompleted: 1,
    skipped: 0,
    blocked: 0,
    failed: 0,
    cancelled: 0,
    deletedCount: 2,
    freedBytes: 36,
    plannedBytes: 128,
    skippedBytes: 0,
    failedBytes: 0,
    sharedHardlinkBytes: 0,
    observedVolumeDeltaBytes: 0,
    volumeBeforeBytes: 1,
    volumeAfterBytes: 1,
  },
  historyError: null,
  errorMessage: null,
};

describe("PlanDialog result", () => {
  beforeEach(() => {
    localStorage.setItem("agentgate_locale", "en");
    useCleanup.setState({
      planDialogOpen: true,
      plan,
      result,
      executing: false,
      planBusy: false,
      progress: null,
      planError: null,
    });
  });
  afterEach(() => {
    useCleanup.setState({
      planDialogOpen: false,
      plan: null,
      result: null,
      executing: false,
    });
    localStorage.removeItem("agentgate_locale");
  });

  it("localizes backend outcome reasons and separates completed from partial items", () => {
    renderWithProviders(<PlanDialog />);
    expect(screen.getByText("Incremental cache deleted")).toBeTruthy();
    expect(screen.queryByText("已删除增量缓存")).toBeNull();
    expect(screen.getByText("Partially completed")).toBeTruthy();
    const completedCard = screen.getByText("Completed items").parentElement;
    expect(completedCard?.textContent).toContain("1");
    expect(screen.getByText("1 partially completed")).toBeTruthy();
  });
});
