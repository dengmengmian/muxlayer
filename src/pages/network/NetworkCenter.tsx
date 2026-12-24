import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  Link,
  Navigate,
  NavLink,
  useLocation,
  useNavigate,
  useParams,
} from "react-router-dom";
import { Activity, Bug, Compass, Layers, Settings2, Split } from "lucide-react";
import { Button, Dialog, Dot, Notice } from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { AiPath } from "./AiPath";
import { Apps } from "./Apps";
import { Connections, type ConnectionViewState } from "./Connections";
import { Dns } from "./Dns";
import { HttpRequests } from "./HttpRequests";
import { Mitm } from "./Mitm";
import { Modules } from "./Modules";
import { Processes } from "./Processes";
import { Proxy } from "./Proxy";
import { Rules } from "./Rules";
import { Settings } from "./Settings";
import {
  notifyNetworkChanged,
  takeoverModes,
  useLocalize,
  useResource,
  useSubmit,
} from "./shared";

const groups = [
  {
    key: "proxy",
    icon: Compass,
    pages: ["proxy", "groups", "subscriptions", "takeover"],
  },
  {
    key: "activity",
    icon: Activity,
    pages: ["connections", "processes", "ai"],
  },
  { key: "routing", icon: Split, pages: ["apps", "rules", "dns"] },
  { key: "debug", icon: Bug, pages: ["http", "mitm", "lookup", "diagnostics"] },
  {
    key: "settings",
    icon: Settings2,
    pages: ["settings", "startup", "terminal", "modules", "extensions"],
  },
];

const loadOverview = () => networkApi.overview();

export function NetworkCenter() {
  const { t } = useI18n();
  const { section = "" } = useParams();
  const localize = useLocalize();
  const [warnings, setWarnings] = useState<string[]>([]);
  const [startScope, setStartScope] = useState<string[]>([]);
  const [connectionHistory] = useState(
    () => new Map<string, ConnectionViewState>()
  );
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
  const group = groups.find((item) => item.pages.includes(section));
  if (!group)
    return <Navigate replace to={"/network/proxy" + location.search} />;
  const data = overview.data;
  const state = data?.gateway.state;
  const running = state === "running";
  const transitioning =
    state === "starting" || state === "stopping" || state === "recovering";
  const fullHeight = ["apps", "connections", "processes", "http"].includes(
    section
  );
  const toggle = async (confirmed = false) => {
    await submit.run(async () => {
      if (!running) {
        const { inbound } = await networkApi.getActiveProfile();
        const modes = takeoverModes(inbound, t);
        if (
          modes.length &&
          (!confirmed || modes.some((mode) => !startScope.includes(mode)))
        ) {
          setStartScope(modes);
          return;
        }
      }
      setStartScope([]);
      const outcome = await networkApi.setConnected(!running, false);
      setWarnings(outcome.warnings);
      notifyNetworkChanged();
      await overview.refreshSilent();
    });
  };
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex-none border-b border-border px-5">
        <div className="mx-auto flex max-w-[1320px] items-center justify-between gap-3">
          <nav aria-label={t("net.title")} className="flex gap-1">
            {groups.map(({ key, icon: Icon, pages }) => (
              <Link
                key={key}
                to={`/network/${pages[0]}`}
                aria-current={key === group.key ? "page" : undefined}
                className={cn(
                  "relative flex h-11 items-center gap-1.5 px-2.5 text-sm",
                  key === group.key
                    ? "font-semibold text-text-primary"
                    : "text-text-secondary hover:text-text-primary"
                )}
              >
                <Icon className="size-4" aria-hidden />
                {t(`net.group.${key}`)}
                {key === group.key && (
                  <span
                    aria-hidden
                    className="absolute inset-x-1 bottom-0 h-0.5 bg-accent"
                  />
                )}
              </Link>
            ))}
          </nav>
          {data && (
            <Link
              to="/network/settings"
              className="flex min-w-0 max-w-[230px] items-center gap-1.5 rounded-md px-2 py-1.5 text-xs hover:bg-hover"
              title={t("net.proxy.manage_profiles")}
            >
              <Layers className="size-4 flex-none" />
              <span className="truncate">
                {data.profile_name === "默认配置"
                  ? t("net.default_profile")
                  : data.profile_name}
              </span>
            </Link>
          )}
        </div>
        <div className="mx-auto flex max-w-[1320px] flex-wrap items-center justify-between gap-2 py-2.5">
          <nav
            aria-label={t(`net.group.${group.key}`)}
            className="flex flex-wrap items-center gap-1"
          >
            {group.pages.map((page) => (
              <NavLink
                key={page}
                to={`/network/${page}`}
                className={cn(
                  "rounded-md px-2.5 py-1.5 text-[13px]",
                  section === page
                    ? "bg-selected font-medium"
                    : "text-text-secondary hover:bg-hover"
                )}
              >
                {t(`net.tab.${page}`)}
              </NavLink>
            ))}
          </nav>
          {data && (
            <div className="flex items-center gap-3 text-xs">
              <Link
                to="/network/proxy"
                className="flex items-center gap-1.5 text-text-secondary"
                title={data.gateway.listen ?? localize(data.gateway.detail)}
              >
                <Dot
                  tone={running ? "live" : transitioning ? "wait" : "neutral"}
                />
                {t("net.proxy.local_state", { state: t(`net.state.${state}`) })}
              </Link>
              {group.key === "proxy" && (
                <Button
                  kind={running ? "default" : "primary"}
                  busy={submit.busy || transitioning}
                  disabled={overview.loading}
                  onClick={() => void toggle()}
                >
                  {running ? t("net.disconnect") : t("net.connect")}
                </Button>
              )}
            </div>
          )}
        </div>
      </div>
      <Dialog
        open={
          startScope.length > 0 && (state === "disabled" || state === "failed")
        }
        title={t("net.connect")}
        onClose={() => setStartScope([])}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setStartScope([])} disabled={submit.busy}>
              {t("net.cancel")}
            </Button>
            <Button
              kind="primary"
              busy={submit.busy}
              onClick={() => void toggle(true)}
            >
              {t("net.confirm")}
            </Button>
          </>
        }
      >
        {t("net.proxy.start_scope", { modes: startScope.join(" / ") })}
      </Dialog>
      {overview.error && <Notice tone="bad">{overview.error}</Notice>}
      {warnings.length > 0 && (
        <Notice
          tone="warn"
          action={
            <Button kind="ghost" onClick={() => setWarnings([])}>
              {t("net.close")}
            </Button>
          }
        >
          {warnings.map(localize).join(" · ")}
        </Notice>
      )}
      {data?.system_proxy.recovery_pending && section !== "takeover" && (
        <Notice tone="warn">
          <Link to="/network/takeover" className="link">
            {t("net.proxy.recovery_pending")}
          </Link>
        </Notice>
      )}
      <div
        key={section}
        className={cn(
          "flex min-h-0 flex-1 flex-col px-5 pt-4",
          fullHeight ? "overflow-hidden pb-4" : "overflow-y-auto pb-8"
        )}
      >
        <div
          className={cn(
            "mx-auto w-full min-w-0",
            fullHeight
              ? "relative flex min-h-0 flex-1 flex-col"
              : "max-w-[1320px]"
          )}
        >
          {group.key === "proxy" && <Proxy section={section} />}
          {section === "apps" && <Apps />}
          {section === "connections" && (
            <Connections history={connectionHistory} />
          )}
          {section === "processes" && <Processes />}
          {section === "rules" && <Rules />}
          {section === "http" && <HttpRequests />}
          {(section === "dns" || section === "lookup") && (
            <Dns lookupOnly={section === "lookup"} />
          )}
          {section === "mitm" && <Mitm />}
          {section === "modules" && <Modules />}
          {section === "ai" && <AiPath />}
          {((group.key === "settings" && section !== "modules") ||
            section === "diagnostics") && (
            <Settings
              section={section}
              overview={overview.error ? null : data}
            />
          )}
        </div>
      </div>
    </div>
  );
}
