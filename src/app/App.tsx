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
const ClientsPage = lazy(() =>
  import("@/pages/Clients").then((m) => ({ default: m.ClientsPage }))
);
const UsagePage = lazy(() =>
  import("@/pages/Usage").then((m) => ({ default: m.UsagePage }))
);
const GatewayPage = lazy(() =>
  import("@/pages/Gateway").then((m) => ({ default: m.GatewayPage }))
);
const DiagnosticsPage = lazy(() =>
  import("@/pages/Diagnostics").then((m) => ({ default: m.DiagnosticsPage }))
);
const ServicePage = lazy(() =>
  import("@/pages/agents/ServicePage").then((m) => ({
    default: m.ServicePage,
  }))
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
const NetworkCenter = lazy(() =>
  import("@/pages/network").then((m) => ({ default: m.NetworkCenter }))
);
const CleanupLayout = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.CleanupLayout }))
);
const CleanupDevPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.DevCleanupPage }))
);
const CleanupRustPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.RustArtifactsPage }))
);
const CleanupWorktreesPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.WorktreesPage }))
);
const CleanupDiskPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.DiskBasicPage }))
);
const CleanupHistoryPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.HistoryPage }))
);
const CleanupSettingsPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.SettingsPage }))
);
const CleanupOverviewPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.OverviewPage }))
);
const CleanupSmartPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.SmartCleanupPage }))
);
const CleanupAppsPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.AppsPage }))
);
const CleanupLeftoversPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.LeftoversPage }))
);
const CleanupStartupPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.StartupPage }))
);
const CleanupDiskAnalysisPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.DiskAnalysisPage }))
);
const CleanupLargePage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.LargeFilesPage }))
);
const CleanupDupesPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.DuplicatesPage }))
);
const CleanupQuarantinePage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.QuarantinePage }))
);
const CleanupGlobalPage = lazy(() =>
  import("@/pages/cleanup").then((m) => ({ default: m.GlobalCandidatesPage }))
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
      events.petOpenGateway.listen(() => navigate("/gateway")),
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
          { path: "/clients", element: <ClientsPage /> },
          { path: "/usage", element: <UsagePage /> },
          { path: "/gateway", element: <GatewayPage /> },
          { path: "/diagnostics", element: <DiagnosticsPage /> },
          { path: "/requests", element: <Requests /> },
          { path: "/sessions", element: <Sessions /> },
          { path: "/agents", element: <AgentGateway /> },
          { path: "/service", element: <ServicePage /> },
          {
            path: "/extensions",
            element: <Navigate replace to="/extensions/mcp" />,
          },
          { path: "/extensions/:section", element: <Extensions /> },
          {
            path: "/network",
            element: <Navigate replace to="/network/proxy" />,
          },
          { path: "/network/:section", element: <NetworkCenter /> },
          {
            path: "/cleanup",
            element: <CleanupLayout />,
            children: [
              { index: true, element: <CleanupOverviewPage /> },
              { path: "smart", element: <CleanupSmartPage /> },
              { path: "global", element: <CleanupGlobalPage /> },
              { path: "dev", element: <CleanupDevPage /> },
              { path: "dev/rust", element: <CleanupRustPage /> },
              { path: "dev/worktrees", element: <CleanupWorktreesPage /> },
              { path: "apps", element: <CleanupAppsPage /> },
              { path: "leftovers", element: <CleanupLeftoversPage /> },
              { path: "startup", element: <CleanupStartupPage /> },
              { path: "disk", element: <CleanupDiskAnalysisPage /> },
              { path: "disk-basic", element: <CleanupDiskPage /> },
              { path: "large", element: <CleanupLargePage /> },
              { path: "duplicates", element: <CleanupDupesPage /> },
              { path: "history", element: <CleanupHistoryPage /> },
              { path: "quarantine", element: <CleanupQuarantinePage /> },
              { path: "settings", element: <CleanupSettingsPage /> },
              { path: "*", element: <Navigate replace to="/cleanup" /> },
            ],
          },
          { path: "/settings", element: <SettingsIndex /> },
          {
            path: "/settings/gateway",
            element: <Navigate replace to="/gateway" />,
          },
          {
            path: "/settings/diagnostics",
            element: <Navigate replace to="/diagnostics" />,
          },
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
