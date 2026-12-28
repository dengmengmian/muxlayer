import { useEffect, useMemo, useState, useRef, useLayoutEffect } from "react";
import { Link, useLocation, useSearchParams } from "react-router-dom";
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
  useLocalize,
  useResource,
  useSubmit,
} from "./shared";

const loadConnections = () => networkApi.connectionsView();

type Tab = "all" | "controlled" | "observed" | "history";

type SourceFilter =
  | "all"
  | "ai"
  | "transparent"
  | "tun"
  | "mixed"
  | "system_proxy"
  | "explicit";

function ingressKey(ingress: string): string {
  if (ingress === "transparent" || ingress.startsWith("transparent"))
    return "transparent";
  if (ingress === "tun" || ingress.startsWith("tun")) return "tun";
  // The main mixed listener carries both explicit env-proxy and system-proxy
  // traffic; per-connection origin cannot be distinguished there, so label it
  // honestly instead of claiming "system proxy" for explicit clients.
  if (ingress === "mixed") return "mixed";
  if (ingress === "system_proxy" || ingress === "system") return "system_proxy";
  if (ingress === "app" || ingress.startsWith("app:") || ingress === "explicit")
    return "explicit";
  return ingress;
}

function matchesSourceFilter(
  ingress: string,
  filter: SourceFilter,
  policy?: string | null
): boolean {
  if (filter === "ai") return policy === "ai_gateway";
  switch (filter) {
    case "all":
      return true;
    case "transparent":
      return ingressKey(ingress) === "transparent";
    case "tun":
      return ingressKey(ingress) === "tun";
    case "mixed":
      return ingressKey(ingress) === "mixed";
    case "system_proxy":
      return ingressKey(ingress) === "system_proxy" && ingress !== "system";
    case "explicit":
      return ingressKey(ingress) === "explicit";
  }
}

function protocolLabel(protocol: string): string {
  switch (protocol) {
    case "transparent_tcp":
      return "Transparent Proxy · TCP";
    case "transparent_udp":
      return "Transparent Proxy · UDP";
    case "tun_tcp":
      return "TUN · TCP";
    case "tun_udp":
      return "TUN · UDP";
    case "socks5_udp":
      return "SOCKS5 UDP";
    case "http_connect":
      return "HTTP CONNECT";
    case "http":
      return "HTTP";
    case "socks5":
      return "SOCKS5";
    default:
      return protocol.toUpperCase();
  }
}

function statusKey(status: string): string {
  switch (status) {
    case "connecting":
      return "connecting";
    case "active":
      return "active";
    case "closed":
      return "closed";
    case "failed":
      return "failed";
    case "rejected":
      return "rejected";
    default:
      return status;
  }
}

function statusTone(status: string): Tone {
  if (status === "active" || status === "connecting") return "live";
  if (status === "failed" || status === "rejected") return "bad";
  return "neutral";
}

function isOpenGateway(conn: GatewayConnection): boolean {
  return conn.status === "active" || conn.status === "connecting";
}

export interface ConnectionViewState {
  view: Tab;
  sourceFilter: SourceFilter;
  query: string;
  selectedKey: string | null;
  scrollTop: number;
}

export function Connections({
  history,
}: {
  history: Map<string, ConnectionViewState>;
}) {
  const { t } = useI18n();
  const localize = useLocalize();
  const res = useResource(loadConnections, 2000);
  const submit = useSubmit();
  const [searchParams, setSearchParams] = useSearchParams();
  const pid = searchParams.get("pid");
  const app = searchParams.get("app");
  const connection = searchParams.get("connection");
  const linked = pid !== null || app !== null || connection !== null;
  const { key } = useLocation();
  const [saved] = useState(() => history.get(key));
  const scroll = useRef<HTMLDivElement>(null);
  const [view, setView] = useState<Tab>(saved?.view ?? "all");
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>(
    saved?.sourceFilter ?? "all"
  );
  const [query, setQuery] = useState(
    () => saved?.query ?? searchParams.get("q") ?? ""
  );
  const [selectedKey, setSelectedKey] = useState<string | null>(() =>
    saved ? saved.selectedKey : connection ? `g:${connection}` : null
  );
  const CONNECTION_WINDOW_STEP = 200;
  const [visibleLimit, setVisibleLimit] = useState(CONNECTION_WINDOW_STEP);
  useEffect(() => {
    setVisibleLimit(CONNECTION_WINDOW_STEP);
  }, [view, sourceFilter, query, linked]);

  const data = res.data;
  const loaded = Boolean(data);
  useLayoutEffect(() => {
    if (loaded && scroll.current && saved)
      scroll.current.scrollTop = saved.scrollTop;
  }, [loaded, saved]);
  useLayoutEffect(() => {
    if (!loaded) return;
    const container = scroll.current;
    return () => {
      history.set(key, {
        view,
        sourceFilter,
        query,
        selectedKey,
        scrollTop: container?.scrollTop ?? 0,
      });
      if (history.size > 12) history.delete(history.keys().next().value!);
    };
  }, [history, key, loaded, view, sourceFilter, query, selectedKey]);
  const gatewayRows = useMemo(
    () =>
      (data?.gateway.connections ?? []).filter(
        (conn) =>
          (connection === null || String(conn.id) === connection) &&
          (pid === null || conn.process_pid?.toString() === pid) &&
          (app === null || conn.app_key === app)
      ),
    [data, connection, pid, app]
  );
  const systemRows = useMemo(
    () =>
      (data?.system.connections ?? []).filter(
        (conn) =>
          connection === null &&
          (pid === null || conn.pid?.toString() === pid) &&
          (app === null || conn.app_key === app) &&
          conn.state !== "LISTEN" &&
          conn.remote_addr !== "*"
      ),
    [data, connection, pid, app]
  );
  const sourceGatewayRows = useMemo(
    () =>
      gatewayRows.filter((conn) =>
        matchesSourceFilter(conn.ingress, sourceFilter, conn.app_policy_id)
      ),
    [gatewayRows, sourceFilter]
  );
  const openGateway = useMemo(
    () => sourceGatewayRows.filter(isOpenGateway),
    [sourceGatewayRows]
  );
  const historyGateway = useMemo(
    () => sourceGatewayRows.filter((conn) => !isOpenGateway(conn)),
    [sourceGatewayRows]
  );
  const gatewayFailures = useMemo(() => {
    // Standalone failures do not carry a connection, app or process identity.
    if (linked) return [];
    const rows = data?.gateway.failures ?? [];
    if (sourceFilter === "all") {
      return rows;
    }
    return rows.filter((failure) =>
      matchesSourceFilter(failure.ingress, sourceFilter)
    );
  }, [data, sourceFilter, linked]);

  const filteredGateway = (rows: GatewayConnection[]) => {
    const q = query.trim().toLowerCase();
    if (!q) return rows;
    return rows.filter((conn) =>
      [
        conn.target_host,
        conn.target_port,
        conn.app_name,
        conn.process_name,
        conn.process_pid,
        conn.executable_path,
        conn.app_policy_label,
        conn.app_key,
        conn.rule_label,
        conn.outbound_label,
        conn.ingress,
      ]
        .filter((part) => part !== undefined && part !== null)
        .some((part) => String(part).toLowerCase().includes(q))
    );
  };
  const filteredFailures = (rows: typeof gatewayFailures) => {
    const q = query.trim().toLowerCase();
    if (!q) return rows;
    return rows.filter((failure) =>
      [
        failure.target_host,
        String(failure.target_port),
        failure.app_name,
        failure.ingress,
        failure.rule_label,
        failure.outbound_label,
        failure.category,
        failure.message,
        failure.code,
      ]
        .filter((part) => part !== undefined && part !== null)
        .some((part) => String(part).toLowerCase().includes(q))
    );
  };
  const filteredSystem = (rows: ObservedConnection[]) => {
    const q = query.trim().toLowerCase();
    if (!q) return rows;
    return rows.filter((conn) =>
      [
        conn.remote_addr,
        conn.remote_port,
        conn.process_name,
        conn.app_label,
        conn.app_key,
        conn.domain,
        conn.pid,
      ]
        .filter((part) => part !== undefined && part !== null)
        .some((part) => String(part).toLowerCase().includes(q))
    );
  };

  if (res.loading && !data) return <Loading />;
  if (!data)
    return (
      <LoadFailed
        title={t("net.load_failed")}
        message={res.error ?? ""}
        busy={res.busy}
        onRetry={() => void res.refresh()}
      />
    );
  const stats = data.gateway.stats;
  const clearSelection = () => setSelectedKey(null);
  const queryActive = linked || query.trim().length > 0;
  const active = filteredGateway(openGateway);
  const closed = filteredGateway(historyGateway);
  const observed = filteredSystem(systemRows);
  const allObserved = sourceFilter === "all" ? observed : [];
  const failures = filteredFailures(gatewayFailures);
  const allGateway =
    queryActive || sourceFilter === "ai" ? [...active, ...closed] : active;
  const tabOptions: (readonly [Tab, string])[] = [
    [
      "all",
      `${t("net.connections.tab.all")} ${allGateway.length + allObserved.length + failures.length}`,
    ],
    ["controlled", `${t("net.connections.tab.controlled")} ${active.length}`],
    ["observed", `${t("net.connections.tab.observed")} ${observed.length}`],
    [
      "history",
      `${t("net.connections.tab.history")} ${closed.length + failures.length}`,
    ],
  ];
  const gatewayInView =
    view === "all"
      ? allGateway
      : view === "controlled"
        ? active
        : view === "history"
          ? closed
          : [];
  const systemInView =
    view === "all" ? allObserved : view === "observed" ? observed : [];
  const failuresInView = view === "all" || view === "history" ? failures : [];
  const gatewaySlice = gatewayInView.slice(0, visibleLimit);
  const remainingWindow = Math.max(0, visibleLimit - gatewaySlice.length);
  const systemSlice = systemInView.slice(0, remainingWindow);
  const visibleConnections = gatewaySlice.length + systemSlice.length;
  const totalConnections = gatewayInView.length + systemInView.length;

  const selectedGateway = selectedKey?.startsWith("g:")
    ? (gatewayRows.find((conn) => `g:${conn.id}` === selectedKey) ?? null)
    : null;
  const selectedObserved = selectedKey?.startsWith("s:")
    ? (systemInView.find((conn) => `s:${conn.id}` === selectedKey) ?? null)
    : null;

  const renderGatewayRow = (conn: GatewayConnection, history = false) => (
    <tr
      key={`g:${conn.id}`}
      className={`cursor-pointer border-t border-border hover:bg-hover ${
        selectedKey === `g:${conn.id}` ? "bg-selected" : ""
      }`}
      tabIndex={0}
      onKeyDown={(e) => {
        if (e.target === e.currentTarget && e.key === "Enter")
          e.currentTarget.click();
      }}
      onClick={() => setSelectedKey(`g:${conn.id}`)}
    >
      <td className="max-w-[150px] px-2 py-1.5">
        <span className="block truncate">
          {conn.app_policy_label ?? conn.app_name ?? t("net.unknown")}
        </span>
        {conn.app_policy_label && conn.app_name && (
          <span className="block truncate text-[11px] text-text-muted">
            {conn.app_name}
          </span>
        )}
      </td>
      <td className="max-w-[190px] truncate px-2 py-1.5 font-mono text-xs">
        <span className="block truncate">
          {conn.domain ?? conn.target_host}:{conn.target_port}
        </span>
      </td>
      <td className="max-w-[110px] truncate px-2 py-1.5 text-xs">
        {conn.outbound_label ?? t("net.connections.exit_unknown")}
      </td>
      <td className="whitespace-nowrap px-2 py-1.5">
        <span className="block text-xs tabular-nums">
          ↑ {formatBytes(conn.upload_bytes)} ↓{" "}
          {formatBytes(conn.download_bytes)}
        </span>
        <span className="mr-2 text-xs text-text-secondary">
          {formatTime(conn.started_at_ms)}
        </span>
        <Tag tone={statusTone(conn.status)}>
          {t(`net.connections.status.${statusKey(conn.status)}`, conn.status)}
        </Tag>
      </td>
      <td className="whitespace-nowrap px-2 py-1.5 text-xs text-text-secondary">
        <Tag tone={history ? "neutral" : "live"}>
          {t(
            `net.connections.ingress.${ingressKey(conn.ingress)}`,
            t("net.connections.gateway_origin")
          )}
        </Tag>
      </td>
      <td
        className="px-2 py-1.5 text-right whitespace-nowrap"
        onClick={(event) => event.stopPropagation()}
      >
        {conn.disconnectable ? (
          <Button
            kind="ghost"
            busy={submit.busy}
            onClick={() =>
              void submit
                .run(
                  () => networkApi.disconnectConnection(conn.id),
                  t("net.connections.disconnect")
                )
                .then(() => res.refreshSilent())
            }
          >
            {t("net.connections.disconnect")}
          </Button>
        ) : null}
      </td>
    </tr>
  );

  const renderObservedRow = (conn: ObservedConnection) => (
    <tr
      key={`s:${conn.id}`}
      className={`cursor-pointer border-t border-border hover:bg-hover ${
        selectedKey === `s:${conn.id}` ? "bg-selected" : ""
      }`}
      tabIndex={0}
      onKeyDown={(e) => {
        if (e.key === "Enter") e.currentTarget.click();
      }}
      onClick={() => setSelectedKey(`s:${conn.id}`)}
    >
      <td className="max-w-[150px] px-2 py-1.5">
        <span className="block truncate">
          {conn.app_label ?? conn.process_name ?? t("net.unknown")}
        </span>
      </td>
      <td className="max-w-[190px] px-2 py-1.5">
        <span className="block truncate font-mono text-xs">
          {conn.remote_addr}:{conn.remote_port}
        </span>
        <span className="block truncate text-[11px] text-text-muted">
          {conn.domain
            ? conn.domain
            : conn.domain_evidence === "dns_cache_ambiguous"
              ? t("net.connections.domain_shared")
              : t("net.connections.domain_unknown")}
        </span>
      </td>
      <td
        className="max-w-[110px] truncate px-2 py-1.5 text-xs"
        title={t("net.connections.observed_exit_note")}
      >
        <span className="block truncate">
          {conn.exit_label
            ? localize(conn.exit_label)
            : t("net.connections.exit_unknown")}
        </span>
      </td>
      <td className="whitespace-nowrap px-2 py-1.5 text-xs">
        <span className="block text-xs">
          {conn.upload_bytes || conn.download_bytes
            ? "↑ " +
              formatBytes(conn.upload_bytes) +
              " ↓ " +
              formatBytes(conn.download_bytes)
            : "—"}
        </span>
        <span className="text-xs text-text-secondary">
          {conn.started_at_ms ? formatTime(conn.started_at_ms) : "—"}
        </span>
        <span className="block text-[11px] text-text-muted">{conn.state}</span>
      </td>
      <td className="whitespace-nowrap px-2 py-1.5 text-xs text-text-secondary">
        <Tag>{t("net.connections.system_origin")}</Tag>
      </td>
      <td className="px-2 py-1.5" />
    </tr>
  );

  const renderFailures = () =>
    failuresInView.length === 0 ? null : (
      <div className="flex flex-col gap-1.5 border-t border-border p-3">
        <h3 className="text-xs font-medium text-text-secondary">
          {t("net.connections.failed")}
        </h3>
        {failuresInView.map((failure) => (
          <div
            key={failure.id}
            className="flex flex-wrap items-center gap-2 rounded-md bg-error-soft px-2.5 py-1.5 text-xs"
          >
            <Tag tone="bad">
              {t(
                `net.connections.failure.${failure.category}`,
                failure.category
              )}
            </Tag>
            <Tag>
              {t(`net.connections.ingress.${ingressKey(failure.ingress)}`)}
            </Tag>
            <span className="font-mono">
              {failure.target_host}:{failure.target_port}
            </span>
            {failure.app_name && (
              <span className="text-text-muted">{failure.app_name}</span>
            )}
            {failure.outbound_label && (
              <span className="text-text-muted">
                → {failure.outbound_label}
              </span>
            )}
            <span className="min-w-0 flex-1 truncate">
              {localize(failure.message ?? failure.code ?? "")}
            </span>
            <span className="text-text-muted">{formatTime(failure.at_ms)}</span>
          </div>
        ))}
      </div>
    );

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <Segmented
          label={t("net.tab.connections")}
          value={view}
          options={tabOptions}
          onChange={(next) => {
            setView(next);
            if (next === "observed") setSourceFilter("all");
            clearSelection();
          }}
        />
        {view !== "observed" && (
          <select
            aria-label={t("net.connections.source_filter")}
            className="form-input h-8 w-[150px]! py-1 text-xs"
            value={sourceFilter}
            onChange={(event) => {
              setSourceFilter(event.target.value as SourceFilter);
              clearSelection();
            }}
          >
            <option value="all">
              {t("net.connections.source_filter.all")}
            </option>
            <option value="ai">{t("net.home.ai")}</option>
            <option value="transparent">
              {t("net.connections.source_filter.transparent")}
            </option>
            <option value="tun">
              {t("net.connections.source_filter.tun")}
            </option>
            <option value="mixed">
              {t("net.connections.source_filter.mixed")}
            </option>
            <option value="system_proxy">
              {t("net.connections.source_filter.system_proxy")}
            </option>
            <option value="explicit">
              {t("net.connections.source_filter.explicit")}
            </option>
          </select>
        )}
        <div className="relative">
          <input
            aria-label={t("net.search")}
            className="form-input h-8 w-[220px] py-1 text-xs"
            placeholder={t("net.connections.filter_placeholder")}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              clearSelection();
            }}
          />
        </div>
        <span className="text-xs text-text-secondary">
          {t("net.proxy.live_traffic")} ↑ {formatBytes(stats.upload_bytes)} ↓{" "}
          {formatBytes(stats.download_bytes)}
        </span>
        <span className="flex-1" />
        <Button
          kind="ghost"
          busy={submit.busy}
          onClick={() =>
            void submit
              .run(() => networkApi.observeNow(), t("net.refresh"))
              .then(() => res.refreshSilent())
          }
        >
          {t("net.refresh")}
        </Button>
        <Link className="link text-xs" to="/network/http">
          {t("net.tab.http")}
        </Link>
      </div>
      {res.error && <Notice tone="warn">{res.error}</Notice>}

      {linked && (
        <div className="flex items-center gap-2 text-xs">
          <span className="truncate rounded-md bg-selected px-2 py-1.5">
            {[
              app,
              pid !== null ? `PID ${pid}` : null,
              connection !== null ? `#${connection}` : null,
            ]
              .filter(Boolean)
              .join(" · ")}
          </span>
          <Button
            kind="ghost"
            onClick={() => {
              const params = new URLSearchParams(searchParams);
              for (const key of ["app", "pid", "connection"])
                params.delete(key);
              setSearchParams(params, { replace: true });
              clearSelection();
            }}
          >
            {t("net.filter.clear")}
          </Button>
        </div>
      )}
      <div className="flex min-h-0 flex-1 gap-0">
        <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-3">
          <div className="surface-panel flex min-h-0 flex-1 flex-col">
            {view === "all" && (
              <>
                {gatewayInView.length === 0 &&
                systemInView.length === 0 &&
                failuresInView.length === 0 ? (
                  <Empty>{t("net.connections.empty_all")}</Empty>
                ) : (
                  <>
                    {(gatewayInView.length > 0 || systemInView.length > 0) && (
                      <div
                        ref={scroll}
                        className="surface-scroll min-h-0 flex-1 overflow-auto"
                      >
                        <table className="w-full min-w-[580px] border-collapse text-left text-[13px]">
                          <thead className="sticky top-0 z-[1] bg-card shadow-hairline">
                            <tr className="text-xs text-text-secondary">
                              <th className="px-2 py-2 font-medium">
                                {t("net.connections.app")}
                              </th>
                              <th className="px-2 py-2 font-medium">
                                {t("net.connections.target")}
                              </th>
                              <th className="px-2 py-2 font-medium">
                                {t("net.connections.outbound")}
                              </th>
                              <th className="px-2 py-2 font-medium">
                                {t("net.connections.trafficTime")}
                              </th>
                              <th className="px-2 py-2 font-medium">
                                {t("net.connections.source_col")}
                              </th>
                              <th className="px-3 py-2" />
                            </tr>
                          </thead>
                          <tbody>
                            {gatewaySlice.map((conn) =>
                              renderGatewayRow(conn, !isOpenGateway(conn))
                            )}
                            {systemSlice.map(renderObservedRow)}
                          </tbody>
                        </table>
                      </div>
                    )}
                    {renderFailures()}
                  </>
                )}
              </>
            )}
            {view === "controlled" && (
              <div
                ref={scroll}
                className="surface-scroll min-h-0 flex-1 overflow-auto"
              >
                {gatewayInView.length === 0 ? (
                  <Empty>{t("net.connections.empty_gateway")}</Empty>
                ) : (
                  <table className="w-full min-w-[580px] border-collapse text-left text-[13px]">
                    <thead className="sticky top-0 z-[1] bg-card shadow-hairline">
                      <tr className="text-xs text-text-secondary">
                        <th className="px-2 py-2 font-medium">
                          {t("net.connections.app")}
                        </th>
                        <th className="px-2 py-2 font-medium">
                          {t("net.connections.target")}
                        </th>
                        <th className="px-2 py-2 font-medium">
                          {t("net.connections.outbound")}
                        </th>
                        <th className="px-2 py-2 font-medium">
                          {t("net.connections.trafficTime")}
                        </th>
                        <th className="px-2 py-2 font-medium">
                          {t("net.connections.source_col")}
                        </th>
                        <th className="px-3 py-2" />
                      </tr>
                    </thead>
                    <tbody>
                      {gatewaySlice.map((conn) =>
                        renderGatewayRow(conn, false)
                      )}
                    </tbody>
                  </table>
                )}
              </div>
            )}
            {view === "observed" && (
              <div
                ref={scroll}
                className="surface-scroll min-h-0 flex-1 overflow-auto"
              >
                {systemInView.length === 0 ? (
                  <Empty>{t("net.connections.empty_system")}</Empty>
                ) : (
                  <table className="w-full min-w-[580px] border-collapse text-left text-[13px]">
                    <thead className="sticky top-0 z-[1] bg-card shadow-hairline">
                      <tr className="text-xs text-text-secondary">
                        <th className="px-2 py-2 font-medium">
                          {t("net.connections.app")}
                        </th>
                        <th className="px-2 py-2 font-medium">
                          {t("net.connections.target")}
                        </th>
                        <th className="px-2 py-2 font-medium">
                          {t("net.connections.outbound")}
                        </th>
                        <th className="px-2 py-2 font-medium">
                          {t("net.connections.trafficTime")}
                        </th>
                        <th className="px-2 py-2 font-medium">
                          {t("net.connections.source_col")}
                        </th>
                        <th className="px-3 py-2" />
                      </tr>
                    </thead>
                    <tbody>{systemSlice.map(renderObservedRow)}</tbody>
                  </table>
                )}
              </div>
            )}
            {view === "history" && (
              <div
                ref={scroll}
                className="surface-scroll min-h-0 flex-1 overflow-auto"
              >
                {gatewayInView.length === 0 && failuresInView.length === 0 ? (
                  <Empty>{t("net.connections.empty_history")}</Empty>
                ) : (
                  <>
                    {gatewayInView.length > 0 && (
                      <table className="w-full min-w-[580px] border-collapse text-left text-[13px]">
                        <thead className="sticky top-0 z-[1] bg-card shadow-hairline">
                          <tr className="text-xs text-text-secondary">
                            <th className="px-2 py-2 font-medium">
                              {t("net.connections.app")}
                            </th>
                            <th className="px-2 py-2 font-medium">
                              {t("net.connections.target")}
                            </th>
                            <th className="px-2 py-2 font-medium">
                              {t("net.connections.outbound")}
                            </th>
                            <th className="px-2 py-2 font-medium">
                              {t("net.connections.trafficTime")}
                            </th>
                            <th className="px-2 py-2 font-medium">
                              {t("net.connections.source_col")}
                            </th>
                            <th className="px-3 py-2" />
                          </tr>
                        </thead>
                        <tbody>
                          {gatewaySlice.map((conn) =>
                            renderGatewayRow(conn, true)
                          )}
                        </tbody>
                      </table>
                    )}
                    {renderFailures()}
                  </>
                )}
              </div>
            )}
          </div>
          {totalConnections > visibleConnections && (
            <div className="flex justify-center">
              <Button
                onClick={() =>
                  setVisibleLimit((limit) => limit + CONNECTION_WINDOW_STEP)
                }
              >
                {t("net.list.show_more", {
                  shown: visibleConnections,
                  total: totalConnections,
                })}
              </Button>
            </div>
          )}
          <div className="flex flex-wrap items-center gap-3 text-[11px] text-text-muted">
            <span>
              {t("net.connections.sample", {
                time: formatTime(data.sampled_at_ms),
              })}
            </span>
            {data.limitations.length > 0 && (
              <details className="min-w-0">
                <summary className="cursor-pointer">
                  {t("net.connections.limitations_toggle", {
                    n: data.limitations.length,
                  })}
                </summary>
                <ul className="mt-1 flex flex-col gap-0.5">
                  {data.limitations.map((item, index) => (
                    <li key={index}>· {localize(item)}</li>
                  ))}
                </ul>
              </details>
            )}
          </div>
        </div>

        {selectedGateway && (
          <Inspector
            title={t("net.connections.detail")}
            subtitle={`#${selectedGateway.id} · ${t(
              `net.connections.status.${statusKey(selectedGateway.status)}`,
              selectedGateway.status
            )}`}
            onClose={clearSelection}
          >
            <InspectorSection title={t("net.connections.app")}>
              <KeyValue label={t("net.connections.app")}>
                {selectedGateway.app_policy_label ??
                  selectedGateway.app_name ??
                  t("net.unknown")}
              </KeyValue>
              {selectedGateway.process_name && (
                <KeyValue label={t("net.connections.process")}>
                  {selectedGateway.process_name}
                  {selectedGateway.process_pid != null
                    ? ` · PID ${selectedGateway.process_pid}`
                    : ""}
                </KeyValue>
              )}
              {!selectedGateway.process_name &&
                selectedGateway.process_pid != null && (
                  <KeyValue label={t("net.connections.process")} mono>
                    PID {selectedGateway.process_pid}
                  </KeyValue>
                )}
              {selectedGateway.executable_path && (
                <KeyValue label={t("net.connections.executable")} mono>
                  {selectedGateway.executable_path}
                </KeyValue>
              )}
              <KeyValue label={t("net.connections.ingress")} mono>
                {t(
                  `net.connections.ingress.${ingressKey(selectedGateway.ingress)}`,
                  selectedGateway.ingress
                )}{" "}
                · {selectedGateway.ingress}
              </KeyValue>
              {selectedGateway.app_key && (
                <KeyValue label={t("net.apps.identity")} mono>
                  {selectedGateway.app_key}
                </KeyValue>
              )}
              {selectedGateway.process_pid != null && (
                <Link
                  to={`/network/processes?pid=${selectedGateway.process_pid}`}
                  className="link text-xs"
                >
                  {t("net.connections.jump_process")} →
                </Link>
              )}
              {selectedGateway.app_key &&
                selectedGateway.app_policy_id !== "ai_gateway" && (
                  <Link
                    to={`/network/apps?app=${encodeURIComponent(selectedGateway.app_key)}`}
                    className="link text-xs"
                  >
                    {t("net.connections.jump_app")} →
                  </Link>
                )}
            </InspectorSection>
            {selectedGateway.app_policy_id === "ai_gateway" && (
              <RelatedRequests
                key={selectedGateway.id}
                connection={selectedGateway}
              />
            )}
            <InspectorSection title={t("net.connections.path")}>
              <KeyValue label={t("net.connections.rule")}>
                {selectedGateway.rule_label ?? "—"}
              </KeyValue>
              <KeyValue label={t("net.connections.outbound")}>
                {selectedGateway.outbound_label ??
                  t("net.connections.exit_unknown")}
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
              {selectedGateway.rule_id === "__mode__" ? (
                <Link className="link text-xs" to="/network/proxy">
                  {t("net.proxy.mode_col")} →
                </Link>
              ) : (
                selectedGateway.rule_id &&
                !selectedGateway.rule_id.startsWith("app:") &&
                !selectedGateway.rule_id.startsWith("ai_host_") && (
                  <Link
                    to={`/network/rules?focus=${encodeURIComponent(selectedGateway.rule_id)}`}
                    className="link text-xs"
                  >
                    {t("net.connections.jump_rule")} →
                  </Link>
                )
              )}
            </InspectorSection>
            <InspectorSection title={t("net.connections.target")}>
              <KeyValue label={t("net.connections.target")} mono>
                {selectedGateway.domain ?? selectedGateway.target_host}:
                {selectedGateway.target_port}
              </KeyValue>
              {selectedGateway.domain && (
                <KeyValue label={t("net.connections.domain")} mono>
                  {selectedGateway.domain}
                </KeyValue>
              )}
              {selectedGateway.domain_evidence && (
                <KeyValue label={t("net.connections.evidence")}>
                  {t(
                    `net.connections.evidence.${selectedGateway.domain_evidence}`,
                    selectedGateway.domain_evidence
                  )}
                </KeyValue>
              )}
              {selectedGateway.dns_path && (
                <KeyValue label={t("net.connections.dns_path")} mono>
                  {selectedGateway.dns_path}
                </KeyValue>
              )}
              <KeyValue label={t("net.connections.state")}>
                {protocolLabel(selectedGateway.protocol)} /{" "}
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
            {(selectedGateway.detail || selectedGateway.failure) && (
              <InspectorSection title={t("net.http.notes")}>
                {selectedGateway.detail && (
                  <p className="text-xs text-text-secondary">
                    {localize(selectedGateway.detail)}
                  </p>
                )}
                {selectedGateway.failure && (
                  <Notice tone="bad">
                    {t(
                      `net.connections.failure.${selectedGateway.failure.category}`,
                      selectedGateway.failure.category
                    )}
                    {selectedGateway.failure.message
                      ? `: ${localize(selectedGateway.failure.message)}`
                      : ""}
                  </Notice>
                )}
              </InspectorSection>
            )}
            {selectedGateway.disconnectable && (
              <InspectorSection>
                <Button
                  busy={submit.busy}
                  onClick={() =>
                    void submit
                      .run(
                        () =>
                          networkApi.disconnectConnection(selectedGateway.id),
                        t("net.connections.disconnect")
                      )
                      .then(() => res.refreshSilent())
                  }
                >
                  {t("net.connections.disconnect")}
                </Button>
              </InspectorSection>
            )}
          </Inspector>
        )}

        {selectedObserved && (
          <Inspector
            title={t("net.connections.detail")}
            subtitle={selectedObserved.transport.toUpperCase()}
            onClose={clearSelection}
          >
            <Notice tone="neutral">
              {localize(selectedObserved.control_reason) ||
                t("net.connections.observed_only_reason")}
            </Notice>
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
                <KeyValue label={t("net.connections.ingress")} mono>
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
              <div className="flex flex-wrap gap-3">
                {selectedObserved.pid && (
                  <Link
                    to={`/network/processes?pid=${selectedObserved.pid}`}
                    className="link text-xs"
                  >
                    {t("net.connections.jump_process")} →
                  </Link>
                )}
                {selectedObserved.app_key && (
                  <Link
                    to={`/network/apps?app=${encodeURIComponent(selectedObserved.app_key)}`}
                    className="link text-xs"
                  >
                    {t("net.connections.jump_app")} →
                  </Link>
                )}
              </div>
            </InspectorSection>
            <InspectorSection title={t("net.connections.domain")}>
              <KeyValue label={t("net.connections.domain")}>
                {selectedObserved.domain ??
                  (selectedObserved.domain_evidence === "dns_cache_ambiguous"
                    ? t("net.connections.domain_shared")
                    : t("net.connections.domain_unknown"))}
              </KeyValue>
              <KeyValue label={t("net.connections.evidence")}>
                {t(
                  `net.connections.evidence.${selectedObserved.domain_evidence}`,
                  selectedObserved.domain_evidence
                )}
              </KeyValue>
              <KeyValue label={t("net.connections.outbound")}>
                {selectedObserved.exit_label
                  ? localize(selectedObserved.exit_label)
                  : t("net.connections.exit_unknown")}
              </KeyValue>
              <span className="text-[11px] text-text-muted">
                {t("net.connections.observed_exit_note")}
              </span>
            </InspectorSection>
            <InspectorSection title={t("net.connections.bytes")}>
              <KeyValue label={t("net.overview.up")}>
                {formatBytes(selectedObserved.upload_bytes)}
              </KeyValue>
              <KeyValue label={t("net.overview.down")}>
                {formatBytes(selectedObserved.download_bytes)}
              </KeyValue>
              <KeyValue label={t("net.processes.started")}>
                {selectedObserved.started_at_ms
                  ? formatTime(selectedObserved.started_at_ms)
                  : "—"}
              </KeyValue>
              {selectedObserved.failure && (
                <Notice tone="warn">
                  {localize(selectedObserved.failure)}
                </Notice>
              )}
            </InspectorSection>
          </Inspector>
        )}
      </div>
    </div>
  );
}

function RelatedRequests({ connection }: { connection: GatewayConnection }) {
  const { t } = useI18n();
  const res = useResource(networkApi.aiView, 3000);
  const requests = res.data?.correlations.filter((request) =>
    request.connections.some(
      (link) =>
        link.connection_id === connection.id &&
        link.target_host === connection.target_host &&
        link.target_port === connection.target_port
    )
  );
  return (
    <InspectorSection title={t("net.home.ai")}>
      {res.error ? (
        <Notice tone="warn">{res.error}</Notice>
      ) : !requests ? (
        <Loading />
      ) : requests.length === 0 ? (
        <p>{t("net.ai.no_requests")}</p>
      ) : (
        <>
          <p className="text-xs text-text-secondary">{t("net.ai.caution")}</p>
          {requests.map((request) => (
            <Link
              key={request.request_id}
              className="link block break-all text-xs"
              to={`/requests?request=${encodeURIComponent(request.request_id)}`}
            >
              {request.request_id} · {request.model ?? request.provider_name} →
            </Link>
          ))}
        </>
      )}
    </InspectorSection>
  );
}
