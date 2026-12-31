import { describe, it, expect, beforeEach, vi, afterEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { I18nProvider } from "@/lib/i18n";
import { FilePlanDialog } from "./FilePlanDialog";
import { useCleanupR3 } from "@/store/cleanupR3";
import { cleanupR3Api } from "@/lib/cleanupR3Api";
import type { FilePlanView } from "@/types/cleanupR3";

function plan(mode: "quarantine" | "purge"): FilePlanView {
  return {
    id: "plan-1",
    token: "tok",
    createdAtMs: Date.now(),
    expiresAtMs: Date.now() + 600_000,
    source: mode === "purge" ? "quarantine_purge" : "smart",
    title: mode === "purge" ? "清空隔离区" : "智能清理",
    state: "pending",
    notes: [
      mode === "purge"
        ? "清空后将彻底删除所选隔离条目且不可恢复"
        : "移入隔离区",
    ],
    items: [
      {
        id: "i1",
        title: "demo.bin",
        path: "/tmp/demo.bin",
        kind: "file",
        source: mode === "purge" ? "quarantine_purge" : "smart",
        ruleId: "r",
        category: "cache",
        risk: "low",
        tier: "A",
        reason: "cleanup.smart.why.appCache",
        evidence: "exact_bundle_id",
        recoverable: mode !== "purge",
        allocatedBytes: 2048,
        logicalBytes: 2048,
        files: 1,
        mode,
        groupId: null,
        appBundleId: null,
        entryId: mode === "purge" ? "e1" : null,
      },
    ],
    totals: { items: 1, allocatedBytes: 2048, logicalBytes: 2048, files: 1 },
  };
}

describe("FilePlanDialog", () => {
  beforeEach(() => {
    useCleanupR3.setState({
      filePlan: null,
      filePlanOpen: false,
      filePlanBusy: false,
      filePlanError: null,
      filePlanExecuting: false,
      filePlanResult: null,
      filePlanPollFailures: 0,
      filePlanCancelRequested: false,
    });
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("shows quarantine plan honestly (not freed yet) and executes on confirm", async () => {
    const exec = vi
      .spyOn(cleanupR3Api, "filePlanExecute")
      .mockResolvedValue(true);
    vi.spyOn(cleanupR3Api, "filePlanResult").mockResolvedValue({
      planId: "plan-1",
      source: "smart",
      title: "智能清理",
      status: "completed",
      startedAtMs: 1,
      finishedAtMs: 2,
      outcomes: [
        {
          seq: 0,
          itemId: "i1",
          title: "demo.bin",
          path: "/tmp/demo.bin",
          action: "quarantine",
          status: "completed",
          freedBytes: 0,
          quarantinedBytes: 2048,
          filesDeleted: 1,
          reasonCode: "QUARANTINED",
          reason: "已移入隔离区",
          entryId: "e1",
          groupId: null,
        },
      ],
      totals: {
        items: 1,
        completed: 1,
        partiallyCompleted: 0,
        skipped: 0,
        blocked: 0,
        failed: 0,
        cancelled: 0,
        freedBytes: 0,
        quarantinedBytes: 2048,
        skippedBytes: 0,
        failedBytes: 0,
        filesDeleted: 1,
      },
      observedVolumeDeltaBytes: 0,
      historyError: null,
      errorMessage: null,
    });
    useCleanupR3.setState({ filePlan: plan("quarantine"), filePlanOpen: true });
    render(
      <I18nProvider>
        <FilePlanDialog />
      </I18nProvider>
    );
    expect(
      screen.getAllByText(/智能清理|Smart cleanup/).length
    ).toBeGreaterThan(0);
    expect(
      screen.getAllByText(/尚未释放空间|Not freed yet/).length
    ).toBeGreaterThan(0);
    const confirm = screen.getByRole("button", {
      name: /确认移入隔离区|Move to quarantine/,
    });
    expect(confirm).not.toBeDisabled();
    fireEvent.click(confirm);
    await waitFor(() => expect(exec).toHaveBeenCalledWith("plan-1", "tok"));
    await waitFor(() => {
      expect(useCleanupR3.getState().filePlanResult?.status).toBe("completed");
    });
  });

  it("requires explicit acknowledgement before permanent purge", async () => {
    useCleanupR3.setState({ filePlan: plan("purge"), filePlanOpen: true });
    render(
      <I18nProvider>
        <FilePlanDialog />
      </I18nProvider>
    );
    const btn = screen.getByRole("button", {
      name: /确认永久删除|Permanently delete/,
    });
    expect(btn).toBeDisabled();
    const box = screen.getByRole("checkbox");
    fireEvent.click(box);
    await waitFor(() => expect(btn).not.toBeDisabled());
  });
});
