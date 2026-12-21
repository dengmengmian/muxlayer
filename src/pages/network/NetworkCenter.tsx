import { Navigate, NavLink, useParams } from "react-router-dom";
import { Button, Dot, Tag } from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { NetworkOverview } from "@/types/network";
import { AiPath } from "./AiPath";
import { Apps } from "./Apps";
import { Connections } from "./Connections";
import { Dns } from "./Dns";
import { HttpRequests } from "./HttpRequests";
import { Mitm } from "./Mitm";
import { Modules } from "./Modules";
import { Overview } from "./Overview";
import { Processes } from "./Processes";
import { Proxy } from "./Proxy";
import { Rules } from "./Rules";
import { Settings } from "./Settings";
import { useResource, useSubmit } from "./shared";

const PRIMARY = [
  "overview",
  "proxy",
  "apps",
  "connections",
  "processes",
  "rules",
] as const;
const SECONDARY = ["http", "dns", "mitm", "modules", "ai", "settings"] as const;
const ALL = [...PRIMARY, ...SECONDARY] as const;
type Section = (typeof ALL)[number];

const loadOverview = () => networkApi.overview();

function sectionContent(section: Section) {
  switch (section) {
    case "overview":
      return <Overview />;
    case "proxy":
      return <Proxy />;
    case "apps":
      return <Apps />;
    case "connections":
      return <Connections />;
    case "processes":
      return <Processes />;
    case "rules":
      return <Rules />;
    case "http":
      return <HttpRequests />;
    case "dns":
      return <Dns />;
    case "mitm":
      return <Mitm />;
    case "modules":
      return <Modules />;
    case "ai":
      return <AiPath />;
    case "settings":
      return <Settings />;
  }
}

function GatewaySummary({ data }: { data: NetworkOverview }) {
  const { t } = useI18n();
  const { tone, label } = (() => {
    switch (data.gateway.state) {
      case "running":
        return { tone: "live" as const, label: t("net.state.running") };
      case "starting":
      case "recovering":
      case "stopping":
        return {
          tone: "wait" as const,
          label: t(`net.state.${data.gateway.state}`),
        };
      case "failed":
        return { tone: "bad" as const, label: t("net.state.failed") };
      default:
        return { tone: "neutral" as const, label: t("net.state.disabled") };
    }
  })();
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <div className="flex items-center gap-2 text-sm">
        <Dot tone={tone} />
        <span className="font-medium">{label}</span>
        {data.gateway.listen && (
          <code className="font-mono text-xs text-text-secondary">
            {data.gateway.listen}
          </code>
        )}
        <Tag>{t("net.overview.revision", { n: data.revision })}</Tag>
      </div>
      <span className="truncate text-xs text-text-secondary">
        {data.profile_name} · {data.default_target_label} ·{" "}
        {t(
          `net.mode.${data.mode === "global" ? "global" : data.mode === "direct" ? "direct" : "rule"}`
        )}
      </span>
    </div>
  );
}

export function NetworkCenter() {
  const { t } = useI18n();
  const params = useParams();
  const submit = useSubmit();
  const overview = useResource(loadOverview, 2000);
  const section = ALL.find((key) => key === params.section);
  if (!section) return <Navigate replace to="/network/overview" />;
  const data = overview.data;
  const running = data?.gateway.state === "running";
  const transitioning =
    data?.gateway.state === "starting" ||
    data?.gateway.state === "stopping" ||
    data?.gateway.state === "recovering";
  const content = sectionContent(section);
  // 连接页需要整高布局（表格 + 详情栏），其余分区在自身容器内纵向滚动。
  const fullHeight = section === "connections" || section === "http";

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex-none border-b border-border px-6 pb-3 pt-4">
        <div className="flex flex-wrap items-center gap-3">
          <div className="min-w-0 flex-1">
            <h1 className="text-base font-semibold tracking-[-0.02em]">
              {t("net.title")}
            </h1>
            <p className="text-xs text-text-secondary">{t("net.subtitle")}</p>
          </div>
          {data && <GatewaySummary data={data} />}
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
                  .then(() => overview.refreshSilent())
              }
            >
              {running ? t("net.disconnect") : t("net.connect")}
            </Button>
          )}
        </div>
        <nav aria-label={t("net.title")} className="segments mt-3">
          {PRIMARY.map((key) => (
            <NavLink
              key={key}
              to={`/network/${key}`}
              className={cn("text-sm", key === section && "font-medium")}
            >
              {t(`net.tab.${key}`)}
            </NavLink>
          ))}
        </nav>
        <nav
          aria-label={t("net.tab.http")}
          className="mt-2 flex flex-wrap items-center gap-x-4 gap-y-1 text-[13px]"
        >
          {SECONDARY.map((key) => (
            <NavLink
              key={key}
              to={`/network/${key}`}
              className={({ isActive }) =>
                cn(
                  "link",
                  isActive
                    ? "font-semibold text-text-primary no-underline"
                    : "text-text-secondary no-underline hover:underline"
                )
              }
            >
              {t(`net.tab.${key}`)}
            </NavLink>
          ))}
        </nav>
      </div>
      <div
        className={cn(
          "flex min-h-0 flex-1 flex-col px-6 pt-4",
          fullHeight ? "overflow-hidden pb-4" : "overflow-y-auto pb-10"
        )}
      >
        <div
          className={cn(
            "mx-auto w-full min-w-0",
            fullHeight
              ? "flex min-h-0 flex-1 flex-col max-w-[1120px]"
              : "max-w-[1120px]"
          )}
        >
          {content}
        </div>
      </div>
    </div>
  );
}
