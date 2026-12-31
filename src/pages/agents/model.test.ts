import { describe, expect, it } from "vitest";
import { agents } from "@/lib/i18n/messages/agents";
import { taskErrorKey, taskStatus } from "./model";

describe("agent task state presentation", () => {
  it("shows cancelled tasks as cancelled without adapter error wording", () => {
    const task = { state: "cancelled" as const, cancel_requested: true, error: null };
    expect(taskStatus(task)).toEqual({
      tone: "neutral",
      key: "agents.task.cancelled",
    });
    expect(agents["agents.task.cancelled"]).toBeTruthy();
  });

  it("maps task_cancelled to its own message key", () => {
    expect(taskErrorKey({ code: "task_cancelled", message: "cancelled", timed_out: false })).toBe(
      "agents.task_err.task_cancelled"
    );
    expect(agents["agents.task_err.task_cancelled"]).toBeTruthy();
    expect(taskErrorKey({ code: "adapter", message: "boom", timed_out: false })).toBe(
      "agents.task_err.adapter"
    );
  });

  it("has labels for every change status", () => {
    for (const key of [
      "agents.changes.status.added",
      "agents.changes.status.modified",
      "agents.changes.status.deleted",
      "agents.changes.status.renamed",
      "agents.changes.status.moved",
      "agents.changes.status.untracked",
      "agents.changes.status.unavailable",
    ] as const) {
      expect(agents[key]).toBeTruthy();
    }
    expect(agents["agents.changes.binary"]).toBeTruthy();
  });
});
