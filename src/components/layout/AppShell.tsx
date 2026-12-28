import { Suspense, lazy, useCallback, useEffect, useState } from "react";
import { Outlet, useLocation } from "react-router-dom";
import { ErrorBoundary } from "@/components/common/ErrorBoundary";
import { Loading } from "@/components/ui";
import { events } from "@/lib/bindings";
import { usePolling } from "@/lib/usePolling";
import { useGatewaySettings, useGatewayStatus } from "@/store/global";
import { useClients } from "@/store/clients";
import { useLines } from "@/store/lines";
import { useSessionAttention } from "@/store/sessionAttention";
import { StartupExtensionSetup } from "@/pages/network/ExtensionSetup";
import { QuitDialog } from "./QuitDialog";
import { Sidebar } from "./Sidebar";
import { TopBar } from "./TopBar";

const CommandPalette = lazy(() =>
  import("@/components/common/CommandPalette").then((m) => ({
    default: m.CommandPalette,
  }))
);

const POLL_INTERVAL = 10_000;

/// 常驻外壳：侧栏、顶栏、命令面板，以及全应用共用的网关状态刷新。
export function AppShell() {
  const [searchOpen, setSearchOpen] = useState(false);
  const { pathname } = useLocation();

  const refresh = useCallback(() => {
    void useGatewayStatus.getState().fetch();
    void useLines.getState().refresh();
    void useSessionAttention.getState().refresh();
  }, []);
  useEffect(() => {
    refresh();
    if (!useClients.getState().value) void useClients.getState().refresh();
    void useGatewaySettings.getState().fetch();
    // 首条立即显示，连续流量每 250ms 读一次，最后一次事件不会被丢弃。
    let timer: number | undefined;
    let pending = false;
    const readActivity = () => {
      pending = false;
      void useLines.getState().refresh();
      timer = window.setTimeout(() => {
        timer = undefined;
        if (pending) readActivity();
      }, 250);
    };
    const activity = events.gatewayActivityChanged.listen(() => {
      if (timer === undefined) readActivity();
      else pending = true;
    });
    const state = events.petGatewayStateChanged.listen(refresh);
    return () => {
      window.clearTimeout(timer);
      void activity.then((stop) => stop());
      void state.then((stop) => stop());
    };
  }, [refresh]);
  usePolling(refresh, POLL_INTERVAL);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey)) return;
      if (event.key.toLowerCase() !== "k") return;
      event.preventDefault();
      setSearchOpen((open) => !open);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // 同一入口下切换子项（选中另一家供应商）不重建页面，只有换入口才重建。
  const section = pathname.split("/")[1];
  return (
    <div className="flex h-screen w-screen overflow-hidden bg-sidebar">
      <Sidebar />
      <main className="app-main flex min-w-0 flex-1 flex-col overflow-hidden">
        <TopBar onOpenSearch={() => setSearchOpen(true)} />
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          <ErrorBoundary key={section}>
            <Suspense fallback={<Loading />}>
              <Outlet />
            </Suspense>
          </ErrorBoundary>
        </div>
      </main>
      <QuitDialog />
      {"__TAURI_INTERNALS__" in window &&
        navigator.platform.startsWith("Mac") && <StartupExtensionSetup />}
      {searchOpen && (
        <Suspense fallback={null}>
          <CommandPalette onClose={() => setSearchOpen(false)} />
        </Suspense>
      )}
    </div>
  );
}
