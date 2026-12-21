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
      <Notice tone={view.enabled ? "live" : "neutral"}>
        {view.enabled ? t("net.ai.enabled") : t("net.ai.disabled")}
        {view.shim_url ? ` · ${view.shim_url}` : ""}
      </Notice>
      <Panel
        title={t("net.ai.title")}
        actions={
          <Tag tone={view.ai_ingress_active ? "live" : "neutral"}>
            {t("net.ai.ingress")}:{" "}
            {view.ai_ingress_active ? t("net.active") : t("net.disabled")}
          </Tag>
        }
      >
        <ul className="flex flex-col gap-1 text-xs text-text-secondary">
          {view.limitations.map((item, index) => (
            <li key={index}>· {item}</li>
          ))}
        </ul>
      </Panel>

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
          <div className="flex flex-col gap-3">
            {view.correlations.map((corr) => (
              <div
                key={corr.request_id}
                className="flex flex-col gap-2 rounded-[10px] border border-border p-3"
              >
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-mono text-xs">{corr.request_id}</span>
                  <Tag tone="neutral">{corr.client}</Tag>
                  <Tag tone="neutral">{corr.route}</Tag>
                  <span className="font-medium">
                    {corr.provider_name ?? corr.provider_id ?? "—"}
                  </span>
                  <span className="flex-1" />
                  {corr.local_bypass ? (
                    <Tag tone="neutral">{t("net.ai.local")}</Tag>
                  ) : corr.gateway_controlled ? (
                    <Tag tone="live">{t("net.ai.controlled")}</Tag>
                  ) : (
                    <Tag tone="warn">{t("net.ai.uncontrolled")}</Tag>
                  )}
                </div>
                <div className="grid gap-1 text-xs text-text-secondary sm:grid-cols-2">
                  <span>
                    hosts:{" "}
                    <span className="font-mono">
                      {corr.provider_hosts.join(", ") || "—"}
                    </span>
                  </span>
                  <span>
                    {formatTime(corr.started_at_ms)} →{" "}
                    {formatTime(corr.ended_at_ms)}
                  </span>
                  <span>evidence: /network/connections?q={corr.evidence}</span>
                </div>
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
                        <span className="font-mono">
                          #{link.connection_id} {link.target_host}:
                          {link.target_port}
                        </span>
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
            ))}
          </div>
        )}
      </Panel>
    </div>
  );
}
