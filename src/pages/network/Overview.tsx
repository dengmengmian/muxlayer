import { Link } from "react-router-dom";
import { LoadFailed, Loading, Notice, Tag } from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import {
  useResource,
  formatBytes,
  formatRate,
  GatewayStateText,
  IssueList,
  Panel,
} from "./shared";
import type { SystemProxyStatus } from "@/types/network";

const loadOverview = () => networkApi.overview();

function statValue(value: string, label: string, hint?: string) {
  return (
    <div className="flex min-w-0 flex-col gap-1 rounded-[10px] border border-border bg-card-secondary px-3 py-2.5">
      <span className="text-xs text-text-secondary">{label}</span>
      <span className="truncate text-xl font-semibold tracking-[-0.02em]">
        {value}
      </span>
      {hint && <span className="truncate text-xs text-text-muted">{hint}</span>}
    </div>
  );
}

export function systemProxyText(
  status: SystemProxyStatus,
  t: (key: string) => string
): string {
  if (!status.supported) return t("net.overview.system_proxy") + " · 不支持";
  if (status.state === "active")
    return t("net.overview.system_proxy") + " · " + t("net.active");
  if (status.state === "overridden")
    return (
      t("net.overview.system_proxy") +
      " · " +
      t("net.proxy.system_proxy_occupied")
    );
  return (
    t("net.overview.system_proxy") +
    " · " +
    (status.owned ? t("net.active") : t("net.disabled"))
  );
}

export function Overview() {
  const { t } = useI18n();
  const res = useResource(loadOverview, 2000);
  if (res.loading && !res.data) return <Loading />;
  if (!res.data)
    return (
      <LoadFailed
        title={t("net.load_failed")}
        message={res.error ?? ""}
        busy={res.busy}
        onRetry={() => void res.refresh()}
      />
    );
  const o = res.data;
  const modeKey =
    o.mode === "global"
      ? "net.mode.global"
      : o.mode === "direct"
        ? "net.mode.direct"
        : "net.mode.rule";
  return (
    <div className="flex flex-col gap-4">
      {res.error && <Notice tone="warn">{res.error}</Notice>}
      <IssueList issues={o.blocking_issues} />
      <Panel
        title={t("net.overview.profile")}
        actions={
          <Tag tone={o.gateway.state === "running" ? "live" : "neutral"}>
            {t(modeKey)}
          </Tag>
        }
      >
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          <span className="text-base font-semibold">{o.profile_name}</span>
          <span className="text-text-secondary">
            {t("net.overview.revision", { n: o.revision })}
          </span>
          <span className="flex-1" />
          <GatewayStateText gateway={o.gateway} />
        </div>
        {o.gateway.detail && (
          <p className="text-xs text-text-secondary">{o.gateway.detail}</p>
        )}
        <div className="grid grid-cols-[repeat(auto-fit,minmax(170px,1fr))] gap-2.5">
          {statValue(
            formatRate(
              o.gateway.state === "running"
                ? o.connections.upload_bytes_per_sec
                : o.upload_bytes_per_sec
            ),
            t("net.overview.up"),
            formatBytes(o.connections.upload_bytes)
          )}
          {statValue(
            formatRate(
              o.gateway.state === "running"
                ? o.connections.download_bytes_per_sec
                : o.download_bytes_per_sec
            ),
            t("net.overview.down"),
            formatBytes(o.connections.download_bytes)
          )}
          {statValue(
            String(o.connections.active),
            t("net.overview.active_conn"),
            `${o.connections.total_connections} total · ${o.connections.failed_connections} failed`
          )}
          {statValue(
            String(o.observed_connections),
            t("net.overview.observed_conn"),
            `${o.observed_processes} ${t("net.overview.observed_proc")}`
          )}
        </div>
      </Panel>

      <div className="grid grid-cols-[repeat(auto-fit,minmax(300px,1fr))] gap-4">
        <Panel title={t("net.overview.mode")}>
          <dl className="flex flex-col gap-2 text-[13px]">
            <div className="flex items-center gap-3 border-t border-border pt-2 first:border-t-0 first:pt-0">
              <dt className="w-[110px] flex-none text-text-secondary">
                {t("net.overview.default_target")}
              </dt>
              <dd className="min-w-0 flex-1 truncate font-medium">
                {o.default_target_label}
              </dd>
            </div>
            <div className="flex items-center gap-3 border-t border-border pt-2">
              <dt className="w-[110px] flex-none text-text-secondary">
                {t("net.overview.app_proxy")}
              </dt>
              <dd className="min-w-0 flex-1">
                <Link to="/network/proxy" className="link">
                  {o.app_ingress_active} / {o.app_ingress_count}
                </Link>
              </dd>
            </div>
            <div className="flex items-center gap-3 border-t border-border pt-2">
              <dt className="w-[110px] flex-none text-text-secondary">
                {t("net.overview.dns_cache")}
              </dt>
              <dd className="min-w-0 flex-1">
                <Link to="/network/dns" className="link">
                  {o.dns_cache_entries} entries
                </Link>
              </dd>
            </div>
            <div className="flex items-center gap-3 border-t border-border pt-2">
              <dt className="w-[110px] flex-none text-text-secondary">
                {t("net.overview.probe")}
              </dt>
              <dd className="min-w-0 flex-1 truncate font-mono text-xs">
                {o.probe_target}
              </dd>
            </div>
          </dl>
        </Panel>
        <Panel title={t("net.overview.system_proxy")}>
          <p className="text-[13px]">
            <Tag tone={o.system_proxy.owned ? "live" : "neutral"}>
              {o.system_proxy.owned ? t("net.active") : t("net.disabled")}
            </Tag>{" "}
            <span className="text-text-secondary">{o.system_proxy.detail}</span>
          </p>
          {o.system_proxy.target && (
            <p className="font-mono text-xs text-text-secondary">
              {o.system_proxy.target.host}:{o.system_proxy.target.port}
            </p>
          )}
          {o.system_proxy.recovery_pending && (
            <Notice tone="warn">{o.system_proxy.detail}</Notice>
          )}
          <div className="flex flex-wrap gap-2 text-xs text-text-secondary">
            {o.system_proxy.endpoints.map((ep) => (
              <span key={ep.protocol}>
                {ep.protocol} {ep.enabled ? "ON" : "OFF"}
                {ep.host ? ` ${ep.host}:${ep.port}` : ""}
              </span>
            ))}
          </div>
        </Panel>
      </div>

      <Panel title={t("net.overview.tun")}>
        <div className="flex flex-wrap items-center gap-3 text-[13px]">
          <Tag tone="neutral">{t("net.disabled")}</Tag>
          <span className="text-text-secondary">
            {t("net.overview.tun_state")}
          </span>
          <span className="text-text-muted">
            {o.warning_count > 0
              ? `${o.warning_count} ${t("net.warnings")}`
              : ""}
          </span>
        </div>
      </Panel>
    </div>
  );
}
