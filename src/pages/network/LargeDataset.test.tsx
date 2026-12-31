import { fireEvent, screen } from "@testing-library/react";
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
  it("pages the rule editor and edits the absolute index", () => {
    localStorage.setItem("agentgate_locale", "zh");
    const rules: Rule[] = Array.from({ length: 150 }, (_, index) => ({
      id: `rule_${index}`,
      kind: "domain",
      value: `host${index}.example.com`,
      target: { kind: "direct" },
      enabled: true,
    }));
    const change = vi.fn();
    renderWithProviders(
      <RuleEditor
        rules={rules}
        onChange={change}
        nodes={[]}
        groups={[]}
        ruleSets={[]}
      />
    );
    expect(screen.getAllByLabelText("匹配值")).toHaveLength(50);
    fireEvent.click(screen.getByRole("button", { name: "2" }));
    const first = screen.getAllByLabelText("匹配值")[0];
    expect(first).toHaveValue("host50.example.com");
    fireEvent.change(first, { target: { value: "changed.example.com" } });
    expect(change.mock.calls[0][0][50].value).toBe("changed.example.com");
    expect(change.mock.calls[0][0][0].value).toBe("host0.example.com");
  });

  it("pages newest connections first without accumulating earlier pages", async () => {
    localStorage.setItem("agentgate_locale", "zh");
    const base = (await import("./testFixtures")).connectionsView();
    const connections = Array.from({ length: 250 }, (_, index) => ({
      ...base.gateway.connections[0],
      id: index + 1,
      started_at_ms: index + 1,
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
      await screen.findByText("conn249.example.com:443")
    ).toBeInTheDocument();
    expect(screen.queryByText("conn199.example.com:443")).toBeNull();
    expect(screen.queryByText(/显示更多/)).toBeNull();
    expect(screen.getByRole("button", { name: "上一页" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "3" }));
    expect(screen.getByRole("button", { name: "3" })).toHaveAttribute(
      "aria-current",
      "page"
    );
    expect(screen.getByText("conn149.example.com:443")).toBeInTheDocument();
    expect(screen.queryByText("conn249.example.com:443")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "下一页" }));
    expect(screen.getByText("conn99.example.com:443")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "5" }));
    expect(screen.getByRole("button", { name: "下一页" })).toBeDisabled();
    expect(screen.getByText("conn0.example.com:443")).toBeInTheDocument();
    fireEvent.change(screen.getByRole("textbox"), {
      target: { value: "conn2" },
    });
    expect(screen.getByText("conn249.example.com:443")).toBeInTheDocument();
  });

  it("interleaves grouped failures and observed sockets with gateway connections by time", async () => {
    localStorage.setItem("agentgate_locale", "zh");
    const view = (await import("./testFixtures")).connectionsView();
    view.gateway.connections[0].started_at_ms = 10;
    view.system.connections[0].started_at_ms = 20;
    view.gateway.failures = [5, 30].map((at_ms) => ({
      id: at_ms,
      at_ms,
      protocol: "https",
      target_host: "down.example.com",
      target_port: 443,
      ingress: "mixed",
      category: "io_error",
      message: "error",
    }));
    vi.spyOn(networkApi, "connectionsView").mockResolvedValue(view);
    renderPage(<Connections history={new Map()} />, {
      path: "/network/connections",
      route: "/network/connections",
    });
    const failure = await screen.findByText("down.example.com:443");
    const observed = screen.getByText("93.184.216.34:443");
    const gateway = screen.getByText("api.example.com:443");
    expect(
      failure.compareDocumentPosition(observed) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(
      observed.compareDocumentPosition(gateway) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(screen.getByText("2 次")).toBeInTheDocument();
  });
});
