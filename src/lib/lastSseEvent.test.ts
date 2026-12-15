import { describe, expect, it } from "vitest";
import { extractLastSseEvent } from "./lastSseEvent";

describe("extractLastSseEvent", () => {
  it("reads last event name and data type", () => {
    const sse = [
      "event: response.created",
      'data: {"type":"response.created"}',
      "",
      "event: response.failed",
      'data: {"type":"response.failed","error":{"message":"quota"}}',
      "",
    ].join("\n");
    const r = extractLastSseEvent(sse);
    expect(r.eventType).toBe("response.failed");
    expect(r.dataHint).toContain("quota");
  });

  it("handles chat completions delta without event: line", () => {
    const sse = [
      'data: {"choices":[{"delta":{"content":"hi"}}]}',
      "",
      "data: [DONE]",
      "",
    ].join("\n");
    const r = extractLastSseEvent(sse);
    expect(r.eventType).toBe("[DONE]");
  });
});
