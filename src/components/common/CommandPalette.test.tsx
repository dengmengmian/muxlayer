import { describe, it, expect, vi, beforeEach } from "vitest";
import { screen, fireEvent, waitFor, within } from "@testing-library/react";
import { CommandPalette } from "./CommandPalette";
import { ToastContainer } from "./Toast";
import { renderWithProviders } from "@/components/test-utils";
import * as api from "@/lib/api";
import { useGatewayStatus, __resetGlobalStoresForTest } from "@/store/global";
import { useLines } from "@/store/lines";
import { useGatewayControl } from "@/store/gatewayControl";
import { GatewayConfirm } from "@/components/layout/GatewayConfirm";
import type { GatewayStatus } from "@/types/gateway";

vi.mock("@/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api")>();
  return {
    ...actual,
    listProviders: vi.fn().mockResolvedValue([]),
    startGateway: vi.fn(),
    stopGateway: vi.fn(),
    restartGateway: vi.fn(),
  };
});

const running = {
  running: true,
  host: "127.0.0.1",
  port: 8080,
} as GatewayStatus;
const withActive = (count: number) =>
  ({
    lines: [],
    budget: "normal",
    unassigned_active: Array.from({ length: count }, () => ({})),
  }) as never;

function renderPalette() {
  return renderWithProviders(
    <>
      <CommandPalette onClose={() => {}} />
      <GatewayConfirm />
      <ToastContainer />
    </>
  );
}

describe("CommandPalette gateway actions", () => {
  beforeEach(() => {
    __resetGlobalStoresForTest();
    vi.clearAllMocks();
    useGatewayControl.setState({ pending: null, confirming: null });
    useLines.setState({ value: withActive(0), error: null });
  });

  it("finds network diagnosis and settings separately from gateway diagnostics", () => {
    renderPalette();
    expect(screen.getByRole("option", { name: /Diagnose/ })).toBeVisible();
    expect(
      screen.getByRole("option", { name: /Network settings/ })
    ).toBeVisible();
  });

  it("shows an error toast when starting the gateway fails", async () => {
    vi.mocked(api.startGateway).mockRejectedValue({
      code: "gateway",
      message: "port 8080 already in use",
    });
    renderPalette();

    fireEvent.click(screen.getByRole("option", { name: /Start/ }));

    expect(
      await screen.findByText("port 8080 already in use")
    ).toBeInTheDocument();
  });

  it("writes the returned status into the gateway status store on success", async () => {
    vi.mocked(api.restartGateway).mockResolvedValue({ ...running, port: 8081 });
    useGatewayStatus.setState({ value: running });
    renderPalette();

    fireEvent.click(screen.getByRole("option", { name: /Restart/ }));

    await waitFor(() =>
      expect(useGatewayStatus.getState().value?.port).toBe(8081)
    );
  });

  it("asks before stopping, like every other stop button", async () => {
    vi.mocked(api.stopGateway).mockResolvedValue({
      ...running,
      running: false,
    });
    useGatewayStatus.setState({ value: running });
    renderPalette();

    fireEvent.click(screen.getByRole("option", { name: /Stop/ }));
    const dialog = screen.getByRole("dialog", { name: "Stop the gateway?" });
    expect(api.stopGateway).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Stop" }));
    await waitFor(() =>
      expect(useGatewayStatus.getState().value?.running).toBe(false)
    );
  });

  it("asks before a restart that would cut requests off", async () => {
    useLines.setState({ value: withActive(2) });
    useGatewayStatus.setState({ value: running });
    renderPalette();

    fireEvent.click(screen.getByRole("option", { name: /Restart/ }));
    expect(
      screen.getByText(/2 requests are in progress and may be interrupted/)
    ).toBeVisible();
    expect(api.restartGateway).not.toHaveBeenCalled();
  });

  it("finds a page by its previous name and opens it with the keyboard", () => {
    const onClose = vi.fn();
    renderWithProviders(<CommandPalette onClose={onClose} />);
    const input = screen.getByRole("combobox");
    fireEvent.change(input, { target: { value: "failover" } });
    expect(screen.getAllByRole("option")[0]).toHaveTextContent("Model paths");
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("closes with Escape", () => {
    const onClose = vi.fn();
    renderWithProviders(<CommandPalette onClose={onClose} />);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
