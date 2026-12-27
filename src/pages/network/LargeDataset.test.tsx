import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { renderPage, renderWithProviders } from "@/components/test-utils";
import { networkApi } from "@/lib/networkApi";
import type { Rule, UnifiedConnectionsView } from "@/types/network";
import { Connections } from "./Connections";
import { RuleEditor } from "./shared";

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.removeItem("agentgate_locale");
});

describe("large dataset bounded rendering", () => {
  it("renders rule editor in bounded windows and expands on demand", () => {
    localStorage.setItem("agentgate_locale", "zh");
    const rules: Rule[] = Array.from({ length: 150 }, (_, index) => ({
      id: `rule_${index}`,
      kind: "domain",
      value: `host${index}.example.com`,
      target: { kind: "direct" },
      enabled: true,
    }));
    renderWithProviders(
      <RuleEditor
        rules={rules}
        onChange={() => undefined}
        nodes={[]}
        groups={[]}
        ruleSets={[]}
      />
    );
    expect(screen.getAllByLabelText("匹配值")).toHaveLength(100);
    fireEvent.click(
      screen.getByRole("button", { name: "显示更多（100/150）" })
    );
    expect(screen.getAllByLabelText("匹配值")).toHaveLength(150);
  });

  it("windows connection rows and exposes the remaining rows", async () => {
    localStorage.setItem("agentgate_locale", "zh");
    const base = (await import("./testFixtures")).connectionsView();
    const connections = Array.from({ length: 250 }, (_, index) => ({
      ...base.gateway.connections[0],
      id: index + 1,
      target_host: `conn${index}.example.com`,
      target_port: 443,
      domain: null,
      app_name: `App ${index}`,
    }));
    const view: UnifiedConnectionsView = {
      ...base,
      gateway: { ...base.gateway, connections, failures: [] },
      system: { ...base.system, connections: [] },
    };
    vi.spyOn(networkApi, "connectionsView").mockResolvedValue(view);
    renderPage(<Connections history={new Map()} />, {
      path: "/network/connections",
      route: "/network/connections",
    });
    expect(
      await screen.findByText("conn0.example.com:443")
    ).toBeInTheDocument();
    expect(screen.queryByText("conn249.example.com:443")).toBeNull();
    fireEvent.click(
      screen.getByRole("button", { name: "显示更多（200/250）" })
    );
    await waitFor(() =>
      expect(screen.getByText("conn249.example.com:443")).toBeInTheDocument()
    );
  });
});
