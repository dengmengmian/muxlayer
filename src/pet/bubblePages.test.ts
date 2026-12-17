import { describe, expect, it } from "vitest";
import { splitPages } from "./bubblePages";

describe("splitPages", () => {
  it("keeps paragraphs and sentences together when possible", () => {
    const pages = splitPages(
      "先读这句。\n再读一句。然后继续。",
      (part) => part.length <= 8
    );
    expect(pages).toEqual(["先读这句。\n", "再读一句。", "然后继续。"]);
  });

  it("preserves every character including emoji, spaces and long URLs", () => {
    const text = "👍🏽👩🏿‍💻👍🏽👩🏿‍💻  https://example.com/" + "x".repeat(240);
    const pages = splitPages(text, (part) => part.length <= 11);
    expect(pages[0]).toBe("👍🏽👩🏿‍💻");
    expect(pages.join("")).toBe(text);
    expect(pages.every((page) => page.length > 0 && page.length <= 11)).toBe(
      true
    );
  });

  it("doesn't remeasure the entire remaining message on every page", () => {
    const text = "文".repeat(3000);
    let measured = 0;
    const pages = splitPages(text, (part) => {
      measured += part.length;
      return part.length <= 40;
    });
    expect(pages.join("")).toBe(text);
    expect(measured).toBeLessThan(text.length * 20);
  });
});
