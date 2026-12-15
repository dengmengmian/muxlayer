import { describe, expect, it } from "vitest";
import { normalizeTheme, readStoredTheme } from "./theme";

describe("normalizeTheme", () => {
  it.each([
    ["dark", "dark"],
    ["slate", "dark"],
    ["forest", "dark"],
    ["violet", "dark"],
    ["light", "light"],
    ["latte", "light"],
    ["linen", "light"],
    ["mist", "light"],
    ["sakura", "light"],
    ["unknown", "light"],
    ["system", "system"],
    [null, "system"],
  ])("maps %s to %s", (stored, expected) => {
    expect(normalizeTheme(stored)).toBe(expected);
  });

  it("keeps an existing choice and does not write one for new users", () => {
    localStorage.clear();
    expect(readStoredTheme()).toBe("system");
    expect(localStorage.getItem("agentgate_theme")).toBeNull();
    localStorage.setItem("agentgate_theme", "light");
    expect(readStoredTheme()).toBe("light");
  });
});
