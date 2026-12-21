import { useMemo, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import {
  Button,
  Inspector,
  InspectorSection,
  LoadFailed,
  Loading,
  Notice,
  Segmented,
  Tag,
  type Tone,
} from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import type { GatewayConnection, ObservedConnection } from "@/types/network";
import {
  Empty,
  formatBytes,
  formatDuration,
  formatTime,
  KeyValue,
  Panel,
  useResource,
  useSubmit,
} from "./shared";

const loadConnections = () => networkApi.connectionsView();

function stateTone(status: string): Tone {
  if (status === "active" || status === "connecting") return "live";
  if (status === "failed") return "bad";
  return "neutral";
}

function transportTag(origin: string): { tone: Tone; key: string } {
  return origin === "gateway"
    ? { tone: "live", key: "net.connections.gateway_origin" }
    : { tone: "neutral", key: "net.connections.system_origin" };
}

export function Connections() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const res = useResource(loadConnections, 2000);
  const submit = useSubmit();
  const [view, setView] = useState<"gateway" | "system">("gateway");
  const [searchParams] = useSearchParams();
  const [query, setQuery] = useState(() => searchParams.get("q") ?? "");
  const [selectedGateway, setSelectedGateway] =
    useState<GatewayConnection | null>(null);
  const [selectedObserved, setSelectedObserved] =
    useState<ObservedConnection | null>(null);

  const gatewayRows = useMemo(() => {
    if (!res.data) return [];
    const q = query.trim().toLowerCase();
    return res.data.gateway.connections.filter((c) => {
      if (!q) return true;
      return [
        c.target_host,
        c.app_name,
        c.app_policy_label,
        c.rule_label,
        c.outbound_label,
        String(c.target_port),
      ]
        .filter(Boolean)
        .some((part) => String(part).toLowerCase().includes(q));
    });
  }, [res.data, query]);

  const observedRows = useMemo(() => {
    if (!res.data) return [];
    const q = query.trim().toLowerCase();
    return res.data.system.connections.filter((c) => {
      if (c.state === "LISTEN") return false;
      if (!q) return true;
      return [
        c.remote_addr,
        String(c.remote_port),
        c.process_name,
        c.app_label,
        c.domain,
        String(c.pid ?? ""),
      ]
        .filter(Boolean)
        .some((part) => String(part).toLowerCase().includes(q));
    });
  }, [res.data, query]);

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
  const data = res.data;
  const stats = data.gateway.stats;

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4">
      <div className="flex flex-wrap items-center gap-2">
        <Segmented
          label={t("net.connections.gateway")}
          value={view}
          options={[
            [
              "gateway",
              `${t("net.connections.gateway")} ${data.gateway.connections.length}`,
            ],
            [
              "system",
              `${t("net.connections.system")} ${data.system.connections.filter((c) => c.state !== "LISTEN").length}`,
            ],
          ]}
          onChange={(next) => {
            setView(next);
            setSelectedGateway(null);
            setSelectedObserved(null);
          }}
        />
        <input
          aria-label={t("net.search")}
          className="form-input h-8 max-w-[260px] py-1"
          placeholder={t("net.connections.filter_placeholder")}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <Button kind="ghost" onClick={() => navigate("/network/http")}>
          {t("net.connections.http")}
        </Button>
        <span className="flex-1" />
        <span className="text-xs text-text-secondary">
          {t("net.overview.up")} {formatBytes(stats.upload_bytes)} /{" "}
          {t("net.overview.down")} {formatBytes(stats.download_bytes)}
        </span>
      </div>
      {res.error && <Notice tone="warn">{res.error}</Notice>}

      <div className="flex min-h-0 flex-1 gap-0">
        <div className="flex min-w-0 flex-1 flex-col gap-3 overflow-y-auto pr-1">
          {view === "gateway" ? (
            <Panel
              title={t("net.connections.gateway")}
              hint={`${stats.active} active · ${stats.total_connections} total · ${stats.failed_connections} failed`}
            >
              {gatewayRows.length === 0 ? (
                <Empty>{t("net.connections.empty_gateway")}</Empty>
              ) : (
                <div className="overflow-x-auto">
                  <table className="w-full min-w-[680px] border-collapse text-left text-[13px]">
                    <thead>
                      <tr className="text-xs text-text-secondary">
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.state")}
                        </th>
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.target")}
                        </th>
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.app")}
                        </th>
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.rule")}
                        </th>
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.outbound")}
                        </th>
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.bytes")}
                        </th>
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.duration")}
                        </th>
                        <th className="py-1.5 text-right font-medium" />
                      </tr>
                    </thead>
                    <tbody>
                      {gatewayRows.map((conn) => (
                        <tr
                          key={conn.id}
                          className="cursor-pointer border-t border-border hover:bg-hover"
                          onClick={() => setSelectedGateway(conn)}
                        >
                          <td className="py-1.5 pr-3">
                            <Tag tone={stateTone(conn.status)}>
                              {conn.status}
                            </Tag>
                          </td>
                          <td className="max-w-[220px] truncate py-1.5 pr-3 font-mono text-xs">
                            {conn.target_host}:{conn.target_port}
                          </td>
                          <td className="py-1.5 pr-3">
                            <span>
                              {conn.app_policy_label ?? conn.app_name ?? "—"}
                            </span>
                            <span className="ml-1 text-xs text-text-muted">
                              {conn.ingress}
                            </span>
                          </td>
                          <td className="max-w-[140px] truncate py-1.5 pr-3 text-text-secondary">
                            {conn.rule_label ?? "—"}
                          </td>
                          <td className="max-w-[140px] truncate py-1.5 pr-3 text-text-secondary">
                            {conn.outbound_label ?? "—"}
                          </td>
                          <td className="py-1.5 pr-3 text-xs text-text-secondary">
                            ↑{formatBytes(conn.upload_bytes)} ↓
                            {formatBytes(conn.download_bytes)}
                          </td>
                          <td className="py-1.5 pr-3 text-xs text-text-secondary">
                            {formatDuration(conn.duration_ms)}
                          </td>
                          <td className="py-1.5 text-right">
                            {conn.disconnectable && (
                              <Button
                                kind="ghost"
                                busy={submit.busy}
                                onClick={(event) => {
                                  event.stopPropagation();
                                  void submit
                                    .run(() =>
                                      networkApi.disconnectConnection(conn.id)
                                    )
                                    .then(() => res.refreshSilent());
                                }}
                              >
                                {t("net.connections.disconnect")}
                              </Button>
                            )}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </Panel>
          ) : (
            <Panel
              title={t("net.connections.system")}
              hint={`${data.system.coverage.source} · ${formatTime(data.system.sampled_at_ms)}`}
            >
              {observedRows.length === 0 ? (
                <Empty>{t("net.connections.empty_system")}</Empty>
              ) : (
                <div className="overflow-x-auto">
                  <table className="w-full min-w-[700px] border-collapse text-left text-[13px]">
                    <thead>
                      <tr className="text-xs text-text-secondary">
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.app")}
                        </th>
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.target")}
                        </th>
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.domain")}
                        </th>
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.state")}
                        </th>
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.outbound")}
                        </th>
                        <th className="py-1.5 pr-3 font-medium">
                          {t("net.connections.bytes")}
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      {observedRows.map((conn) => (
                        <tr
                          key={conn.id}
                          className="cursor-pointer border-t border-border hover:bg-hover"
                          onClick={() => setSelectedObserved(conn)}
                        >
                          <td className="py-1.5 pr-3">
                            <div className="max-w-[180px] truncate">
                              {conn.app_label ??
                                conn.process_name ??
                                t("net.unknown")}
                            </div>
                            <div className="text-xs text-text-muted">
                              PID {conn.pid ?? "—"}
                            </div>
                          </td>
                          <td className="max-w-[190px] truncate py-1.5 pr-3 font-mono text-xs">
                            {conn.remote_addr}:{conn.remote_port}
                          </td>
                          <td className="py-1.5 pr-3">
                            {conn.domain ? (
                              <span className="truncate">{conn.domain}</span>
                            ) : (
                              <span className="text-text-muted">
                                {t("net.connections.domain_unknown")}
                              </span>
                            )}
                          </td>
                          <td className="py-1.5 pr-3 text-xs">
                            {conn.transport.toUpperCase()} · {conn.state}
                          </td>
                          <td className="py-1.5 pr-3">
                            {conn.exit_verified ? (
                              <span>{conn.exit_label}</span>
                            ) : (
                              <Tag>{t("net.connections.exit_unverified")}</Tag>
                            )}
                          </td>
                          <td className="py-1.5 pr-3 text-xs text-text-secondary">
                            ↑{formatBytes(conn.upload_bytes)} ↓
                            {formatBytes(conn.download_bytes)}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}
            </Panel>
          )}

          {view === "gateway" && data.gateway.failures.length > 0 && (
            <Panel title={t("net.connections.failed")}>
              <div className="flex flex-col gap-1.5 text-[13px]">
                {data.gateway.failures.map((failure) => (
                  <div
                    key={failure.id}
                    className="flex flex-wrap items-center gap-2 rounded-md bg-error-soft px-2.5 py-1.5"
                  >
                    <Tag tone="bad">{failure.category}</Tag>
                    <span className="font-mono text-xs">
                      {failure.target_host}:{failure.target_port}
                    </span>
                    <span className="min-w-0 flex-1 truncate text-xs">
                      {failure.message ?? failure.code ?? ""}
                    </span>
                    <span className="text-xs text-text-muted">
                      {formatTime(failure.at_ms)}
                    </span>
                  </div>
                ))}
              </div>
            </Panel>
          )}

          <Panel title={t("net.limitations")}>
            <ul className="flex flex-col gap-1 text-xs text-text-secondary">
              {data.limitations.map((item, index) => (
                <li key={index}>· {item}</li>
              ))}
            </ul>
          </Panel>
        </div>

        {view === "gateway" && selectedGateway && (
          <Inspector
            title={t("net.connections.detail")}
            subtitle={`#${selectedGateway.id} · ${selectedGateway.status}`}
            onClose={() => setSelectedGateway(null)}
          >
            <InspectorSection title={t("net.connections.target")}>
              <KeyValue label={t("net.connections.target")} mono>
                {selectedGateway.target_host}:{selectedGateway.target_port}
              </KeyValue>
              <KeyValue label={t("net.connections.domain")} mono>
                {selectedGateway.protocol.toUpperCase()} /{" "}
                {selectedGateway.network}
              </KeyValue>
              {selectedGateway.resolved_ips.length > 0 && (
                <KeyValue label="IP" mono>
                  {selectedGateway.resolved_ips.join(", ")}
                </KeyValue>
              )}
              <KeyValue label={t("net.connections.source")} mono>
                {selectedGateway.source_ip}:{selectedGateway.source_port}
              </KeyValue>
            </InspectorSection>
            <InspectorSection title={t("net.connections.app")}>
              <KeyValue label={t("net.connections.app")}>
                {selectedGateway.app_policy_label ??
                  selectedGateway.app_name ??
                  "—"}
              </KeyValue>
              <KeyValue label={t("net.connections.ingress")} mono>
                {selectedGateway.ingress}
              </KeyValue>
              {selectedGateway.app_key && (
                <KeyValue label={t("net.apps.identity")} mono>
                  {selectedGateway.app_key}
                </KeyValue>
              )}
              {selectedGateway.app_policy_id && (
                <KeyValue label={t("net.connections.app_policy")} mono>
                  {selectedGateway.app_policy_id}
                </KeyValue>
              )}
            </InspectorSection>
            <InspectorSection title={t("net.connections.outbound")}>
              <KeyValue label={t("net.connections.rule")}>
                {selectedGateway.rule_label ?? "—"}
              </KeyValue>
              <KeyValue label={t("net.connections.outbound")}>
                {selectedGateway.outbound_label ?? "—"}
                {selectedGateway.outbound_kind
                  ? ` (${selectedGateway.outbound_kind})`
                  : ""}
              </KeyValue>
              <KeyValue label={t("net.connections.duration")}>
                {formatDuration(selectedGateway.duration_ms)}
              </KeyValue>
              <KeyValue label={t("net.connections.bytes")}>
                ↑ {formatBytes(selectedGateway.upload_bytes)} · ↓{" "}
                {formatBytes(selectedGateway.download_bytes)}
              </KeyValue>
            </InspectorSection>
            {(selectedGateway.detail || selectedGateway.failure) && (
              <InspectorSection title={t("net.http.notes")}>
                {selectedGateway.detail && (
                  <p className="text-xs text-text-secondary">
                    {selectedGateway.detail}
                  </p>
                )}
                {selectedGateway.failure && (
                  <Notice tone="bad">
                    {selectedGateway.failure.category}
                    {selectedGateway.failure.message
                      ? `: ${selectedGateway.failure.message}`
                      : ""}
                  </Notice>
                )}
              </InspectorSection>
            )}
          </Inspector>
        )}

        {view === "system" && selectedObserved && (
          <Inspector
            title={t("net.connections.detail")}
            subtitle={selectedObserved.origin}
            onClose={() => setSelectedObserved(null)}
          >
            <InspectorSection title={t("net.connections.target")}>
              <KeyValue label={t("net.connections.source")} mono>
                {selectedObserved.local_addr}:{selectedObserved.local_port}
              </KeyValue>
              <KeyValue label={t("net.connections.target")} mono>
                {selectedObserved.remote_addr}:{selectedObserved.remote_port}
              </KeyValue>
              <KeyValue label={t("net.connections.state")}>
                {selectedObserved.family} ·{" "}
                {selectedObserved.transport.toUpperCase()} ·{" "}
                {selectedObserved.state}
              </KeyValue>
              {selectedObserved.interface && (
                <KeyValue label="interface" mono>
                  {selectedObserved.interface}
                </KeyValue>
              )}
            </InspectorSection>
            <InspectorSection title={t("net.connections.app")}>
              <KeyValue label={t("net.connections.app")}>
                {selectedObserved.app_label ??
                  selectedObserved.process_name ??
                  t("net.unknown")}
              </KeyValue>
              <KeyValue label={t("net.connections.pid")} mono>
                {selectedObserved.pid ?? "—"}
              </KeyValue>
              {selectedObserved.app_key && (
                <KeyValue label={t("net.apps.identity")} mono>
                  {selectedObserved.app_key}
                </KeyValue>
              )}
            </InspectorSection>
            <InspectorSection title={t("net.connections.domain")}>
              <KeyValue label={t("net.connections.domain")}>
                {selectedObserved.domain ?? t("net.connections.domain_unknown")}
              </KeyValue>
              <KeyValue label={t("net.connections.source")} mono>
                {selectedObserved.domain_evidence}
              </KeyValue>
              <KeyValue label={t("net.connections.exit_unverified")}>
                <Tag tone={transportTag(selectedObserved.origin).tone}>
                  {t(transportTag(selectedObserved.origin).key)}
                </Tag>
              </KeyValue>
              {selectedObserved.control_reason && (
                <p className="mt-1 text-xs text-text-muted">
                  {selectedObserved.control_reason}
                </p>
              )}
            </InspectorSection>
            <InspectorSection title={t("net.connections.bytes")}>
              <KeyValue label={t("net.overview.up")}>
                {formatBytes(selectedObserved.upload_bytes)}
              </KeyValue>
              <KeyValue label={t("net.overview.down")}>
                {formatBytes(selectedObserved.download_bytes)}
              </KeyValue>
              <KeyValue label={t("net.connections.duration")}>
                {selectedObserved.started_at_ms
                  ? formatTime(selectedObserved.started_at_ms)
                  : "—"}
              </KeyValue>
              {selectedObserved.failure && (
                <Notice tone="warn">{selectedObserved.failure}</Notice>
              )}
            </InspectorSection>
          </Inspector>
        )}
      </div>
    </div>
  );
}
