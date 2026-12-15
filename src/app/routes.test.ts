import { describe, expect, it } from "vitest";
import { LEGACY_ROUTES, legacyTarget, settingsTabTarget } from "./routes";

describe("legacy routes", () => {
  it("keeps the query of an old deep link", () => {
    expect(legacyTarget(LEGACY_ROUTES["/logs"], "?source=gateway")).toBe(
      "/requests?source=gateway"
    );
    expect(legacyTarget(LEGACY_ROUTES["/tools"], "")).toBe("/?clients=1");
    expect(legacyTarget(LEGACY_ROUTES["/tools"], "?x=2")).toBe(
      "/?clients=1&x=2"
    );
  });

  it("covers every page address the previous version had", () => {
    const stillServed = ["/", "/providers", "/sessions", "/settings"];
    const previous = [
      ...stillServed,
      "/quick-setup",
      "/tools",
      "/routes",
      "/gateway",
      "/logs",
      "/diagnostics",
      "/instructions",
      "/mcp",
      "/agent-gateway",
      "/skills",
      "/pet-chat",
    ];
    const missing = previous.filter(
      (path) => !stillServed.includes(path) && !LEGACY_ROUTES[path]
    );
    expect(missing).toEqual([]);
  });

  it("maps old settings tabs", () => {
    expect(settingsTabTarget("pet")).toBe("/settings/pet");
    expect(settingsTabTarget(null)).toBe("/settings/general");
    expect(settingsTabTarget("nope")).toBe("/settings/general");
  });
});
