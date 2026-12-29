import { describe, it, expect, beforeAll } from "vitest";
import { render, fireEvent } from "@testing-library/react";
import { I18nProvider } from "@/lib/i18n";
import { Treemap } from "./Treemap";
import type { DiskChildView, DiskNodeView } from "@/types/cleanupR3";

beforeAll(() => {
  // jsdom lacks ResizeObserver; provide a no-op implementation.
  (globalThis as unknown as { ResizeObserver?: unknown }).ResizeObserver =
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
});

function child(id: number, name: string, bytes: number): DiskChildView {
  return {
    id,
    name,
    path: `/root/${name}`,
    kind: "dir",
    allocatedBytes: bytes,
    logicalBytes: bytes,
    fileCount: 1,
    dirCount: 0,
    share: bytes / 1200,
    package: false,
    mountPoint: false,
    inaccessibleCount: 0,
  };
}

const node: DiskNodeView = {
  id: 0,
  path: "/root",
  name: "root",
  parent: null,
  depth: 0,
  allocatedBytes: 1200,
  logicalBytes: 1200,
  hardlinkedBytes: 0,
  fileCount: 4,
  dirCount: 3,
  symlinkCount: 0,
  inaccessibleCount: 0,
  package: false,
  mountPoint: false,
  childCount: 3,
  categories: [],
  crumbs: [{ id: 0, name: "root", path: "/root" }],
  isRoot: true,
};

describe("Treemap", () => {
  it("maps rectangle areas proportionally to allocated bytes and includes direct-file remainder", () => {
    const children = [
      child(1, "alpha", 600),
      child(2, "beta", 300),
      child(3, "gamma", 100),
    ];
    const { container } = render(
      <I18nProvider>
        <Treemap
          node={node}
          children={children}
          selectedPath={null}
          onSelect={() => {}}
          onOpen={() => {}}
          onBack={() => {}}
        />
      </I18nProvider>
    );
    const groups = Array.from(container.querySelectorAll("svg g"));
    // 3 dirs + aggregated "other" (200 bytes of direct files)
    expect(groups).toHaveLength(4);
    const areas = groups.map((g) => {
      const rect = g.querySelector("rect")!;
      return (
        Number(rect.getAttribute("width")) * Number(rect.getAttribute("height"))
      );
    });
    const total = areas.reduce((s, a) => s + a, 0);
    expect(total).toBeGreaterThan(0);
    // Ratios follow bytes: 600 : 300 : 100 : 200
    const expected = [0.5, 0.25, 100 / 1200, 200 / 1200];
    const got = [...areas].sort((a, b) => b - a).map((a) => a / total);
    const sortedExpected = [...expected].sort((a, b) => b - a);
    sortedExpected.forEach((e, i) => {
      expect(Math.abs(got[i] - e)).toBeLessThan(0.05);
    });
    // Tooltip details are exposed through <title>.
    const titles = groups.map(
      (g) => g.querySelector("title")?.textContent ?? ""
    );
    expect(titles.some((t) => t.includes("alpha") && t.includes("50.0%"))).toBe(
      true
    );
  });

  it("supports click-to-select and double-click to open, plus keyboard navigation", () => {
    const children = [child(1, "alpha", 600), child(2, "beta", 600)];
    let opened: string | null = null;
    let selected: string | null = null;
    let backed = 0;
    const { container } = render(
      <I18nProvider>
        <Treemap
          node={{ ...node, allocatedBytes: 1200 }}
          children={children}
          selectedPath={null}
          onSelect={(p) => {
            selected = p;
          }}
          onOpen={(c) => {
            opened = c.path;
          }}
          onBack={() => {
            backed += 1;
          }}
        />
      </I18nProvider>
    );
    const group = container.querySelector("svg g")!;
    fireEvent.click(group);
    expect(selected).toBe("/root/alpha");
    fireEvent.doubleClick(group);
    expect(opened).toBe("/root/alpha");

    const wrap = container.querySelector('[role="group"]')!;
    fireEvent.keyDown(wrap, { key: "ArrowRight" });
    fireEvent.keyDown(wrap, { key: "Enter" });
    expect(opened).not.toBeNull();
    fireEvent.keyDown(wrap, { key: "Backspace" });
    expect(backed).toBe(1);
  });

  it("shows an empty state for zero-size nodes", () => {
    const { container, getByText } = render(
      <I18nProvider>
        <Treemap
          node={{ ...node, allocatedBytes: 0, childCount: 0 }}
          children={[]}
          selectedPath={null}
          onSelect={() => {}}
          onOpen={() => {}}
          onBack={() => {}}
        />
      </I18nProvider>
    );
    expect(container.querySelector("svg")).toBeNull();
    expect(getByText(/没有可显示的矩形|No rectangles/)).toBeTruthy();
  });
});
