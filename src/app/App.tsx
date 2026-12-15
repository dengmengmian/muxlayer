import { lazy, useEffect } from "react";
import {
  Navigate,
  Outlet,
  RouterProvider,
  createBrowserRouter,
  useLocation,
  useNavigate,
  useParams,
  type RouteObject,
} from "react-router-dom";
import { ToastContainer } from "@/components/common/Toast";
import { UpdateChecker } from "@/components/common/UpdateChecker";
import { AppShell } from "@/components/layout/AppShell";
import { events } from "@/lib/bindings";
import { I18nProvider } from "@/lib/i18n";
// 首页同步加载；其余页面按路由拆包，重依赖不进主包。
import { LinesPage } from "@/pages/Lines";
import { LEGACY_ROUTES, legacyTarget, settingsTabTarget } from "./routes";

const SetupPage = lazy(() =>
  import("@/pages/Setup").then((m) => ({ default: m.SetupPage }))
);
const Providers = lazy(() =>
  import("@/pages/Providers").then((m) => ({ default: m.Providers }))
);
const Requests = lazy(() =>
  import("@/pages/Requests").then((m) => ({ default: m.Requests }))
);
const Sessions = lazy(() =>
  import("@/pages/Sessions").then((m) => ({ default: m.Sessions }))
);
const AgentGateway = lazy(() =>
  import("@/pages/AgentGateway").then((m) => ({ default: m.AgentGateway }))
);
const Extensions = lazy(() =>
  import("@/pages/Extensions").then((m) => ({ default: m.Extensions }))
);
const SettingsHome = lazy(() =>
  import("@/pages/SettingsHome").then((m) => ({ default: m.SettingsHome }))
);

/// 桌宠右键菜单发来的跳转。
function PetNavigation() {
  const navigate = useNavigate();
  useEffect(() => {
    const listeners = [
      events.petOpenSettings.listen(() => navigate("/settings/pet")),
      events.petOpenGateway.listen(() => navigate("/settings/gateway")),
      events.petOpenLogs.listen(() => navigate("/requests?source=gateway")),
    ];
    return () => {
      listeners.forEach((listener) => void listener.then((stop) => stop()));
    };
  }, [navigate]);
  return null;
}

function LegacyRedirect({ to }: { to: string }) {
  const { search } = useLocation();
  return <Navigate replace to={legacyTarget(to, search)} />;
}

function ProviderRedirect() {
  const { id = "" } = useParams();
  return <Navigate replace to={`/providers?id=${encodeURIComponent(id)}`} />;
}

function SettingsIndex() {
  const tab = new URLSearchParams(useLocation().search).get("tab");
  return <Navigate replace to={settingsTabTarget(tab)} />;
}

function Root() {
  return (
    <>
      <PetNavigation />
      <Outlet />
      <ToastContainer />
      <UpdateChecker />
    </>
  );
}

export const appRoutes: RouteObject[] = [
  {
    element: <Root />,
    children: [
      {
        element: <AppShell />,
        children: [
          { path: "/", element: <LinesPage /> },
          { path: "/setup", element: <SetupPage /> },
          { path: "/providers", element: <Providers /> },
          { path: "/providers/:id", element: <ProviderRedirect /> },
          { path: "/requests", element: <Requests /> },
          { path: "/sessions", element: <Sessions /> },
          { path: "/agents", element: <AgentGateway /> },
          {
            path: "/extensions",
            element: <Navigate replace to="/extensions/mcp" />,
          },
          { path: "/extensions/:section", element: <Extensions /> },
          { path: "/settings", element: <SettingsIndex /> },
          { path: "/settings/:section/*", element: <SettingsHome /> },
          ...Object.entries(LEGACY_ROUTES).map(([path, to]) => ({
            path,
            element: <LegacyRedirect to={to} />,
          })),
          { path: "*", element: <Navigate replace to="/" /> },
        ],
      },
    ],
  },
];

const router = createBrowserRouter(appRoutes);

export function App() {
  return (
    <I18nProvider>
      <RouterProvider router={router} />
    </I18nProvider>
  );
}
