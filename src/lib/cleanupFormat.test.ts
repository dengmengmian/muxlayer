import { describe, expect, it } from "vitest";
import {
  formatBytes,
  historyDisplayStatus,
  historyItemBreakdown,
  historyStatusKey,
  historyStatusTone,
  localizeBackendText,
  outcomeLabelKey,
  rowStatusLabelKey,
} from "./cleanupFormat";

describe("cleanup formatting", () => {
  it("formats bytes with binary units and honest zero", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1024)).toBe("1.00 KB");
    expect(formatBytes(5 * 1024 ** 3)).toBe("5.00 GB");
    expect(formatBytes(-5)).toBe("0 B");
  });

  it("normalizes DB status strings to translation keys", () => {
    expect(historyStatusKey("Completed")).toBe("cleanup.status.completed");
    expect(historyStatusKey("PartiallyCompleted")).toBe(
      "cleanup.status.partially_completed"
    );
    expect(historyStatusKey("RecoveryRequired")).toBe(
      "cleanup.status.recovery_required"
    );
    expect(historyStatusKey("skipped")).toBe("cleanup.status.failed");
    expect(historyStatusTone("Completed")).toBe("live");
    expect(historyStatusTone("Failed")).toBe("bad");
  });

  it("normalizes backend outcome status casing", () => {
    expect(outcomeLabelKey("Interrupted")).toBe("cleanup.outcome.interrupted");
    expect(outcomeLabelKey("partially_completed")).toBe(
      "cleanup.outcome.partially_completed"
    );
  });

  it("shows skipped-only history as skipped instead of partially completed", () => {
    expect(historyDisplayStatus("PartiallyCompleted", 0, 2).key).toBe(
      "cleanup.status.skipped"
    );
    expect(historyDisplayStatus("PartiallyCompleted", 0, 1, 1).key).toBe(
      "cleanup.status.partially_completed"
    );
    expect(historyDisplayStatus("PartiallyCompleted", 1, 1).key).toBe(
      "cleanup.status.partially_completed"
    );
  });

  it("localizes known backend reasons for English only", () => {
    expect(localizeBackendText("未提交修改 1 处", "en")).toBe(
      "1 uncommitted change"
    );
    expect(localizeBackendText("未提交修改 2 处", "en")).toBe(
      "2 uncommitted changes"
    );
    expect(localizeBackendText("含受保护本地文件（1）：.env", "en")).toBe(
      "1 protected local file: .env"
    );
    expect(localizeBackendText("未提交修改 1 处", "zh")).toBe(
      "未提交修改 1 处"
    );
    expect(localizeBackendText("命中保护规则：用户保护目录", "en")).toBe(
      "Matches protection rule: user-protected directory"
    );
    expect(localizeBackendText("unknown text", "en")).toBe("unknown text");
  });

  it("separates partial and cancelled history items from completed and skipped", () => {
    expect(
      historyItemBreakdown(
        { itemsCompleted: 2, itemsSkipped: 1, itemsFailed: 0 },
        [
          { status: "completed" },
          { status: "partially_completed" },
          { status: "cancelled" },
        ]
      )
    ).toEqual({
      completed: 1,
      partial: 1,
      cancelled: 1,
      skipped: 0,
      failed: 0,
      interrupted: 0,
    });
    expect(
      historyItemBreakdown(
        { itemsCompleted: 0, itemsSkipped: 2, itemsFailed: 0 },
        [{ status: "skipped" }, { status: "blocked" }]
      )
    ).toEqual({
      completed: 0,
      partial: 0,
      cancelled: 0,
      skipped: 2,
      failed: 0,
      interrupted: 0,
    });
    expect(
      historyItemBreakdown(
        { itemsCompleted: 1, itemsSkipped: 0, itemsFailed: 1 },
        [{ status: "completed" }, { status: "interrupted" }]
      )
    ).toEqual({
      completed: 1,
      partial: 0,
      cancelled: 0,
      skipped: 0,
      failed: 0,
      interrupted: 1,
    });
  });

  it("maps rust row statuses to translation keys", () => {
    expect(rowStatusLabelKey("cleanable")).toBe(
      "cleanup.rust.status.cleanable"
    );
    expect(rowStatusLabelKey("weird")).toBe("cleanup.rust.status.unknown");
  });
});
