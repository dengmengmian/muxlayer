import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  Navigate,
  NavLink,
  useLocation,
  useNavigate,
  useParams,
} from "react-router-dom";
import { Button, Dot, Tag } from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { AiPath } from "./AiPath";
import { Apps } from "./Apps";
import { Connections } from "./Connections";
import { Dns } from "./Dns";
import { HttpRequests } from "./HttpRequests";
import { Mitm } from "./Mitm";
import { Modules } from "./Modules";
import { Processes } from "./Processes";
import { Proxy } from "./Proxy";
import { Rules } from "./Rules";
import { Settings } from "./Settings";
import { notifyNetworkChanged, useResource, useSubmit } from "./shared";

const PRIMARY = ["proxy", "apps", "connections", "processes", "rules"] as const;
const SECONDARY = ["http", "dns", "mitm", "modules", "ai", "settings"] as const;
const ALL = [...PRIMARY, ...SECONDARY, "overview"] as const;

const loadOverview = () => networkApi.overview();

export function NetworkCenter() {
  const { t } = useI18n();
  const params = useParams();
  const submit = useSubmit();
  const overview = useResource(loadOverview, 2000);
  const navigate = useNavigate();
  const location = useLocation();
  // `muxlayer://install-config` deep links: forward to the Proxy page, which
  // owns the import preview dialog (cold-start links are queued in the
  // backend and picked up there).
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<string>("network://deeplink", (event) => {
      if (typeof event.payload !== "string") return;
      if (location.pathname.includes("/network/proxy")) {
        window.dispatchEvent(
          new CustomEvent("muxlayer-deeplink", { detail: event.payload })
        );
      } else {
        try {
          sessionStorage.setItem("muxlayer.pendingDeeplink", event.payload);
        } catch {
          // storage unavailable: the backend queue still holds nothing for a
          // warm event, so dispatch after navigation via a global.
          (
            window as unknown as { __muxlayerPendingDeeplink?: string }
          ).__muxlayerPendingDeeplink = event.payload;
        }
        navigate("/network/proxy?deeplink=1");
      }
    })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [location.pathname, navigate]);
  const section = ALL.find((key) => key === params.section);
  if (!section || section === "overview") {
    return <Navigate replace to="/network/proxy" />;
  }
  const data = overview.data;
  const running = data?.gateway.state === "running";
  const transitioning =
    data?.gateway.state === "starting" ||
    data?.gateway.state === "stopping" ||
    data?.gateway.state === "recovering";
  const fullHeight =
    section === "connections" || section === "processes" || section === "http";
  const secondaryKey = section === "http" ? "http" : section;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex-none border-b border-border px-6 pb-2.5 pt-3">
        <div className="mx-auto flex w-full max-w-[1240px] flex-col gap-2.5">
          <div className="flex flex-wrap items-center gap-3">
            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-3 gap-y-1">
              {data ? (
                <>
                  <span className="inline-flex items-center gap-1.5 text-sm font-semibold">
                    <Dot
                      tone={
                        running ? "live" : transitioning ? "wait" : "neutral"
                      }
                    />
                    {running
                      ? t("net.header.connected")
                      : transitioning
                        ? t(`net.state.${data.gateway.state}`)
                        : t("net.header.disconnected")}
                  </span>
                  <span className="truncate text-xs text-text-secondary">
                    {t("net.header.profile")}
                    <span className="ml-1 text-text-primary">
                      {data.profile_name}
                    </span>
                  </span>
                  <span className="truncate text-xs text-text-secondary">
                    {t("net.header.current_exit")}
                    <span className="ml-1 font-medium text-text-primary">
                      {data.default_target_label}
                    </span>
                  </span>
                  {data.gateway.listen && (
                    <code className="rounded bg-card-secondary px-1.5 py-0.5 font-mono text-[11px] text-text-muted">
                      {data.gateway.listen}
                    </code>
                  )}
                  <Tag tone={running ? "live" : "neutral"}>
                    {t(
                      `net.mode.${data.mode === "global" ? "global" : data.mode === "direct" ? "direct" : "rule"}`
                    )}
                  </Tag>
                </>
              ) : (
                <span className="text-sm text-text-secondary">
                  {overview.error ? t("net.load_failed") : t("net.title")}
                </span>
              )}
            </div>
            {data && (
              <Button
                kind={running ? "default" : "primary"}
                busy={submit.busy || transitioning}
                disabled={overview.loading}
                onClick={() =>
                  void submit
                    .run(
                      () => networkApi.setConnected(!running, false),
                      running ? t("net.disconnect") : t("net.connect")
                    )
                    .then(() => {
                      void overview.refreshSilent();
                      notifyNetworkChanged();
                    })
                }
              >
                {running ? t("net.disconnect") : t("net.connect")}
              </Button>
            )}
          </div>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <nav
              aria-label={t("net.title")}
              className="segments flex-none text-sm"
            >
              {PRIMARY.map((key) => (
                <NavLink
                  key={key}
                  to={`/network/${key}`}
                  className={cn(key === section && "font-medium")}
                >
                  {t(`net.tab.${key}`)}
                </NavLink>
              ))}
            </nav>
            <nav
              aria-label={t("net.advanced")}
              className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs"
            >
              <span className="text-text-muted">{t("net.advanced")}</span>
              {SECONDARY.map((key) => (
                <NavLink
                  key={key}
                  to={`/network/${key}`}
                  className={({ isActive }) =>
                    cn(
                      "link",
                      (isActive || key === secondaryKey) && key === secondaryKey
                        ? "font-semibold text-text-primary no-underline"
                        : "text-text-secondary no-underline hover:text-text-primary hover:underline"
                    )
                  }
                >
                  {t(`net.tab.${key}`)}
                </NavLink>
              ))}
            </nav>
          </div>
        </div>
      </div>
      <div
        className={cn(
          "flex min-h-0 flex-1 flex-col px-6 pt-4",
          fullHeight ? "overflow-hidden pb-4" : "overflow-y-auto pb-10"
        )}
      >
        <div
          className={cn(
            "min-w-0",
            fullHeight
              ? "flex min-h-0 flex-1 flex-col"
              : "mx-auto w-full max-w-[1120px]"
          )}
        >
          {section === "proxy" && <Proxy />}
          {section === "apps" && <Apps />}
          {section === "connections" && <Connections />}
          {section === "processes" && <Processes />}
          {section === "rules" && <Rules />}
          {section === "http" && (
            <div className="mx-auto flex min-h-0 w-full max-w-[1120px] flex-1 flex-col">
              <HttpRequests />
            </div>
          )}
          {section === "dns" && <Dns />}
          {section === "mitm" && <Mitm />}
          {section === "modules" && <Modules />}
          {section === "ai" && <AiPath />}
          {section === "settings" && (
            <div className="mx-auto w-full max-w-[1120px]">
              <Settings />
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
