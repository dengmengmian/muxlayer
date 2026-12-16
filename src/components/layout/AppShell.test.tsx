import { act, fireEvent, screen } from "@testing-library/react";
import { Route, Routes } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithProviders } from "@/components/test-utils";
import { __resetGlobalStoresForTest } from "@/store/global";
import { AppShell } from "./AppShell";

vi.mock("@/lib/bindings", () => {
  const event = { listen: vi.fn().mockResolvedValue(() => {}) };
  return {
    events: {
      gatewayActivityChanged: event,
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
      await screen.findByRole("button", { name: /Gateway running/ })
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
});
