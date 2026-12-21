import { useEffect, useState } from "react";
import { api } from "./api";
import type { Dict } from "./copy";
import { errorText } from "./format";
import type {
  DiscoveredProxy,
  GatewayDiscoveryView,
  GatewayOutboundKind,
  GatewayProbe,
  GatewayState,
  GatewayView,
} from "./types";
import { Badge, Card, Field } from "./ui";

type Notify = (message: string, tone?: "ok" | "warn" | "danger") => void;

function stateTone(state: GatewayState): "ok" | "idle" | "warn" | "danger" {
  switch (state) {
    case "running":
      return "ok";
    case "starting":
    case "recovering":
    case "stopping":
      return "warn";
    case "failed":
      return "danger";
    default:
      return "idle";
  }
}

function stateLabel(copy: Dict, state: GatewayState): string {
  switch (state) {
    case "running":
      return copy.gateway.running;
    case "starting":
      return copy.gateway.starting;
    case "recovering":
      return copy.gateway.recovering;
    case "stopping":
      return copy.gateway.stopping;
    case "failed":
      return copy.gateway.failed;
    default:
      return copy.gateway.disabled;
  }
}

function outboundStateTone(state: string): "ok" | "idle" | "warn" | "danger" {
  if (state === "available") return "ok";
  if (state === "degraded" || state === "verifying") return "warn";
  if (state === "unavailable" || state === "unsupported") return "danger";
  return "idle";
}

const METHODS = ["aes-128-gcm", "aes-256-gcm", "chacha20-ietf-poly1305"];

export function GatewayCard(props: { copy: Dict; notify: Notify }) {
  const { copy, notify } = props;
  const [view, setView] = useState<GatewayView | null>(null);
  const [discovery, setDiscovery] = useState<GatewayDiscoveryView | null>(null);
  const [adoptProtocol, setAdoptProtocol] = useState<Record<string, string>>({});
  const [adopting, setAdopting] = useState<string | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [port, setPort] = useState("0");
  const [probeTarget, setProbeTarget] = useState("example.com:80");
  const [probing, setProbing] = useState<string | null>(null);
  const [probeResult, setProbeResult] = useState<GatewayProbe | null>(null);

  const [proxy, setProxy] = useState({
    label: "",
    protocol: "socks5" as "http_connect" | "socks5",
    host: "127.0.0.1",
    port: "7898",
  });
  const [shadowsocks, setShadowsocks] = useState({
    label: "",
    host: "",
    port: "8388",
    method: "aes-256-gcm",
    password: "",
  });
  const [link, setLink] = useState("");
  const [linkLabel, setLinkLabel] = useState("");

  const applyView = (next: GatewayView) => {
    setView(next);
    setPort(String(next.config.listen_port));
    setError(null);
  };

  const refresh = async () => {
    try {
      applyView(await api.gatewayView());
    } catch (next) {
      setError(next);
    }
  };

  const refreshDiscovery = async () => {
    try {
      setDiscovery(await api.gatewayDiscovery());
    } catch {
      // Keep the last verified view; discovery is additive and must not hide
      // an existing gateway state or replace it with a fabricated one.
    }
  };

  useEffect(() => {
    void refresh();
    void refreshDiscovery();
    const timer = window.setInterval(() => {
      void refreshDiscovery();
    }, 4000);
    return () => window.clearInterval(timer);
  }, []);

  const run = async (
    action: () => Promise<GatewayView>,
    message?: string,
  ): Promise<boolean> => {
    setBusy(true);
    setError(null);
    try {
      applyView(await action());
      if (message) notify(message, "ok");
      return true;
    } catch (next) {
      setError(next);
      try {
        setView(await api.gatewayView());
      } catch {
        // Keep the original action error visible.
      }
      return false;
    } finally {
      setBusy(false);
    }
  };

  const copyAddress = async (value: string) => {
    try {
      await navigator.clipboard.writeText(value);
      notify(copy.gateway.copied, "ok");
    } catch (next) {
      notify(errorText(next, copy), "danger");
    }
  };

  const probe = async (id: string | null) => {
    setProbing(id ?? "direct");
    setProbeResult(null);
    setError(null);
    try {
      const result = await api.gatewayProbeOutbound(
        id,
        probeTarget.trim() || null,
      );
      setProbeResult(result);
      // The probe updates the runtime registry health. Refresh the view so the
      // table shows the same authoritative state instead of stale
      // "discovered" rows after a successful or failed probe.
      await refresh();
    } catch (next) {
      setError(next);
    } finally {
      setProbing(null);
    }
  };

  const addProxy = async () => {
    const parsed = Number(proxy.port);
    if (!Number.isInteger(parsed) || parsed < 1 || parsed > 65535) {
      notify(copy.errors.meshCodes[2001] ?? copy.common.error, "danger");
      return;
    }
    await run(
      () =>
        api.gatewayAddProxy(
          proxy.label.trim(),
          proxy.protocol,
          proxy.host.trim(),
          parsed,
          null,
          null,
        ),
      copy.gateway.added,
    );
  };

  const addShadowsocks = async () => {
    const parsed = Number(shadowsocks.port);
    if (!Number.isInteger(parsed) || parsed < 1 || parsed > 65535) {
      notify(copy.errors.meshCodes[2001] ?? copy.common.error, "danger");
      return;
    }
    if (!shadowsocks.host.trim() || !shadowsocks.password) return;
    const saved = await run(
      () =>
        api.gatewayAddShadowsocks(
          shadowsocks.label.trim(),
          shadowsocks.host.trim(),
          parsed,
          shadowsocks.method,
          shadowsocks.password,
        ),
      copy.gateway.added,
    );
    if (saved) {
      setShadowsocks((current) => ({ ...current, password: "" }));
    }
  };

  const importKey = async () => {
    if (!link.trim()) return;
    const imported = await run(
      () => api.gatewayImportAccessKey(link.trim(), linkLabel.trim() || null),
      copy.gateway.imported,
    );
    if (imported) {
      setLink("");
      setLinkLabel("");
    }
  };

  const adopt = async (candidate: DiscoveredProxy) => {
    const protocol =
      adoptProtocol[candidate.id] ?? candidate.protocols[0] ?? "";
    if (!protocol) return;
    setAdopting(candidate.id);
    setError(null);
    try {
      applyView(await api.gatewayAdoptDiscovered(candidate.id, protocol));
      notify(copy.gateway.adopt, "ok");
      await refreshDiscovery();
    } catch (next) {
      setError(next);
    } finally {
      setAdopting(null);
    }
  };

  const kindLabel = (kind: GatewayOutboundKind) =>
    kind === "shadowsocks"
      ? "Shadowsocks"
      : kind === "socks5"
        ? "SOCKS5"
        : "HTTP CONNECT";

  const enabled = view?.config.enabled ?? false;
  const running = view?.status.state === "running";
  const listen = view?.status.listen ?? null;
  const counters = view?.status.counters ?? null;

  return (
    <Card
      title={copy.gateway.title}
      subtitle={copy.gateway.subtitle}
      actions={
        <div>
          <button
            type="button"
            className="button secondary small"
            disabled={busy}
            onClick={() => void refresh()}
          >
            {copy.common.refresh}
          </button>{" "}
          <button
            type="button"
            className={`button ${enabled ? "secondary" : ""} small`}
            disabled={busy || !view}
            onClick={() =>
              void run(
                () => api.gatewaySetEnabled(!enabled),
                copy.gateway.saved,
              )
            }
          >
            {enabled ? copy.gateway.disable : copy.gateway.enable}
          </button>
        </div>
      }
    >
      {error !== null && (
        <p className="hint danger-text">
          {copy.gateway.error}: {errorText(error, copy)}
        </p>
      )}
      {!view ? (
        <p className="hint">{copy.common.loading}</p>
      ) : (
        <>
          <div className="status-grid">
            <div className="status-card idle">
              <span className="status-label">{copy.gateway.state}</span>
              <Badge tone={stateTone(view.status.state)}>
                {stateLabel(copy, view.status.state)}
              </Badge>
              <span className="status-detail">{view.status.detail}</span>
            </div>
            <div className="status-card idle">
              <span className="status-label">{copy.gateway.listen}</span>
              <strong className="mono">{listen ?? copy.gateway.notRunning}</strong>
              <span className="status-detail">
                {view.config.listen_port === 0
                  ? copy.gateway.autoPort
                  : `${copy.gateway.port} ${view.config.listen_port}`}
              </span>
            </div>
            <div className="status-card idle">
              <span className="status-label">{copy.gateway.defaultOutbound}</span>
              <strong>
                {view.config.default_outbound
                  ? view.outbounds.find(
                      (outbound) => outbound.id === view.config.default_outbound,
                    )?.label ?? view.config.default_outbound
                  : copy.gateway.direct}
              </strong>
              <span className="status-detail">
                {view.status.selected?.kind === "outbound"
                  ? view.status.selected.id
                  : "DIRECT"}
              </span>
            </div>
            <div className="status-card idle">
              <span className="status-label">{copy.gateway.counters}</span>
              <strong>
                {counters
                  ? `${counters.accepted} / ${counters.active}`
                  : "—"}
              </strong>
              <span className="status-detail">
                HTTP {counters?.http_tunnels ?? 0} · SOCKS5{" "}
                {counters?.socks5_tunnels ?? 0} · {copy.gateway.udpCounters}{" "}
                {counters?.udp_datagrams ?? 0}
              </span>
            </div>
          </div>

          <div className="config-grid">
            <Field label={copy.gateway.port} hint={copy.gateway.autoPort}>
              <input
                type="number"
                min={0}
                max={65535}
                value={port}
                onChange={(event) => setPort(event.target.value)}
                disabled={busy}
              />
            </Field>
            <Field label={copy.gateway.defaultOutbound}>
              <select
                value={view.config.default_outbound ?? ""}
                disabled={busy}
                onChange={(event) =>
                  void run(
                    () => api.gatewaySetDefault(event.target.value || null),
                    copy.gateway.saved,
                  )
                }
              >
                <option value="">{copy.gateway.direct}</option>
                {view.outbounds
                  .filter((outbound) => outbound.enabled)
                  .map((outbound) => (
                    <option value={outbound.id} key={outbound.id}>
                      {outbound.label} · {kindLabel(outbound.kind)}
                    </option>
                  ))}
              </select>
            </Field>
            <Field label={copy.gateway.probeTarget}>
              <input
                value={probeTarget}
                onChange={(event) => setProbeTarget(event.target.value)}
                spellCheck={false}
                disabled={busy}
              />
            </Field>
          </div>

          <div className="config-grid">
            <button
              type="button"
              className="button secondary small"
              disabled={busy}
              onClick={() =>
                void run(
                  () => api.gatewaySetListenPort(Number(port) || 0),
                  copy.gateway.saved,
                )
              }
            >
              {copy.gateway.save}
            </button>
            <button
              type="button"
              className="button secondary small"
              disabled={!running || probing !== null}
              onClick={() => void probe(null)}
            >
              {probing === "direct"
                ? copy.gateway.probeRunning
                : `DIRECT ${copy.gateway.probe}`}
            </button>
            {listen && (
              <>
                <button
                  type="button"
                  className="button secondary small"
                  onClick={() => void copyAddress(`http://${listen}`)}
                >
                  {copy.gateway.copyHttp}
                </button>
                <button
                  type="button"
                  className="button secondary small"
                  onClick={() => void copyAddress(`socks5://${listen}`)}
                >
                  {copy.gateway.copySocks}
                </button>
              </>
            )}
          </div>

          {probeResult && (
            <div className="trace-result">
              <div className="trace-row">
                <span>{copy.gateway.probeResult}</span>
                <code>
                  {probeResult.target} · {probeResult.handshake} ·{" "}
                  {probeResult.latency_ms ?? "—"} ms
                </code>
              </div>
              <div className="trace-row">
                <span>TCP / UDP</span>
                <code>
                  {probeResult.tcp ? "✓" : "✗"} /{" "}
                  {probeResult.udp === null
                    ? copy.gateway.udpUnknown
                    : probeResult.udp
                      ? "✓"
                      : "✗"}
                </code>
              </div>
              <p className="hint">{probeResult.detail}</p>
            </div>
          )}

          <h4>{copy.gateway.discovery}</h4>
          <p className="hint">{copy.gateway.discoveryHint}</p>
          {discovery ? (
            <>
              <p className="hint">
                {copy.gateway.discoveryGeneration} {discovery.generation} ·{" "}
                {discovery.detail}
              </p>
              {discovery.candidates.length === 0 ? (
                <p className="hint">{copy.gateway.noCandidates}</p>
              ) : (
                <table className="table">
                  <thead>
                    <tr>
                      <th>{copy.gateway.label}</th>
                      <th>{copy.gateway.candidateSource}</th>
                      <th>{copy.gateway.candidateProtocols}</th>
                      <th>{copy.gateway.nodeState}</th>
                      <th>{copy.gateway.latency}</th>
                      <th />
                    </tr>
                  </thead>
                  <tbody>
                    {discovery.candidates.map((candidate) => {
                      const adopted = candidate.adopted_outbound !== null;
                      const protocol =
                        adoptProtocol[candidate.id] ??
                        candidate.protocols[0] ??
                        "";
                      return (
                        <tr key={candidate.id}>
                          <td>
                            <strong>{candidate.label}</strong>
                            <div className="hint mono">
                              {candidate.endpoint.host}:{candidate.endpoint.port}
                            </div>
                          </td>
                          <td className="mono">
                            {candidate.sources.join(", ")}
                          </td>
                          <td>
                            {candidate.protocols.length === 0
                              ? "—"
                              : candidate.protocols
                                  .map((item) =>
                                    item === "socks5"
                                      ? "SOCKS5"
                                      : "HTTP CONNECT",
                                  )
                                  .join(" / ")}
                          </td>
                          <td>
                            <Badge
                              tone={
                                adopted
                                  ? "ok"
                                  : candidate.available
                                    ? "warn"
                                    : "idle"
                              }
                            >
                              {adopted
                                ? copy.gateway.candidateAdopted
                                : copy.gateway.candidateWaiting}
                            </Badge>
                            <div className="hint">{candidate.detail}</div>
                          </td>
                          <td>
                            {candidate.latency_ms === null
                              ? "—"
                              : `${candidate.latency_ms} ms`}
                          </td>
                          <td>
                            {adopted ? (
                              <span className="mono">
                                {candidate.adopted_outbound}
                              </span>
                            ) : candidate.available ? (
                              <div className="inline-actions">
                                <select
                                  value={protocol}
                                  disabled={adopting !== null}
                                  onChange={(event) =>
                                    setAdoptProtocol((current) => ({
                                      ...current,
                                      [candidate.id]: event.target.value,
                                    }))
                                  }
                                >
                                  {candidate.protocols.map((item) => (
                                    <option value={item} key={item}>
                                      {item === "socks5"
                                        ? "SOCKS5"
                                        : "HTTP CONNECT"}
                                    </option>
                                  ))}
                                </select>
                                <button
                                  type="button"
                                  className="button secondary small"
                                  disabled={adopting !== null || !protocol}
                                  onClick={() => void adopt(candidate)}
                                >
                                  {adopting === candidate.id
                                    ? copy.gateway.adding
                                    : copy.gateway.candidateAdopt}
                                </button>
                              </div>
                            ) : null}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              )}
              <p className="hint">{copy.gateway.adoptHint}</p>
              {discovery.limitations.length > 0 && (
                <details>
                  <summary>{copy.network.limitations}</summary>
                  <ul>
                    {discovery.limitations.map((limitation) => (
                      <li className="hint" key={limitation}>
                        {limitation}
                      </li>
                    ))}
                  </ul>
                </details>
              )}
            </>
          ) : (
            <p className="hint">{copy.common.loading}</p>
          )}

          <h4>{copy.gateway.outbounds}</h4>
          {view.outbounds.length === 0 ? (
            <p className="hint">{copy.gateway.emptyOutbounds}</p>
          ) : (
            <table className="table">
              <thead>
                <tr>
                  <th>{copy.gateway.label}</th>
                  <th>{copy.gateway.protocol}</th>
                  <th>{copy.gateway.endpoint}</th>
                  <th>{copy.gateway.nodeState}</th>
                  <th>{copy.gateway.latency}</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {view.outbounds.map((outbound) => (
                  <tr key={outbound.id}>
                    <td>
                      <strong>{outbound.label}</strong>
                      {outbound.is_default && (
                        <Badge tone="ok"> {copy.gateway.selected}</Badge>
                      )}
                      {!outbound.enabled && (
                        <div className="hint">{copy.gateway.disabledNode}</div>
                      )}
                    </td>
                    <td>{kindLabel(outbound.kind)}</td>
                    <td className="mono">{`${outbound.endpoint.host}:${outbound.endpoint.port}`}</td>
                    <td>
                      <Badge tone={outboundStateTone(outbound.state)}>
                        {outbound.state}
                      </Badge>
                      {outbound.detail && (
                        <div className="hint">{outbound.detail}</div>
                      )}
                    </td>
                    <td>
                      {outbound.latency_ms === null
                        ? "—"
                        : `${outbound.latency_ms} ms`}
                    </td>
                    <td>
                      <div>
                        <button
                          type="button"
                          className="button secondary small"
                          disabled={busy || probing !== null}
                          onClick={() => void probe(outbound.id)}
                        >
                          {probing === outbound.id
                            ? copy.gateway.probeRunning
                            : copy.gateway.probe}
                        </button>
                        <button
                          type="button"
                          className="button secondary small"
                          disabled={busy || outbound.is_default}
                          onClick={() =>
                            void run(
                              () => api.gatewaySetDefault(outbound.id),
                              copy.gateway.saved,
                            )
                          }
                        >
                          {copy.gateway.useDefault}
                        </button>
                        <button
                          type="button"
                          className="button secondary small"
                          disabled={busy}
                          onClick={() =>
                            void run(
                              () =>
                                api.gatewaySetOutboundEnabled(
                                  outbound.id,
                                  !outbound.enabled,
                                ),
                              copy.gateway.saved,
                            )
                          }
                        >
                          {outbound.enabled
                            ? copy.gateway.disableNode
                            : copy.gateway.enabled}
                        </button>
                        <button
                          type="button"
                          className="button secondary small"
                          disabled={busy}
                          onClick={() => {
                            if (window.confirm(copy.gateway.removeConfirm)) {
                              void run(
                                () => api.gatewayRemoveOutbound(outbound.id),
                                copy.gateway.saved,
                              );
                            }
                          }}
                        >
                          {copy.gateway.remove}
                        </button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}

          <details>
            <summary>{copy.gateway.addProxy}</summary>
            <div className="config-grid">
              <Field label={copy.gateway.label}>
                <input
                  value={proxy.label}
                  onChange={(event) =>
                    setProxy((current) => ({
                      ...current,
                      label: event.target.value,
                    }))
                  }
                  placeholder="efanapp"
                  disabled={busy}
                />
              </Field>
              <Field label={copy.gateway.protocol}>
                <select
                  value={proxy.protocol}
                  onChange={(event) =>
                    setProxy((current) => ({
                      ...current,
                      protocol: event.target.value as
                        | "http_connect"
                        | "socks5",
                    }))
                  }
                  disabled={busy}
                >
                  <option value="http_connect">HTTP CONNECT</option>
                  <option value="socks5">SOCKS5</option>
                </select>
              </Field>
              <Field label={copy.gateway.host}>
                <input
                  value={proxy.host}
                  onChange={(event) =>
                    setProxy((current) => ({
                      ...current,
                      host: event.target.value,
                    }))
                  }
                  spellCheck={false}
                  disabled={busy}
                />
              </Field>
              <Field label={copy.gateway.port}>
                <input
                  type="number"
                  value={proxy.port}
                  onChange={(event) =>
                    setProxy((current) => ({
                      ...current,
                      port: event.target.value,
                    }))
                  }
                  disabled={busy}
                />
              </Field>
            </div>
            <button
              type="button"
              className="button secondary small"
              disabled={busy || !proxy.host.trim()}
              onClick={() => void addProxy()}
            >
              {busy ? copy.gateway.adding : copy.gateway.add}
            </button>
          </details>

          <details>
            <summary>{copy.gateway.addShadowsocks}</summary>
            <div className="config-grid">
              <Field label={copy.gateway.label}>
                <input
                  value={shadowsocks.label}
                  onChange={(event) =>
                    setShadowsocks((current) => ({
                      ...current,
                      label: event.target.value,
                    }))
                  }
                  disabled={busy}
                />
              </Field>
              <Field label={copy.gateway.host}>
                <input
                  value={shadowsocks.host}
                  onChange={(event) =>
                    setShadowsocks((current) => ({
                      ...current,
                      host: event.target.value,
                    }))
                  }
                  spellCheck={false}
                  disabled={busy}
                />
              </Field>
              <Field label={copy.gateway.port}>
                <input
                  type="number"
                  value={shadowsocks.port}
                  onChange={(event) =>
                    setShadowsocks((current) => ({
                      ...current,
                      port: event.target.value,
                    }))
                  }
                  disabled={busy}
                />
              </Field>
              <Field label={copy.gateway.method}>
                <select
                  value={shadowsocks.method}
                  onChange={(event) =>
                    setShadowsocks((current) => ({
                      ...current,
                      method: event.target.value,
                    }))
                  }
                  disabled={busy}
                >
                  {METHODS.map((method) => (
                    <option value={method} key={method}>
                      {method}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label={copy.gateway.password}>
                <input
                  type="password"
                  value={shadowsocks.password}
                  onChange={(event) =>
                    setShadowsocks((current) => ({
                      ...current,
                      password: event.target.value,
                    }))
                  }
                  autoComplete="off"
                  disabled={busy}
                />
              </Field>
            </div>
            <button
              type="button"
              className="button secondary small"
              disabled={
                busy ||
                !shadowsocks.host.trim() ||
                !shadowsocks.password
              }
              onClick={() => void addShadowsocks()}
            >
              {busy ? copy.gateway.adding : copy.gateway.add}
            </button>
          </details>

          <details>
            <summary>{copy.gateway.importKey}</summary>
            <div className="config-grid">
              <Field label={copy.gateway.link}>
                <input
                  type="password"
                  value={link}
                  onChange={(event) => setLink(event.target.value)}
                  placeholder="ss://…"
                  autoComplete="off"
                  spellCheck={false}
                  disabled={busy}
                />
              </Field>
              <Field label={copy.gateway.label}>
                <input
                  value={linkLabel}
                  onChange={(event) => setLinkLabel(event.target.value)}
                  disabled={busy}
                />
              </Field>
            </div>
            <button
              type="button"
              className="button secondary small"
              disabled={busy || !link.trim()}
              onClick={() => void importKey()}
            >
              {busy ? copy.gateway.adding : copy.gateway.import}
            </button>
            <p className="hint">{copy.gateway.authHint}</p>
          </details>
        </>
      )}
    </Card>
  );
}
