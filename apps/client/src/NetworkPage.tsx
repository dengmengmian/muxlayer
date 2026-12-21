import { useEffect, useState } from "react";
import { api } from "./api";
import { GatewayCard } from "./GatewayCard";
import type { Dict } from "./copy";
import { errorText } from "./format";
import type {
  ConnectionTrace,
  NetworkConflict,
  NetworkInspectorView,
  NetworkInterface,
  ProxyDecision,
  ProxyDiscoveryView,
  ProxyEndpoint,
  TraceOutcome,
} from "./types";
import { Badge, Field } from "./ui";

type Notify = (message: string, tone?: "ok" | "warn" | "danger") => void;

function endpointLabel(endpoint: ProxyEndpoint | null): string {
  return endpoint ? `${endpoint.host}:${endpoint.port}` : "—";
}

function proxyLabel(decision: ProxyDecision, copy: Dict): string {
  switch (decision.kind) {
    case "direct":
      return copy.network.proxyDirect;
    case "http_connect":
      return `HTTP CONNECT ${endpointLabel(decision.endpoint)}`;
    case "socks5":
      return `SOCKS5 ${endpointLabel(decision.endpoint)}`;
    case "pac_configured":
      return "PAC";
  }
}

function severityTone(conflict: NetworkConflict): "ok" | "idle" | "warn" | "danger" {
  if (conflict.severity === "high") return "danger";
  if (conflict.severity === "medium") return "warn";
  if (conflict.severity === "low") return "idle";
  return "ok";
}

function stageLabel(outcome: TraceOutcome): string {
  return outcome.stage;
}

function interfaceAddress(entry: NetworkInterface): string {
  return entry.addresses
    .map((address) => `${address.address}/${address.prefix_len}`)
    .join(", ");
}

export function NetworkPage(props: { copy: Dict; notify: Notify }) {
  const { copy, notify } = props;
  const [view, setView] = useState<NetworkInspectorView | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [traceTarget, setTraceTarget] = useState("api.anthropic.com:443");
  const [traceMode, setTraceMode] = useState<"direct" | "environment" | "system">("direct");
  const [trace, setTrace] = useState<ConnectionTrace | null>(null);
  const [traceError, setTraceError] = useState<unknown>(null);
  const [tracing, setTracing] = useState(false);
  const [probeTarget, setProbeTarget] = useState("example.com:443");
  const [discovery, setDiscovery] = useState<ProxyDiscoveryView | null>(null);
  const [discoveryError, setDiscoveryError] = useState<unknown>(null);
  const [discovering, setDiscovering] = useState(false);

  const refresh = async () => {
    setBusy(true);
    try {
      setView(await api.inspectNetwork());
      setError(null);
    } catch (next) {
      setError(next);
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    void refresh();
  }, []);

  const runTrace = async () => {
    if (!traceTarget.trim()) return;
    setTracing(true);
    setTraceError(null);
    try {
      setTrace(await api.traceConnection(traceTarget.trim(), traceMode));
    } catch (next) {
      setTrace(null);
      setTraceError(next);
    } finally {
      setTracing(false);
    }
  };

  const runDiscovery = async () => {
    setDiscovering(true);
    setDiscoveryError(null);
    try {
      setDiscovery(await api.discoverLocalProxies(probeTarget.trim() || null));
    } catch (next) {
      setDiscovery(null);
      setDiscoveryError(next);
    } finally {
      setDiscovering(false);
    }
  };

  const snapshot = view?.snapshot ?? null;
  const conflicts = view?.conflicts ?? [];
  const ipv4Default = snapshot?.default_routes.find((route) => route.family === "v4");
  const ipv6Default = snapshot?.default_routes.find((route) => route.family === "v6");

  return (
    <div className="page">
      <div className="page-bar">
        <button type="button" className="button secondary" onClick={() => void refresh()} disabled={busy}>
          {busy ? copy.common.loading : copy.network.refresh}
        </button>
      </div>
      {error !== null && <p className="hint danger-text">{errorText(error, copy)}</p>}
      {snapshot && (
        <p className="page-lead">
          {copy.network.defaultV4} {ipv4Default?.interface ?? copy.network.unknown}
          {ipv4Default?.gateway ? ` · ${ipv4Default.gateway}` : ""}
          {" · "}
          {copy.network.systemProxy}{" "}
          {endpointLabel(snapshot.system_proxy.https ?? snapshot.system_proxy.http)}
          {" · "}
          {conflicts.length === 0
            ? copy.network.noConflicts
            : `${conflicts.length} · ${copy.network.conflicts}`}
        </p>
      )}
      {conflicts.length > 0 && (
        <div className="stack tight">
          {conflicts.map((conflict, index) => (
            <div className="network-conflict" key={`${conflict.code}-${index}`}>
              <div className="network-conflict-head">
                <Badge tone={severityTone(conflict)}>{conflict.severity}</Badge>
                <strong>{conflict.summary}</strong>
              </div>
              <details>
                <summary>{copy.network.evidence}</summary>
                <p className="hint">
                  {conflict.code} · {conflict.confidence}
                </p>
                <ul className="plain-list">
                  {conflict.evidence.map((entry) => (
                    <li className="mono" key={entry}>
                      {entry}
                    </li>
                  ))}
                </ul>
                <p className="hint">
                  {copy.network.remedy}: {conflict.remedy}
                </p>
                <p className="hint">
                  {conflict.affected.join(", ")}
                  {conflict.requires_authorization ? ` · ${copy.network.requiresAuthorization}` : ""}
                </p>
              </details>
            </div>
          ))}
        </div>
      )}

      <section className="page-block">
        <h2>{copy.network.trace}</h2>
        <div className="config-grid">
          <Field label={copy.network.traceTarget}>
            <input
              value={traceTarget}
              onChange={(event) => setTraceTarget(event.target.value)}
              placeholder="api.anthropic.com:443"
              spellCheck={false}
            />
          </Field>
          <Field label={copy.network.traceMode}>
            <select
              value={traceMode}
              onChange={(event) => setTraceMode(event.target.value as typeof traceMode)}
            >
              <option value="direct">{copy.network.traceDirect}</option>
              <option value="environment">{copy.network.traceEnvironment}</option>
              <option value="system">{copy.network.traceSystem}</option>
            </select>
          </Field>
        </div>
        <div>
          <button
            type="button"
            className="button primary"
            onClick={() => void runTrace()}
            disabled={tracing || !traceTarget.trim()}
          >
            {tracing ? copy.network.tracing : copy.network.traceRun}
          </button>
        </div>
        {traceError !== null && <p className="hint danger-text">{errorText(traceError, copy)}</p>}
        {trace && (
          <div className="trace-result">
            <div className="trace-row">
              <span>{copy.network.resolved}</span>
              <code>{trace.resolved.join(", ") || "—"}</code>
            </div>
            <div className="trace-row">
              <span>{copy.network.route}</span>
              <code>
                {trace.route
                  ? `${trace.route.detail} → ${trace.route.gateway ?? "—"} / ${trace.route.interface}`
                  : copy.network.noRoute}
              </code>
            </div>
            <div className="trace-row">
              <span>{copy.network.egress}</span>
              <code>{trace.egress_interface ?? copy.network.unknown}</code>
            </div>
            <div className="trace-row">
              <span>{copy.network.proxyDecision}</span>
              <code>{proxyLabel(trace.proxy, copy)}</code>
            </div>
            <div className="trace-row">
              <span>{copy.network.outcome}</span>
              <code>
                {trace.outcome.kind === "connected"
                  ? `${copy.network.connected} · ${trace.outcome.latency_ms} ms · ${stageLabel(trace.outcome)}`
                  : `${copy.network.failed} · ${trace.outcome.stage}: ${trace.outcome.reason}`}
              </code>
            </div>
            {trace.limitations.length > 0 && (
              <ul className="plain-list">
                {trace.limitations.map((limitation) => (
                  <li key={limitation}>{limitation}</li>
                ))}
              </ul>
            )}
          </div>
        )}
      </section>

      <details className="page-more">
        <summary>{copy.network.overview}</summary>
        {snapshot && (
          <>
            <div className="status-grid">
              <div className="status-card idle">
                <span className="status-label">{copy.network.defaultV4}</span>
                <strong>{ipv4Default?.interface ?? copy.network.unknown}</strong>
                <span className="status-detail mono">
                  {ipv4Default?.gateway ?? copy.network.noRoute}
                </span>
              </div>
              <div className="status-card idle">
                <span className="status-label">{copy.network.defaultV6}</span>
                <strong>{ipv6Default?.interface ?? copy.network.unknown}</strong>
                <span className="status-detail mono">
                  {ipv6Default?.gateway ?? copy.network.noRoute}
                </span>
              </div>
              <div className="status-card idle">
                <span className="status-label">{copy.network.systemProxy}</span>
                <strong>{endpointLabel(snapshot.system_proxy.https ?? snapshot.system_proxy.http)}</strong>
                <span className="status-detail">
                  {snapshot.system_proxy.socks ? `SOCKS ${endpointLabel(snapshot.system_proxy.socks)}` : copy.network.unknown}
                </span>
              </div>
              <div className="status-card idle">
                <span className="status-label">{copy.network.dns}</span>
                <strong>{snapshot.dns_resolvers.length}</strong>
                <span className="status-detail">
                  {snapshot.dns_resolvers[0]?.nameservers.join(", ") ?? copy.network.noData}
                </span>
              </div>
              <div className="status-card idle">
                <span className="status-label">{copy.network.interfaces}</span>
                <strong>{snapshot.interfaces.length}</strong>
                <span className="status-detail">
                  {snapshot.interfaces.filter((entry) => entry.running).length} running
                </span>
              </div>
              <div className="status-card idle">
                <span className="status-label">{copy.network.processProxy}</span>
                <strong>
                  {snapshot.process_proxy.all
                    ? endpointLabel(snapshot.process_proxy.all)
                    : snapshot.process_proxy.http
                      ? endpointLabel(snapshot.process_proxy.http)
                      : "—"}
                </strong>
                <span className="status-detail">
                  {snapshot.mesh?.control_plane_policy ?? copy.network.unknown}
                </span>
              </div>
            </div>
            {snapshot.limitations.length > 0 && (
              <details>
                <summary>{copy.network.limitations}</summary>
                <ul className="plain-list">
                  {snapshot.limitations.map((limitation) => (
                    <li key={limitation}>{limitation}</li>
                  ))}
                </ul>
              </details>
            )}
          </>
        )}
        {!snapshot && <p className="hint">{copy.network.noData}</p>}
      </details>

      <details className="page-more">
        <summary>{copy.network.providers}</summary>
        {snapshot && snapshot.vpn_providers.length > 0 ? (
          <table className="table">
            <thead>
              <tr>
                <th>Provider</th>
                <th>{copy.network.installed}</th>
                <th>{copy.network.running}</th>
                <th>PID</th>
                <th>{copy.network.ownershipUnknown}</th>
              </tr>
            </thead>
            <tbody>
              {snapshot.vpn_providers.map((provider) => (
                <tr key={provider.id}>
                  <td>
                    <strong>{provider.name}</strong>
                    {provider.notes.map((note) => (
                      <div className="hint" key={note}>
                        {note}
                      </div>
                    ))}
                  </td>
                  <td>{provider.installed ? copy.common.confirm : "—"}</td>
                  <td>
                    <Badge tone={provider.running ? "ok" : "idle"}>
                      {provider.running ? copy.network.running : copy.network.unknown}
                    </Badge>
                  </td>
                  <td className="mono">{provider.pids.join(", ") || "—"}</td>
                  <td>{provider.ownership}</td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <p className="hint">{copy.network.noData}</p>
        )}
      </details>

      <details className="page-more">
        <summary>{copy.network.proxyDiscovery}</summary>
        <div className="config-grid">
          <Field label={copy.network.probeTarget}>
            <input
              value={probeTarget}
              onChange={(event) => setProbeTarget(event.target.value)}
              placeholder="example.com:443"
              spellCheck={false}
            />
          </Field>
        </div>
        <button
          type="button"
          className="button secondary small"
          onClick={() => void runDiscovery()}
          disabled={discovering}
        >
          {discovering ? copy.network.probing : copy.network.probeRun}
        </button>
        {discoveryError !== null && (
          <p className="hint danger-text">{errorText(discoveryError, copy)}</p>
        )}
        {discovery && (
          <>
            <table className="table">
              <thead>
                <tr>
                  <th>{copy.network.protocol}</th>
                  <th>{copy.network.endpoint}</th>
                  <th>{copy.network.handshake}</th>
                  <th>TCP</th>
                  <th>UDP</th>
                  <th>{copy.network.latency}</th>
                  <th>{copy.network.evidence}</th>
                </tr>
              </thead>
              <tbody>
                {discovery.probes.map((probe, index) => (
                  <tr key={`${probe.protocol}-${probe.endpoint.host}-${probe.endpoint.port}-${index}`}>
                    <td>{probe.protocol}</td>
                    <td className="mono">{endpointLabel(probe.endpoint)}</td>
                    <td>
                      <Badge tone={probe.handshake === "available" ? "ok" : probe.tcp_reachable ? "warn" : "idle"}>
                        {probe.handshake}
                      </Badge>
                    </td>
                    <td>{probe.tcp_connect_supported ? "✓" : "—"}</td>
                    <td>{probe.udp_supported === null ? "—" : probe.udp_supported ? "✓" : "✗"}</td>
                    <td>{probe.latency_ms === null ? "—" : `${probe.latency_ms} ms`}</td>
                    <td className="mono">{probe.detail}</td>
                  </tr>
                ))}
              </tbody>
            </table>
            {discovery.limitations.length > 0 && (
              <details>
                <summary>{copy.network.limitations}</summary>
                <ul className="plain-list">
                  {discovery.limitations.map((limitation) => (
                    <li key={limitation}>{limitation}</li>
                  ))}
                </ul>
              </details>
            )}
          </>
        )}
      </details>

      <details className="page-more">
        <summary>{copy.network.interfacesTitle}</summary>
        {snapshot ? (
          <table className="table">
            <thead>
              <tr>
                <th>{copy.network.interfaces}</th>
                <th>Type</th>
                <th>MTU</th>
                <th>Address</th>
              </tr>
            </thead>
            <tbody>
              {snapshot.interfaces.map((entry) => (
                <tr key={entry.name}>
                  <td className="mono">
                    {entry.name} {entry.up ? "UP" : "DOWN"}
                  </td>
                  <td>{entry.kind}</td>
                  <td>{entry.mtu ?? "—"}</td>
                  <td className="mono">{interfaceAddress(entry) || "—"}</td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <p className="hint">{copy.network.noData}</p>
        )}
      </details>

      <details className="page-more">
        <summary>{copy.gateway.title}</summary>
        <GatewayCard copy={copy} notify={notify} />
      </details>
    </div>
  );
}
