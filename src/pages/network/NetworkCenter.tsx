import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  Link,
  Navigate,
  useLocation,
  useNavigate,
  useParams,
} from "react-router-dom";
import {
  Activity,
  LayoutGrid,
  Compass,
  ArrowLeft,
  Settings2,
  Split,
  HeartPulse,
} from "lucide-react";
import { Button, Notice } from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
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
import { Diagnosis } from "./Diagnosis";
import { notifyNetworkChanged, useNetworkChanged, useResource } from "./shared";

const pages = [
  {
    key: "proxy",
    label: "net.tab.overview",
    icon: Compass,
    sections: ["proxy", "groups"],
  },
  {
    key: "apps",
    label: "net.home.apps",
    icon: LayoutGrid,
    sections: ["apps", "processes"],
  },
  { key: "rules", label: "net.home.rules", icon: Split, sections: ["rules"] },
  {
    key: "connections",
    label: "net.group.activity",
    icon: Activity,
    sections: ["connections", "http", "mitm", "lookup"],
  },
];
const preferences = ["startup", "dns", "takeover", "extensions", "modules"];
const profiles = ["settings", "subscriptions"];

function SettingsPage({ section }: { section: string }) {
  const res = useResource(networkApi.overview, 2000);
  useNetworkChanged(() => void res.refreshSilent());
  return (
    <>
      {res.error && <Notice tone="bad">{res.error}</Notice>}
      <Settings section={section} overview={res.error ? null : res.data} />
    </>
  );
}

export function NetworkCenter() {
  const { t } = useI18n();
  const { section: route = "" } = useParams();
  const section = route === "terminal" ? "startup" : route;
  const [checking, setChecking] = useState(false);
  const [connectionHistory] = useState(
    () => new Map<string, ConnectionViewState>()
  );
  const navigate = useNavigate();
  const location = useLocation();
  const showPreferences = new URLSearchParams(location.search).has(
    "preferences"
  );
  const group = pages.find((item) => item.sections.includes(section));
  const settings = preferences.includes(section);
  const tabs = settings
    ? preferences
    : profiles.includes(section)
      ? profiles
      : null;
  const [origin, setOrigin] = useState({
    to: "/network/proxy",
    label: "net.tab.overview",
  });
  const current = location.pathname + location.search;
  if (group && !showPreferences && origin.to !== current) {
    setOrigin({ to: current, label: group.label });
  }
  const legacyCheck =
    section === "diagnostics" &&
    !new URLSearchParams(location.search).has("history");
  useEffect(() => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    const changed = listen("network://changed", () =>
      notifyNetworkChanged()
    ).catch((e) => console.warn("Network event listener unavailable", e));
    return () => {
      void changed.then((stop) => stop?.());
    };
  }, []);
  // `muxlayer://install-config` deep links: forward to the Proxy page, which
  // owns the import preview dialog (cold-start links are queued in the
  // backend and picked up there).
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<string>("network://deeplink", (event) => {
      if (typeof event.payload !== "string") return;
      setChecking(false);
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
  if (showPreferences) return <Navigate replace to="/network/startup" />;
  if (!group && !tabs && section !== "diagnostics")
    return <Navigate replace to={"/network/proxy" + location.search} />;
  const fullHeight = ["apps", "connections", "processes", "http"].includes(
    section
  );
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex-none border-b border-border px-5">
        <div className="mx-auto flex max-w-[1320px] flex-wrap items-center justify-between gap-x-2">
          <nav aria-label={t("net.title")} className="flex gap-1">
            {pages.map(({ key, icon: Icon, label }) => (
              <Link
                key={key}
                to={`/network/${key}`}
                aria-current={key === group?.key ? "page" : undefined}
                className={cn(
                  "relative flex h-11 items-center gap-1.5 px-2.5 text-sm",
                  key === group?.key
                    ? "font-semibold text-text-primary"
                    : "text-text-secondary hover:text-text-primary"
                )}
              >
                <Icon className="size-4" aria-hidden />
                {t(label)}
                {key === group?.key && (
                  <span
                    aria-hidden
                    className="absolute inset-x-1 bottom-0 h-0.5 bg-accent"
                  />
                )}
              </Link>
            ))}
          </nav>
          <div className="flex gap-1 py-1">
            <Button kind="ghost" onClick={() => setChecking(true)}>
              <HeartPulse className="size-4" />
              {t("net.home.check")}
            </Button>
            <Link
              className="btn"
              data-kind={settings ? "default" : "ghost"}
              to={settings ? current : "/network/startup"}
              aria-current={settings ? "location" : undefined}
            >
              <Settings2 className="size-4" aria-hidden />
              {t("net.home.settings")}
            </Link>
          </div>
        </div>
      </div>
      {(checking || legacyCheck) && (
        <Diagnosis
          close={() => {
            setChecking(false);
            if (legacyCheck)
              navigate("/network/diagnostics?history=1", { replace: true });
          }}
        />
      )}
      {!group && (
        <div className="mx-auto flex w-full max-w-[1360px] flex-wrap items-center gap-3 px-5 pt-4">
          <Link
            className="flex items-center gap-1 text-[13px] text-text-secondary hover:text-text-primary"
            to={origin.to}
          >
            <ArrowLeft className="size-4" aria-hidden />
            {t("net.home.back", { page: t(origin.label) })}
          </Link>
          {tabs && (
            <nav
              aria-label={t(
                settings ? "net.home.settings" : "net.home.profiles"
              )}
              className="flex flex-wrap rounded-lg bg-card-secondary p-1"
            >
              {tabs.map((tab) => (
                <Link
                  key={tab}
                  to={"/network/" + tab}
                  aria-current={section === tab ? "page" : undefined}
                  className={cn(
                    "rounded-md px-3 py-1.5 text-[13px]",
                    section === tab
                      ? "bg-card font-medium shadow-sm"
                      : "text-text-secondary hover:text-text-primary"
                  )}
                >
                  {t(
                    tab === "takeover"
                      ? "net.home.advancedProxy"
                      : `net.tab.${tab}`
                  )}
                </Link>
              ))}
            </nav>
          )}
        </div>
      )}
      {group?.key === "connections" && (
        <div className="mx-auto flex w-full max-w-[1360px] flex-wrap items-center gap-2 px-5 pt-4">
          <div className="flex flex-wrap rounded-lg bg-card-secondary p-1">
            {["connections", "http", "lookup"].map((view) => (
              <Link
                key={view}
                className={cn(
                  "rounded-md px-3 py-1.5 text-[13px]",
                  (section === "mitm" ? "http" : section) === view
                    ? "bg-card font-medium shadow-sm"
                    : "text-text-secondary hover:text-text-primary"
                )}
                to={"/network/" + view}
              >
                {t(`net.home.${view}`)}
              </Link>
            ))}
          </div>
          {section === "http" && (
            <Link className="link ml-auto text-[13px]" to="/network/mitm">
              {t("net.home.capture")}
            </Link>
          )}
        </div>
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
          {["proxy", "groups", "subscriptions", "takeover"].includes(
            section
          ) && <Proxy section={section} />}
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
          {["settings", "startup", "extensions", "diagnostics"].includes(
            section
          ) && <SettingsPage section={section} />}
        </div>
      </div>
    </div>
  );
}
