import { events } from "@/lib/bindings";
import { getLineOverview } from "@/lib/api";
import { act, fireEvent, screen } from "@testing-library/react";
import { Route, Routes } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithProviders } from "@/components/test-utils";
import { __resetGlobalStoresForTest } from "@/store/global";
import { networkApi } from "@/lib/networkApi";
import { takeoverView } from "@/pages/network/testFixtures";
import { AppShell } from "./AppShell";

vi.mock("@/lib/networkApi", () => ({
  networkApi: {
    takeoverView: vi.fn(),
    applyTakeoverMode: vi.fn(),
    openExtensionSettings: vi.fn(),
  },
}));

vi.mock("@/lib/bindings", () => {
  const event = { listen: vi.fn().mockResolvedValue(() => {}) };
  return {
    events: {
      gatewayActivityChanged: { listen: vi.fn().mockResolvedValue(() => {}) },
      petGatewayStateChanged: event,
      quitRequested: event,
    },
    commands: {},
  };
});

vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  sessionList: vi.fn().mockResolvedValue({ attention_total: 3 }),
  listProviders: vi.fn().mockResolvedValue([]),
  setUnsavedChanges: vi.fn().mockResolvedValue(null),
  getGatewaySettings: vi.fn().mockResolvedValue({ port: 8080 }),
  getLineOverview: vi
    .fn()
    .mockResolvedValue({ lines: [], budget: "normal", unassigned_active: [] }),
  getGatewayStatus: vi
    .fn()
    .mockResolvedValue({ running: true, host: "127.0.0.1", port: 8080 }),
}));

function Boom(): never {
  throw new Error("page crashed");
}

async function renderShell(route: string) {
  await act(async () => {
    renderWithProviders(
      <Routes>
        <Route element={<AppShell />}>
          <Route path="/" element={<div>Hello World</div>} />
          <Route path="/boom" element={<Boom />} />
        </Route>
      </Routes>,
      { route }
    );
  });
}

describe("AppShell", () => {
  beforeEach(() => {
    localStorage.clear();
    __resetGlobalStoresForTest();
  });

  it("shows the page, the navigation and the live gateway state", async () => {
    await renderShell("/");
    expect(screen.getByText("Hello World")).toBeInTheDocument();
    expect(
      screen.getByRole("link", { name: "Model paths" })
    ).toBeInTheDocument();
    expect(
      await screen.findByRole("button", { name: /Model gateway running/ })
    ).toBeInTheDocument();
  });

  it("shows how many sessions wait for the user on every page", async () => {
    await renderShell("/");
    expect(
      await screen.findByLabelText("3 sessions waiting for you")
    ).toBeInTheDocument();
  });

  it("opens and closes search with the shortcut", async () => {
    await renderShell("/");
    expect(screen.queryByRole("combobox")).toBeNull();
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    expect(await screen.findByRole("combobox")).toHaveFocus();
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    expect(screen.queryByRole("combobox")).toBeNull();
  });

  it("keeps the navigation usable when a page crashes", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    await renderShell("/boom");
    expect(screen.getByText("page crashed")).toBeInTheDocument();
    expect(
      screen.getByRole("link", { name: "Model paths" })
    ).toBeInTheDocument();
  });
  it("合并短时间内的网关事件，保留首次和最终状态", async () => {
    vi.useFakeTimers();
    try {
      await renderShell("/");
      vi.mocked(getLineOverview).mockClear();
      const { calls } = vi.mocked(events.gatewayActivityChanged.listen).mock;
      const emit = calls[calls.length - 1][0] as () => void;
      for (let i = 0; i < 12; i++) await act(async () => emit());
      expect(getLineOverview).toHaveBeenCalledTimes(1);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(300);
      });
      expect(getLineOverview).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("Smart proxy launch guide", () => {
  beforeEach(() => {
    localStorage.clear();
    localStorage.setItem("agentgate_locale", "zh");
    vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    return () => {
      vi.unstubAllGlobals();
      vi.restoreAllMocks();
    };
  });
  it.each([
    ["not_installed", "安装系统扩展"],
    ["outdated", "更新系统扩展"],
    ["needs_approval", "前往授权"],
  ])("offers %s on desktop launch and remembers skip", async (state, label) => {
    vi.mocked(networkApi.takeoverView).mockResolvedValue(
      takeoverView({
        configured_mode: "transparent",
        proxy_service: { auto_connect: true },
        modes: {
          transparent: { state, available: state !== "needs_approval" },
        },
      })
    );
    const first = renderWithProviders(<AppShell />);
    expect(await screen.findByRole("button", { name: label })).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "暂时跳过" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    first.unmount();
    await renderShell("/");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(networkApi.applyTakeoverMode).not.toHaveBeenCalled();
  });
  it.each([
    ["ready", true],
    ["unsupported_build", true],
    ["permission_missing", true],
    ["not_installed", false],
  ])(
    "leaves %s alone with launch preference %s",
    async (state, auto_connect) => {
      vi.mocked(networkApi.takeoverView).mockResolvedValue(
        takeoverView({
          configured_mode: "transparent",
          proxy_service: { auto_connect },
          modes: { transparent: { state } },
        })
      );
      await renderShell("/");
      expect(screen.queryByRole("dialog")).toBeNull();
      expect(networkApi.applyTakeoverMode).not.toHaveBeenCalled();
    }
  );
});
