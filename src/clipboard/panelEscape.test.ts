import { describe, expect, it } from "vitest";
import { escapeActionForPanel } from "./panelEscape";

describe("escapeActionForPanel", () => {
  it("ignores Esc when panel window is not focused", () => {
    expect(
      escapeActionForPanel({
        windowFocused: false,
        previewOpen: false,
        searchFocused: false,
        pickedCount: 0,
        search: "",
      })
    ).toBe("ignore");
  });

  it("closes preview before hiding panel", () => {
    expect(
      escapeActionForPanel({
        windowFocused: true,
        previewOpen: true,
        searchFocused: true,
        pickedCount: 2,
        search: "x",
      })
    ).toBe("close-preview");
  });

  it("clears multi-select before search", () => {
    expect(
      escapeActionForPanel({
        windowFocused: true,
        previewOpen: false,
        searchFocused: false,
        pickedCount: 1,
        search: "q",
      })
    ).toBe("clear-selection");
  });

  it("clears search before hide", () => {
    expect(
      escapeActionForPanel({
        windowFocused: true,
        previewOpen: false,
        searchFocused: false,
        pickedCount: 0,
        search: "q",
      })
    ).toBe("clear-search");
  });

  it("hides panel when nothing else to dismiss", () => {
    expect(
      escapeActionForPanel({
        windowFocused: true,
        previewOpen: false,
        searchFocused: false,
        pickedCount: 0,
        search: "",
      })
    ).toBe("hide-panel");
  });
});
