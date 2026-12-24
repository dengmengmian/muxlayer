import { ChevronRight } from "lucide-react";
import { Link } from "react-router-dom";
import { LoadFailed, Loading, Notice, Tag } from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import { Empty, formatBytes, formatTime, Panel, useResource } from "./shared";

const loadAi = () => networkApi.aiView();

export function AiPath() {
  const { t } = useI18n();
  const res = useResource(loadAi, 2500);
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
  const view = res.data;
  return (
    <div className="flex flex-col gap-4">
      {res.error && <Notice tone="warn">{res.error}</Notice>}
      <details className="group text-xs text-text-secondary">
        <summary className="flex cursor-pointer list-none flex-wrap items-center gap-2 py-1 [&::-webkit-details-marker]:hidden">
          <span className="text-[13px] font-medium text-text-primary">
            {view.enabled ? t("net.ai.enabled") : t("net.ai.disabled")}
          </span>
          {(view.enabled || view.ai_ingress_active) && (
            <Tag tone={view.ai_ingress_active ? "live" : "warn"}>
              {t("net.ai.ingress")} ·{" "}
              {view.ai_ingress_active ? t("net.active") : t("net.disabled")}
            </Tag>
          )}
          <span className="ml-auto">{t("net.ai.help")}</span>
          <ChevronRight aria-hidden className="size-3.5 group-open:rotate-90" />
        </summary>
        <div className="mt-2 space-y-1 rounded-lg bg-card-secondary px-3 py-2 leading-5">
          {view.shim_url && (
            <p className="break-all font-mono">{view.shim_url}</p>
          )}
          <ul className="list-disc pl-4">
            {view.limitations.map((item, index) => (
              <li key={index}>
                {item ===
                "M1 按供应商上游域名与全局分流规则选择 AI 出口；Agent 级独立出口在后续阶段提供"
                  ? t("net.ai.routing_scope")
                  : item}
              </li>
            ))}
          </ul>
        </div>
      </details>

      {view.in_flight.length > 0 && (
        <Panel title={t("net.ai.in_flight")}>
          <div className="flex flex-col gap-1.5 text-[13px]">
            {view.in_flight.map((item) => (
              <div
                key={item.request_id}
                className="flex flex-wrap items-center gap-2 rounded-md bg-card-secondary px-2.5 py-1.5"
              >
                <span className="font-mono text-xs">{item.request_id}</span>
                <Tag tone="wait">{item.client}</Tag>
                <span className="text-text-secondary">
                  {item.provider_name ?? item.provider_id ?? "—"}
                </span>
                <span className="min-w-0 flex-1 truncate font-mono text-xs text-text-muted">
                  {item.provider_hosts.join(", ")}
                </span>
                <span className="text-xs text-text-muted">
                  {formatTime(item.started_at_ms)}
                </span>
              </div>
            ))}
          </div>
        </Panel>
      )}

      <Panel title={t("net.ai.history")}>
        {view.correlations.length === 0 ? (
          <Empty>{t("net.ai.empty")}</Empty>
        ) : (
          <div className="divide-y divide-border">
            {view.correlations.map((corr) => (
              <details key={corr.request_id} className="group">
                <summary className="grid cursor-pointer list-none grid-cols-[14px_52px_1fr_1.45fr_0.7fr_1.6fr_0.8fr_84px] items-center gap-3 rounded-md px-1.5 py-3 text-[13px] hover:bg-hover [&::-webkit-details-marker]:hidden">
                  <ChevronRight
                    aria-hidden
                    className="size-3.5 shrink-0 text-text-muted group-open:rotate-90"
                  />
                  <span className="shrink-0 text-xs tabular-nums text-text-secondary">
                    {formatTime(corr.started_at_ms)}
                  </span>
                  <span className="truncate font-medium">
                    {corr.provider_name ?? corr.provider_id ?? "—"}
                  </span>
                  <span className="truncate font-mono text-xs text-text-secondary">
                    {corr.provider_hosts.join(", ") || "—"}
                  </span>
                  <span
                    className="truncate text-xs text-text-secondary"
                    title={corr.client}
                  >
                    {corr.client}
                  </span>
                  <span className="truncate font-mono text-xs text-text-secondary">
                    {corr.route}
                  </span>
                  <span className="truncate text-right text-xs">
                    {corr.connections.length > 1
                      ? t("net.ai.connections", { n: corr.connections.length })
                      : corr.connections[0]?.outbound_label}
                  </span>
                  <span className="flex justify-end">
                    {corr.local_bypass ? (
                      <Tag tone="neutral">{t("net.ai.local")}</Tag>
                    ) : corr.gateway_controlled ? (
                      <Tag tone="live">{t("net.ai.controlled")}</Tag>
                    ) : (
                      <Tag tone="warn">{t("net.ai.uncontrolled")}</Tag>
                    )}
                  </span>
                </summary>
                <div className="flex flex-col gap-2 pb-3 pl-8 pr-2 text-xs text-text-secondary [overflow-wrap:anywhere]">
                  <div className="flex flex-wrap gap-x-3 gap-y-1">
                    <span className="font-mono">{corr.request_id}</span>
                    <span>
                      {formatTime(corr.started_at_ms)} →{" "}
                      {formatTime(corr.ended_at_ms)}
                    </span>
                    <span>
                      {corr.provider_name ?? corr.provider_id} ·{" "}
                      {corr.provider_hosts.join(", ")} · {corr.route}
                    </span>
                  </div>
                  <p>
                    {t("net.ai.evidence")} · {corr.evidence}
                  </p>
                  {corr.note && (
                    <p className="text-xs text-text-secondary">{corr.note}</p>
                  )}
                  {corr.connections.length === 0 ? (
                    <span className="text-xs text-text-muted">
                      {t("net.ai.no_connections")}
                    </span>
                  ) : (
                    <div className="flex flex-col gap-1">
                      {corr.connections.map((link) => (
                        <div
                          key={`${corr.request_id}-${link.connection_id}`}
                          className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-md bg-card-secondary px-2.5 py-1.5 text-xs"
                        >
                          <Link
                            className="link font-mono"
                            to={`/network/connections?connection=${link.connection_id}`}
                          >
                            #{link.connection_id} {link.target_host}:
                            {link.target_port}
                          </Link>
                          <Tag tone={link.active ? "live" : "neutral"}>
                            {link.status}
                          </Tag>
                          <span className="text-text-secondary">
                            {link.rule_label ?? "—"} →{" "}
                            {link.outbound_label ?? "—"}
                          </span>
                          <span className="text-text-muted">
                            ↑{formatBytes(link.upload_bytes)} ↓
                            {formatBytes(link.download_bytes)}
                          </span>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              </details>
            ))}
          </div>
        )}
      </Panel>
    </div>
  );
}
