import { act, fireEvent, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithProviders } from "@/components/test-utils";
import { ToastContainer } from "@/components/common/Toast";
import * as api from "@/lib/api";
import type { GatewayStatus } from "@/types/gateway";
import { useGatewayStatus, __resetGlobalStoresForTest } from "@/store/global";
import { useGatewayControl } from "@/store/gatewayControl";
import { useLines } from "@/store/lines";
import { useSessionAttention } from "@/store/sessionAttention";
import { useSidebar } from "@/store/sidebar";
import { useClients } from "@/store/clients";
import { Sidebar } from "./Sidebar";
import { TopBar } from "./TopBar";

vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  getGatewayStatus: vi.fn(),
  getGatewayManagerStatus: vi.fn(),
  startGateway: vi.fn(),
  stopGateway: vi.fn(),
}));

const status = (running: boolean) =>
  ({ running, host: "127.0.0.1", port: 9090 }) as GatewayStatus;

describe("Sidebar", () => {
  beforeEach(() => {
    localStorage.clear();
    useSidebar.setState({ choice: null });
    vi.clearAllMocks();
    __resetGlobalStoresForTest();
    useGatewayControl.setState({ pending: null, startError: null });
    useLines.setState({ value: null, error: null });
    useSessionAttention.setState({ total: null });
    vi.mocked(api.getGatewayManagerStatus).mockResolvedValue({
      model: status(false),
      model_start_error: null,
    } as never);
  });

  it("keeps eight primary destinations and direct access to tools and settings", () => {
    renderWithProviders(<Sidebar />);
    expect(
      screen.getAllByRole("link").map((link) => link.getAttribute("href"))
    ).toEqual([
      "/",
      "/providers",
      "/requests",
      "/sessions",
      "/agents",
      "/extensions",
      "/network/proxy",
      "/cleanup",
      "/clients",
      "/settings",
    ]);
  });

  it("returns to the last network section without replaying its search", () => {
    renderWithProviders(<Sidebar />, { route: "/network/processes?pid=4321" });
    fireEvent.click(screen.getByRole("link", { name: "Providers" }));
    expect(screen.getByRole("link", { name: "Network" })).toHaveAttribute(
      "href",
      "/network/processes"
    );
  });

  it("links to usage and agent service from their workspaces", () => {
    const { unmount } = renderWithProviders(
      <TopBar onOpenSearch={() => {}} />,
      { route: "/requests" }
    );
    expect(screen.getByRole("link", { name: "Usage & cost" })).toHaveAttribute(
      "href",
      "/usage"
    );
    unmount();
    renderWithProviders(<TopBar onOpenSearch={() => {}} />, {
      route: "/agents",
    });
    expect(screen.getByRole("link", { name: "Agent service" })).toHaveAttribute(
      "href",
      "/service"
    );
  });

  it("collapses, keeps names for screen readers, and remembers the choice", () => {
    const { unmount } = renderWithProviders(
      <>
        <Sidebar />
        <TopBar onOpenSearch={() => {}} />
      </>
    );
    fireEvent.click(screen.getByRole("button", { name: "Collapse sidebar" }));
    expect(screen.queryByText("Providers")).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Providers" })).toBeInTheDocument();
    // 收起后，展开入口在顶栏，和原型一致。
    fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }));
    expect(
      screen.getByRole("button", { name: "Collapse sidebar" })
    ).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Collapse sidebar" }));
    unmount();
    renderWithProviders(
      <>
        <Sidebar />
        <TopBar onOpenSearch={() => {}} />
      </>
    );
    expect(
      screen.getByRole("button", { name: "Expand sidebar" })
    ).toBeInTheDocument();
  });

  it("shows waiting sessions only when there are some", () => {
    useSessionAttention.setState({ total: 2 });
    const { unmount } = renderWithProviders(<Sidebar />);
    expect(screen.getByLabelText("2 sessions waiting for you")).toBeVisible();
    unmount();
    useSessionAttention.setState({ total: 0 });
    renderWithProviders(<Sidebar />);
    expect(screen.queryByLabelText(/waiting for you/)).toBeNull();
  });

  it("says which port is taken when the gateway cannot start", async () => {
    useGatewayStatus.setState({ value: status(false) });
    vi.mocked(api.getGatewayStatus).mockResolvedValue(status(false));
    vi.mocked(api.startGateway).mockRejectedValue({
      code: "GATEWAY_PORT_IN_USE",
      message: "in use",
    });
    renderWithProviders(
      <>
        <Sidebar />
        <ToastContainer />
      </>
    );
    fireEvent.click(
      screen.getByRole("button", { name: /Model gateway stopped/ })
    );
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Start" }));
    });
    expect(
      await screen.findByRole("button", {
        name: "Model gateway did not start Port 9090 is in use",
      })
    ).toBeInTheDocument();
  });

  it("asks before stopping and warns about requests in progress", async () => {
    useGatewayStatus.setState({ value: status(true) });
    useLines.setState({
      value: {
        lines: [],
        budget: "normal",
        unassigned_active: [{} as never, {} as never],
      },
    });
    vi.mocked(api.stopGateway).mockResolvedValue(status(false));
    renderWithProviders(<Sidebar />);
    fireEvent.click(
      screen.getByRole("button", { name: /Model gateway running/ })
    );
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(api.stopGateway).not.toHaveBeenCalled();
    expect(screen.getByText(/2 requests are in progress/)).toBeVisible();
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    });
    expect(api.stopGateway).toHaveBeenCalledTimes(1);
    expect(
      screen.getByRole("button", { name: /Model gateway stopped/ })
    ).toBeInTheDocument();
  });

  it("only lists tools that are activated", () => {
    useClients.setState({
      value: [
        {
          entry: { id: "claude_code", display_name: "Claude Code" },
          status: { state: "connected" },
        },
        {
          entry: { id: "grok_build", display_name: "Grok Build" },
          status: { state: "stale_token" },
        },
        {
          entry: { id: "atomcode", display_name: "AtomCode" },
          status: { state: "not_connected" },
        },
        {
          entry: { id: "codeleveler", display_name: "CodeLeveler" },
          status: { state: "not_installed" },
        },
      ] as never,
    });
    renderWithProviders(<Sidebar />);
    expect(screen.getByRole("link", { name: "Claude Code" })).toHaveAttribute(
      "href",
      "/?client=claude_code"
    );
    expect(
      screen.getByRole("link", { name: "Grok Build" })
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("link", { name: "AtomCode" })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("link", { name: "CodeLeveler" })
    ).not.toBeInTheDocument();
    useClients.setState({ value: null });
  });

  it("opens any registered tool from the sidebar", () => {
    useClients.setState({
      value: [
        {
          entry: { id: "future", display_name: "Future CLI" },
          status: { state: "connected" },
        } as never,
      ],
    });
    renderWithProviders(<Sidebar />);
    expect(screen.getByRole("link", { name: "Future CLI" })).toHaveAttribute(
      "href",
      "/?client=future"
    );
    useClients.setState({ value: null });
  });
});
