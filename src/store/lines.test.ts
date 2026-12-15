import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/api";
import type { LineOverview } from "@/lib/bindings";
import { useLines } from "./lines";

vi.mock("@/lib/api", () => ({ getLineOverview: vi.fn() }));

const overview = (budget: LineOverview["budget"]): LineOverview => ({
  lines: [],
  budget,
  unassigned_active: [],
});

describe("useLines", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useLines.setState({ value: null, error: null });
  });

  it("re-reads once when changes arrive during a read, and keeps the newest result", async () => {
    let finishFirst: (value: LineOverview) => void = () => {};
    vi.mocked(api.getLineOverview)
      .mockReturnValueOnce(new Promise((resolve) => (finishFirst = resolve)))
      .mockResolvedValueOnce(overview("blocking"));
    const first = useLines.getState().refresh();
    void useLines.getState().refresh();
    void useLines.getState().refresh();
    finishFirst(overview("normal"));
    await first;
    expect(api.getLineOverview).toHaveBeenCalledTimes(2);
    expect(useLines.getState().value?.budget).toBe("blocking");
  });

  it("keeps the last known state when a read fails", async () => {
    vi.mocked(api.getLineOverview)
      .mockResolvedValueOnce(overview("normal"))
      .mockRejectedValueOnce({ code: "DB", message: "locked" });
    await useLines.getState().refresh();
    await useLines.getState().refresh();
    expect(useLines.getState().value).not.toBeNull();
    expect(useLines.getState().error).toBe("locked");
  });
});
