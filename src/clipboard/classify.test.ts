import { describe, expect, it } from "vitest";

function classifyUrl(text: string) {
  const t = text.trim();
  return t.startsWith("http://") || t.startsWith("https://");
}

describe("clipboard preview helpers", () => {
  it("detects https urls", () => {
    expect(classifyUrl("https://example.com")).toBe(true);
    expect(classifyUrl("plain")).toBe(false);
  });
});
