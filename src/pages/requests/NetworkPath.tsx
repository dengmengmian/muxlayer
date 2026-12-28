import { useEffect } from "react";
import { Link } from "react-router-dom";
import { InspectorSection, Button, Tag } from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import { formatBytes, useResource } from "../network/shared";

export function NetworkPath({ requestId }: { requestId: string }) {
  const { t } = useI18n();
  const res = useResource(networkApi.aiView, 0, [requestId]);
  const match = res.data?.correlations.find(
    (item) => item.request_id === requestId
  );
  const pending = res.data?.in_flight.some(
    (item) => item.request_id === requestId
  );
  const { refreshSilent } = res;
  useEffect(() => {
    if (!pending || res.error) return;
    const timer = window.setTimeout(() => void refreshSilent(), 1500);
    return () => window.clearTimeout(timer);
  }, [pending, res.error, refreshSilent]);
  return (
    <InspectorSection flush title={t("net.ai.path")}>
      {res.error ? (
        <div className="flex items-center gap-2 text-error">
          {res.error}
          <Button onClick={() => void res.refresh()}>{t("ui.retry")}</Button>
        </div>
      ) : res.loading ? (
        <span>{t("ui.loading")}</span>
      ) : !match ? (
        <span className="text-text-secondary">
          {t(pending ? "net.ai.in_flight" : "net.ai.missing")}
        </span>
      ) : match.local_bypass ? (
        <Tag>{t("net.ai.local")}</Tag>
      ) : !match.connections.length ? (
        <div className="flex flex-wrap items-center gap-2">
          <Tag>
            {t(
              match.routing_enabled === false
                ? "net.ai.system"
                : "net.ai.uncertain"
            )}
          </Tag>
          <span className="text-xs text-text-secondary">
            {t("net.ai.no_connections")}
          </span>
        </div>
      ) : (
        <>
          <p className="text-xs text-text-secondary">{t("net.ai.caution")}</p>
          {match.connections.map((link) => (
            <div
              key={link.connection_id}
              className="flex flex-wrap items-center gap-x-3 gap-y-1 py-1 text-xs"
            >
              <Tag>{t("net.ai.candidate")}</Tag>
              <Link
                className="link break-all font-mono"
                to={`/network/connections?connection=${link.connection_id}`}
              >
                #{link.connection_id} {link.target_host}:{link.target_port}
              </Link>
              <span className="break-all">
                {t("net.connections.rule")} ·{" "}
                {link.rule_label ?? link.rule_id ?? "—"} → {t("net.ai.exit")} ·{" "}
                {link.outbound_label ?? link.outbound_id ?? "—"}
              </span>
              <span className="text-text-muted">
                ↑ {formatBytes(link.upload_bytes)} ↓{" "}
                {formatBytes(link.download_bytes)}
              </span>
            </div>
          ))}
        </>
      )}
    </InspectorSection>
  );
}
