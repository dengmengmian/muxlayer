import { act, render, screen } from "@testing-library/react";
import {
  Outlet,
  RouterProvider,
  createMemoryRouter,
  useLocation,
} from "react-router-dom";
import { describe, expect, it, vi } from "vitest";
import { appRoutes } from "./App";
import { LEGACY_ROUTES } from "./routes";

const listeners: Record<string, () => void> = {};

vi.mock("@/lib/bindings", () => ({
  events: Object.fromEntries(
    ["petOpenSettings", "petOpenGateway", "petOpenLogs"].map((key) => [
      key,
      {
        listen: (callback: () => void) => {
          listeners[key] = callback;
          return Promise.resolve(() => {});
        },
      },
    ])
  ),
}));

vi.mock("@/components/layout/AppShell", () => ({
  AppShell: function Shell() {
    const { pathname, search } = useLocation();
    return (
      <>
        <output role="status">{pathname + search}</output>
        <Outlet />
      </>
    );
  },
}));
vi.mock("@/components/common/UpdateChecker", () => ({
  UpdateChecker: () => null,
}));
vi.mock("@/pages/Lines", () => ({ LinesPage: () => null }));
vi.mock("@/pages/Requests", () => ({ Requests: () => null }));
vi.mock("@/pages/Clients", () => ({ ClientsPage: () => null }));
vi.mock("@/pages/Usage", () => ({ UsagePage: () => null }));
vi.mock("@/pages/Gateway", () => ({ GatewayPage: () => null }));
vi.mock("@/pages/Diagnostics", () => ({ DiagnosticsPage: () => null }));
vi.mock("@/pages/AgentGateway", () => ({ AgentGateway: () => null }));
vi.mock("@/pages/Setup", () => ({ SetupPage: () => null }));
vi.mock("@/pages/Extensions", () => ({ Extensions: () => null }));
vi.mock("@/pages/SettingsHome", () => ({ SettingsHome: () => null }));

async function open(path: string) {
  const router = createMemoryRouter(appRoutes, { initialEntries: [path] });
  await act(async () => {
    render(<RouterProvider router={router} />);
  });
}

const address = () => screen.getByRole("status").textContent;

describe("App routes", () => {
  it.each(Object.entries(LEGACY_ROUTES))(
    "redirects %s to %s",
    async (from, to) => {
      await open(from);
      expect(address()).toBe(to);
    }
  );

  it("keeps deep-link parameters and the old settings tabs", async () => {
    await open("/logs?source=gateway");
    expect(address()).toBe("/requests?source=gateway");
  });

  it("maps the old settings tab parameter", async () => {
    await open("/settings?tab=pet");
    expect(address()).toBe("/settings/pet");
  });

  it("sends unknown addresses home", async () => {
    await open("/nope");
    expect(address()).toBe("/");
  });

  it("follows the pet menu", async () => {
    await open("/");
    await act(async () => listeners.petOpenGateway());
    expect(address()).toBe("/gateway");
    await act(async () => listeners.petOpenLogs());
    expect(address()).toBe("/requests?source=gateway");
    await act(async () => listeners.petOpenSettings());
    expect(address()).toBe("/settings/pet");
  });
});
