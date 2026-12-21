import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import type { Dict } from "./copy";
import type { DesktopCopy } from "./desktopCopy";
import { errorText, formatBytes, formatDuration, formatTime } from "./format";
import {
  HttpsDebugCard,
  HttpRequestsPanel,
  ModulesPanel,
} from "./HttpsDebugPanel";
import { ProcessesPanel } from "./ProcessesPanel";
import type {
  ConnectionSnapshot,
  ConnectionView,
  DiscoveredProxy,
  GatewayMode,
  GatewayRuleKind,
  GatewayRuleView,
  GatewayView,
  OutboundConflict,
  RuleTarget,
  SubscriptionPreview,
  SystemProxyStatus,
} from "./types";
import { Badge, Card, Field, Modal, ReadField } from "./ui";

type Notify = (message: string, tone?: "ok" | "warn" | "danger") => void;
type Tab = "proxy" | "rules" | "connections";

const METHODS = ["aes-128-gcm", "aes-256-gcm", "chacha20-ietf-poly1305"];

function kindLabel(kind: string): string {
  if (kind === "shadowsocks") return "Shadowsocks";
  if (kind === "socks5") return "SOCKS5";
  if (kind === "http_connect") return "HTTP CONNECT";
  return kind;
}

function stateTone(state: string): "ok" | "idle" | "warn" | "danger" {
  if (state === "running" || state === "active" || state === "available") return "ok";
  if (state === "occupied" || state === "overridden") return "warn";
  if (
    state === "starting" ||
    state === "recovering" ||
    state === "stopping" ||
    state === "verifying"
  ) {
    return "warn";
  }
  if (
    state === "failed" ||
    state === "unavailable" ||
    state === "unsupported" ||
    state === "needs_authorization"
  ) {
    return "danger";
  }
  return "idle";
}

function rate(value: number): string {
  return `${formatBytes(value)}/s`;
}

function connectionDuration(connection: ConnectionView): string {
  const end = connection.ended_at_ms ?? Date.now();
  return formatDuration(Math.max(connection.duration_ms, end - connection.started_at_ms));
}

function ruleKindLabel(ui: DesktopCopy, kind: GatewayRuleKind): string {
  return ui.network.rules.kinds[kind];
}

/** "Clash" only when a discovered listener actually belongs to it. */
function occupantLabel(
  ui: DesktopCopy,
  system: SystemProxyStatus | null,
  candidates: DiscoveredProxy[] | null,
): string {
  const copy = ui.network.proxy.system;
  const endpoints = (system?.endpoints ?? []).filter((endpoint) => endpoint.enabled);
  const port = endpoints[0]?.port;
  if (port === undefined) return copy.occupiedOther;
  const owner = (candidates ?? []).find(
    (candidate) =>
      candidate.endpoint.port === port &&
      /clash|mihomo/i.test(`${candidate.label} ${candidate.sources.join(" ")}`),
  );
  return owner ? copy.occupiedClash : copy.occupiedOther;
}

export function NetworkHome(props: { ui: DesktopCopy; copy: Dict; notify: Notify }) {
  const { ui, copy, notify } = props;
  const network = ui.network;
  const [tab, setTab] = useState<Tab>("proxy");
  // The Connections tab hosts two lists: live connections and captured HTTP
  // requests. Keeping the choice in URL-less state matches the existing tabs.
  const [connectionView, setConnectionView] = useState<"connections" | "http">(
    "connections",
  );
  // Top-level list categories: request data (default) and local processes.
  const [category, setCategory] = useState<"requests" | "processes">("requests");
  const [modulesOpen, setModulesOpen] = useState(false);
  const [debugOpen, setDebugOpen] = useState(false);
  const [debugEnabled, setDebugEnabled] = useState(false);
  const [view, setView] = useState<GatewayView | null>(null);
  const [system, setSystem] = useState<SystemProxyStatus | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [port, setPort] = useState("0");
  const [probeTarget, setProbeTarget] = useState("example.com:80");
  const [probing, setProbing] = useState<string | null>(null);
  const [probeDetail, setProbeDetail] = useState<string | null>(null);
  const [candidates, setCandidates] = useState<DiscoveredProxy[] | null>(null);
  const [adoptProtocol, setAdoptProtocol] = useState<Record<string, string>>({});

  const [manual, setManual] = useState({
    label: "",
    protocol: "http_connect" as "http_connect" | "socks5" | "shadowsocks",
    host: "127.0.0.1",
    port: "1080",
    username: "",
    password: "",
    method: "aes-256-gcm",
  });
  const [importLink, setImportLink] = useState("");
  const [importLabel, setImportLabel] = useState("");
  const [addOpen, setAddOpen] = useState(false);
  const [addTab, setAddTab] = useState<"manual" | "import">("manual");
  const [conflict, setConflict] = useState<OutboundConflict | null>(null);
  const [confirmTakeOpen, setConfirmTakeOpen] = useState(false);

  const [subscriptionName, setSubscriptionName] = useState("");
  const [subscriptionUrl, setSubscriptionUrl] = useState("");
  const [subscriptionText, setSubscriptionText] = useState("");
  const [subscriptionMode, setSubscriptionMode] = useState<"url" | "text">("url");
  const [preview, setPreview] = useState<SubscriptionPreview | null>(null);

  const [ruleOpen, setRuleOpen] = useState(false);
  const [editingRule, setEditingRule] = useState<GatewayRuleView | null>(null);
  const [ruleKind, setRuleKind] = useState<GatewayRuleKind>("domain_suffix");
  const [ruleValue, setRuleValue] = useState("");
  const [ruleAction, setRuleAction] = useState<"default_exit" | "direct" | "reject" | "outbound">(
    "default_exit",
  );
  const [ruleOutbound, setRuleOutbound] = useState("");

  const [snapshot, setSnapshot] = useState<ConnectionSnapshot | null>(null);
  const [connectionError, setConnectionError] = useState<unknown>(null);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState<"all" | "active" | "failed" | "rejected" | "closed">("all");
  const [selectedId, setSelectedId] = useState<number | null>(null);
  // The connection list refreshes once a second. Keeping the scroll offset in a
  // ref (and restoring it when the list content changes underneath) means a
  // refresh never throws the user back to the top or closes an open detail.
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const scrollTop = useRef(0);

  useEffect(() => {
    const node = scrollRef.current;
    if (!node) return;
    node.scrollTop = scrollTop.current;
  }, [snapshot, filter, search]);

  const describeError = useCallback((value: unknown) => errorText(value, copy), [copy]);

  const refresh = useCallback(async () => {
    try {
      const [nextView, nextSystem] = await Promise.all([
        api.gatewayView(),
        api.systemProxyStatus().catch(() => null),
      ]);
      setView(nextView);
      setPort(String(nextView.config.listen_port));
      setSystem(nextSystem);
    } catch (next) {
      setError(next);
    }
  }, []);

  const refreshConnections = useCallback(async () => {
    try {
      setSnapshot(await api.gatewayConnections());
      setConnectionError(null);
    } catch (next) {
      setConnectionError(next);
    }
  }, []);

  // The capture switch is read from the backend, never inferred from a click.
  const refreshHttpsState = useCallback(async () => {
    try {
      const next = await api.httpsDebugView();
      setDebugEnabled(next.settings.enabled && next.ca_present);
    } catch {
      setDebugEnabled(false);
    }
  }, []);

  const refreshCandidates = useCallback(async () => {
    try {
      setCandidates((await api.gatewayDiscovery()).candidates);
    } catch {
      // Discovery is additive; keep the last real view.
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 3000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  useEffect(() => {
    void refreshCandidates();
    const timer = window.setInterval(() => void refreshCandidates(), 5000);
    return () => window.clearInterval(timer);
  }, [refreshCandidates]);

  useEffect(() => {
    if (tab !== "connections") return;
    void refreshConnections();
    void refreshHttpsState();
    const timer = window.setInterval(() => void refreshConnections(), 1000);
    return () => window.clearInterval(timer);
  }, [tab, refreshConnections, refreshHttpsState]);

  const run = async (action: () => Promise<unknown>, success?: string): Promise<boolean> => {
    setBusy(true);
    setError(null);
    try {
      await action();
      await refresh();
      if (success) notify(success, "ok");
      return true;
    } catch (next) {
      setError(next);
      notify(describeError(next), "danger");
      await refresh();
      setError(next);
      return false;
    } finally {
      setBusy(false);
    }
  };

  const setEnabled = async (enabled: boolean) => {
    await run(
      () => api.gatewaySetEnabled(enabled),
      enabled ? network.proxy.running : network.proxy.off,
    );
  };

  const applySystemProxy = async (enabled: boolean, force: boolean) => {
    await run(
      () => api.systemProxySet(enabled, force),
      enabled ? network.proxy.system.take : network.proxy.system.restore,
    );
  };

  const submitNode = async () => {
    const parsedPort = Number(manual.port);
    if (!Number.isInteger(parsedPort) || parsedPort < 1 || parsedPort > 65535) {
      notify(copy.errors.meshCodes[2001] ?? copy.common.error, "danger");
      return;
    }
    const host = manual.host.trim();
    // Ask before overwriting: the node id is derived from protocol + endpoint.
    try {
      const existing = await api.gatewayOutboundConflict(manual.protocol, host, parsedPort);
      if (existing && !conflict) {
        setConflict(existing);
        return;
      }
    } catch (next) {
      notify(describeError(next), "danger");
      return;
    }
    const action = async () => {
      if (manual.protocol === "shadowsocks") {
        return api.gatewayAddShadowsocks(
          manual.label.trim(),
          host,
          parsedPort,
          manual.method,
          manual.password,
        );
      }
      return api.gatewayAddProxy(
        manual.label.trim(),
        manual.protocol,
        host,
        parsedPort,
        manual.username.trim() || null,
        manual.password || null,
      );
    };
    const saved = await run(action, network.proxy.add);
    setManual((current) => ({ ...current, password: "" }));
    setConflict(null);
    if (saved) setAddOpen(false);
  };

  const importNode = async () => {
    if (!importLink.trim()) return;
    const imported = await run(
      () => api.gatewayImportNode(importLink.trim(), importLabel.trim() || null),
      network.proxy.import,
    );
    if (imported) {
      setImportLink("");
      setImportLabel("");
      setAddOpen(false);
    }
  };

  const adopt = async (candidateId: string) => {
    const candidate = candidates?.find((item) => item.id === candidateId);
    const protocol = adoptProtocol[candidateId] ?? candidate?.protocols[0];
    if (!protocol) return;
    await run(() => api.gatewayAdoptDiscovered(candidateId, protocol), network.proxy.adopt);
    await refreshCandidates();
  };

  const startPreview = async () => {
    setBusy(true);
    setError(null);
    setPreview(null);
    try {
      const next = await api.gatewayPreviewSubscription(
        subscriptionMode === "url" ? subscriptionUrl.trim() || null : null,
        subscriptionMode === "text" ? subscriptionText : null,
      );
      setPreview(next);
    } catch (next) {
      setError(next);
      notify(describeError(next), "danger");
    } finally {
      setBusy(false);
    }
  };

  const applyPreview = async () => {
    if (!preview) return;
    const name = subscriptionName.trim() || network.proxy.subscription;
    const applied = await run(
      () => api.gatewayApplySubscription(preview.preview_id, name, null),
      `${network.proxy.applySubscription} · ${preview.nodes.length}`,
    );
    if (applied) {
      setPreview(null);
      setSubscriptionName("");
      setSubscriptionUrl("");
      setSubscriptionText("");
    }
  };

  const refreshSubscription = async (id: string) => {
    setBusy(true);
    setError(null);
    try {
      const result = await api.gatewayRefreshSubscription(id);
      setView(result.view);
      notify(
        `${network.proxy.refresh} · ${result.valid} · ${network.proxy.unsupported} ${result.unsupported}`,
        "ok",
      );
    } catch (next) {
      setError(next);
      notify(describeError(next), "danger");
    } finally {
      setBusy(false);
      await refresh();
    }
  };

  const openAddRule = () => {
    setEditingRule(null);
    setRuleKind("domain_suffix");
    setRuleValue("");
    setRuleAction("default_exit");
    setRuleOutbound(view?.outbounds.find((outbound) => outbound.enabled)?.id ?? "");
    setRuleOpen(true);
  };

  const openEditRule = (rule: GatewayRuleView) => {
    setEditingRule(rule);
    setRuleKind(rule.kind);
    setRuleValue(rule.value);
    setRuleAction(rule.target.kind === "outbound" ? "outbound" : (rule.target.kind as "default_exit" | "direct" | "reject"));
    setRuleOutbound(rule.target.kind === "outbound" ? rule.target.id : "");
    setRuleOpen(true);
  };

  const submitRule = async () => {
    if (!ruleValue.trim()) return;
    const target: RuleTarget =
      ruleAction === "outbound"
        ? { kind: "outbound", id: ruleOutbound }
        : ruleAction === "default_exit"
          ? { kind: "default_exit" }
          : ruleAction === "direct"
            ? { kind: "direct" }
            : { kind: "reject" };
    if (ruleAction === "outbound" && !ruleOutbound) return;
    const saved = editingRule
      ? await run(
          () => api.gatewayUpdateRule(editingRule.id, ruleKind, ruleValue.trim(), target),
          network.rules.editRule,
        )
      : await run(
          () => api.gatewayAddRule(ruleKind, ruleValue.trim(), target),
          network.rules.add,
        );
    if (saved) setRuleOpen(false);
  };

  const changeDefaultTarget = async (value: string) => {
    const target: RuleTarget =
      value === "direct"
        ? { kind: "direct" }
        : value === "reject"
          ? { kind: "reject" }
          : value === "default_exit"
            ? { kind: "default_exit" }
            : { kind: "outbound", id: value };
    await run(() => api.gatewaySetDefaultTarget(target), network.rules.target);
  };

  const disconnect = async (connection: ConnectionView) => {
    setBusy(true);
    try {
      await api.gatewayDisconnectConnection(connection.id);
      notify(network.connections.disconnect, "ok");
      await refreshConnections();
    } catch (next) {
      notify(describeError(next), "danger");
    } finally {
      setBusy(false);
    }
  };

  const filteredConnections = useMemo(() => {
    if (!snapshot) return [];
    const needle = search.trim().toLowerCase();
    return snapshot.connections.filter((connection) => {
      if (filter === "active" && !["connecting", "active"].includes(connection.status)) return false;
      if (filter === "failed" && connection.status !== "failed") return false;
      if (filter === "rejected" && connection.status !== "rejected") return false;
      if (filter === "closed" && connection.status !== "closed") return false;
      if (!needle) return true;
      return [
        connection.target_host,
        String(connection.target_port),
        connection.app_name ?? "",
        connection.rule_label ?? "",
        connection.outbound_label ?? "",
        connection.failure?.category ?? "",
      ].some((value) => value.toLowerCase().includes(needle));
    });
  }, [snapshot, filter, search]);

  // Selection survives refresh: the id is looked up again on every snapshot.
  const selected = useMemo(
    () => snapshot?.connections.find((connection) => connection.id === selectedId) ?? null,
    [snapshot, selectedId],
  );

  const running = view?.status.state === "running";
  const listen = view?.status.listen ?? null;

  return (
    <div className="page network-page">
      <header className="network-header">
        <h1>{network.title}</h1>
        <div className="tab-row" role="tablist" aria-label={network.title}>
          {(["proxy", "rules", "connections"] as Tab[]).map((item) => (
            <button
              key={item}
              type="button"
              role="tab"
              aria-selected={tab === item}
              className={tab === item ? "button small primary" : "button small secondary"}
              onClick={() => setTab(item)}
            >
              {network.tabs[item]}
            </button>
          ))}
        </div>
      </header>

      {error !== null && <p className="hint danger-text">{describeError(error)}</p>}
      {!view ? (
        <p className="hint">{copy.common.loading}</p>
      ) : tab === "proxy" ? (
        <>
          <section className="sysproxy-panel" aria-label={network.proxy.system.title}>
            <SystemProxyControl
              ui={ui}
              system={system}
              candidates={candidates}
              busy={busy}
              running={running}
              onTake={() => setConfirmTakeOpen(true)}
              onForceTake={() => {
                setConfirmTakeOpen(true);
              }}
              onRestore={(force) => void applySystemProxy(false, force)}
            />
            <div className="sysproxy-selectors">
              <label className="inline-field">
                <span>{network.proxy.mode}</span>
                <select
                  value={view.config.mode}
                  disabled={busy}
                  onChange={(event) =>
                    void run(
                      () => api.gatewaySetMode(event.target.value as GatewayMode),
                      network.proxy.mode,
                    )
                  }
                >
                  <option value="rule">{network.proxy.modes.rule}</option>
                  <option value="global">{network.proxy.modes.global}</option>
                  <option value="direct">{network.proxy.modes.direct}</option>
                </select>
              </label>
              <label className="inline-field">
                <span>{network.proxy.defaultExit}</span>
                <select
                  value={view.config.default_outbound ?? ""}
                  disabled={busy}
                  onChange={(event) =>
                    void run(
                      () => api.gatewaySetDefault(event.target.value || null),
                      network.proxy.defaultExit,
                    )
                  }
                >
                  <option value="">{network.proxy.directExit}</option>
                  {view.outbounds
                    .filter((outbound) => outbound.enabled)
                    .map((outbound) => (
                      <option key={outbound.id} value={outbound.id}>
                        {outbound.label} · {kindLabel(outbound.kind)}
                      </option>
                    ))}
                </select>
              </label>
              <span className="sysproxy-local">
                {running ? (
                  <>
                    <Badge tone="ok">{network.proxy.running}</Badge>
                    {listen ? (
                      <button
                        type="button"
                        className="button ghost small mono"
                        onClick={() => void navigator.clipboard.writeText(`http://${listen}`)}
                      >
                        {network.proxy.copyAddress} {listen}
                      </button>
                    ) : null}
                  </>
                ) : (
                  <>
                    <Badge tone="idle">{network.proxy.localOnly}</Badge>
                    <button
                      type="button"
                      className="button primary small"
                      disabled={busy}
                      onClick={() => void setEnabled(true)}
                    >
                      {copy.gateway.enable}
                    </button>
                  </>
                )}
              </span>
            </div>
          </section>

          <Card
            title={network.proxy.nodes}
            subtitle={network.proxy.modeNote[view.config.mode]}
            actions={
              <details className="row-menu">
                <summary className="button primary small">{network.proxy.addNode}</summary>
                <div className="row-menu-items">
                  <button
                    type="button"
                    onClick={() => {
                      setAddTab("manual");
                      setAddOpen(true);
                    }}
                  >
                    {network.proxy.menuManual}
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setAddTab("import");
                      setAddOpen(true);
                    }}
                  >
                    {network.proxy.menuImport}
                  </button>
                </div>
              </details>
            }
          >
            {view.outbounds.length === 0 ? (
              <p className="hint">{network.proxy.noNodes}</p>
            ) : (
              <ul className="node-list">
                {view.outbounds.map((outbound) => (
                  <li className="node-row" key={outbound.id}>
                    <div className="node-main">
                      <strong className="node-label" title={outbound.label}>
                        {outbound.label}
                      </strong>
                      <span className="node-endpoint mono" title={`${outbound.endpoint.host}:${outbound.endpoint.port}`}>
                        {outbound.endpoint.host}:{outbound.endpoint.port}
                      </span>
                    </div>
                    <span className="node-protocol">{kindLabel(outbound.kind)}</span>
                    <span className="node-state">
                      <Badge tone={stateTone(outbound.state)}>{outbound.state}</Badge>
                      {outbound.has_credentials && outbound.kind !== "shadowsocks" && (
                        <span className="hint">{network.proxy.authSaved}</span>
                      )}
                    </span>
                    <span className="node-choice">
                      {outbound.is_default ? (
                        <Badge tone="ok">{network.proxy.currentNode}</Badge>
                      ) : outbound.enabled ? (
                        <span className="hint">—</span>
                      ) : (
                        <Badge tone="idle">{network.proxy.disabledNode}</Badge>
                      )}
                    </span>
                    <details className="row-menu node-more">
                      <summary className="button secondary small">{network.proxy.more}</summary>
                      <div className="row-menu-items">
                        <button
                          type="button"
                          disabled={busy || probing !== null}
                          onClick={async () => {
                            setProbing(outbound.id);
                            setProbeDetail(null);
                            try {
                              const result = await api.gatewayProbeOutbound(
                                outbound.id,
                                probeTarget.trim() || null,
                              );
                              setProbeDetail(
                                `${outbound.label} · ${result.target} · ${result.handshake} · ${
                                  result.latency_ms ?? "—"
                                } ms · ${result.detail}`,
                              );
                              await refresh();
                            } catch (next) {
                              setProbeDetail(describeError(next));
                            } finally {
                              setProbing(null);
                            }
                          }}
                        >
                          {probing === outbound.id ? network.proxy.testing : network.proxy.test}
                        </button>
                        <button
                          type="button"
                          disabled={busy || outbound.is_default || !outbound.enabled}
                          onClick={() =>
                            void run(
                              () => api.gatewaySetDefault(outbound.id),
                              network.proxy.useDefault,
                            )
                          }
                        >
                          {network.proxy.useDefault}
                        </button>
                        <button
                          type="button"
                          disabled={busy || outbound.is_default}
                          onClick={() =>
                            void run(
                              () => api.gatewaySetOutboundEnabled(outbound.id, !outbound.enabled),
                              outbound.enabled ? network.proxy.disable : network.proxy.enable,
                            )
                          }
                        >
                          {outbound.enabled ? network.proxy.disable : network.proxy.enable}
                        </button>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => {
                            setManual((current) => ({
                              ...current,
                              label: outbound.label,
                              protocol:
                                outbound.kind === "shadowsocks"
                                  ? "shadowsocks"
                                  : outbound.kind === "socks5"
                                    ? "socks5"
                                    : "http_connect",
                              host: outbound.endpoint.host,
                              port: String(outbound.endpoint.port),
                              password: "",
                            }));
                            setAddTab("manual");
                            setConflict(null);
                            setAddOpen(true);
                          }}
                        >
                          {network.proxy.edit}
                        </button>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => {
                            if (window.confirm(network.proxy.removeNodeConfirm)) {
                              void run(
                                () => api.gatewayRemoveOutbound(outbound.id),
                                network.proxy.removeNode,
                              );
                            }
                          }}
                        >
                          {network.proxy.removeNode}
                        </button>
                      </div>
                    </details>
                  </li>
                ))}
              </ul>
            )}
            {probeDetail && <p className="hint mono">{probeDetail}</p>}
            <div className="probe-row">
              <input
                className="inline-input"
                value={probeTarget}
                onChange={(event) => setProbeTarget(event.target.value)}
                spellCheck={false}
                aria-label={network.proxy.test}
              />
              <button
                type="button"
                className="button secondary small"
                disabled={probing !== null}
                onClick={async () => {
                  setProbing("default");
                  setProbeDetail(null);
                  try {
                    const result = await api.gatewayProbeOutbound(null, probeTarget.trim() || null);
                    setProbeDetail(
                      `DIRECT · ${result.target} · ${result.handshake} · ${result.latency_ms ?? "—"} ms`,
                    );
                  } catch (next) {
                    setProbeDetail(describeError(next));
                  } finally {
                    setProbing(null);
                  }
                }}
              >
                {probing === "default" ? network.proxy.testing : "DIRECT"}
              </button>
              <button
                type="button"
                className="button ghost small"
                disabled={busy}
                onClick={() => {
                  const value = Number(port);
                  if (!Number.isInteger(value) || value < 0 || value > 65535) {
                    notify(copy.errors.meshCodes[2001] ?? copy.common.error, "danger");
                    return;
                  }
                  void run(() => api.gatewaySetListenPort(value), network.proxy.applyPort);
                }}
              >
                {network.proxy.port}: {port} · {network.proxy.applyPort}
              </button>
            </div>
          </Card>

          <div className="secondary-entries">
            <details className="page-more">
              <summary>{network.proxy.discoveryEntry}</summary>
              <p className="hint">{network.proxy.discoveryHint}</p>
              {!candidates || candidates.length === 0 ? (
                <p className="hint">{network.proxy.noCandidates}</p>
              ) : (
                <ul className="node-list">
                  {candidates.map((candidate) => {
                    const protocol = adoptProtocol[candidate.id] ?? candidate.protocols[0] ?? "";
                    return (
                      <li className="node-row" key={candidate.id}>
                        <div className="node-main">
                          <strong className="node-label" title={candidate.label}>
                            {candidate.label}
                          </strong>
                          <span className="node-endpoint mono">
                            {candidate.endpoint.host}:{candidate.endpoint.port}
                          </span>
                        </div>
                        <span className="node-protocol">
                          {candidate.protocols.join(" / ") || "—"}
                        </span>
                        <span className="node-state">
                          <Badge
                            tone={
                              candidate.adopted_outbound
                                ? "ok"
                                : candidate.available
                                  ? "warn"
                                  : candidate.requires_auth
                                    ? "danger"
                                    : "idle"
                            }
                          >
                            {candidate.adopted_outbound
                              ? copy.gateway.candidateAdopted
                              : candidate.available
                                ? copy.gateway.candidateWaiting
                                : candidate.requires_auth
                                  ? network.proxy.needAuth
                                  : "—"}
                          </Badge>
                          <span className="hint">{candidate.detail}</span>
                        </span>
                        <span className="node-choice">
                          {!candidate.adopted_outbound && candidate.available && (
                            <span className="inline-actions">
                              <select
                                value={protocol}
                                onChange={(event) =>
                                  setAdoptProtocol((current) => ({
                                    ...current,
                                    [candidate.id]: event.target.value,
                                  }))
                                }
                              >
                                {candidate.protocols.map((item) => (
                                  <option value={item} key={item}>
                                    {kindLabel(item)}
                                  </option>
                                ))}
                              </select>
                              <button
                                type="button"
                                className="button secondary small"
                                disabled={busy}
                                onClick={() => void adopt(candidate.id)}
                              >
                                {network.proxy.adopt}
                              </button>
                            </span>
                          )}
                        </span>
                      </li>
                    );
                  })}
                </ul>
              )}
            </details>

            <details className="page-more">
              <summary>{network.proxy.subscriptionManage}</summary>
              <div className="inline-actions">
                <button
                  type="button"
                  className={
                    subscriptionMode === "url" ? "button primary small" : "button secondary small"
                  }
                  onClick={() => setSubscriptionMode("url")}
                >
                  {network.proxy.subscriptionUrl}
                </button>
                <button
                  type="button"
                  className={
                    subscriptionMode === "text" ? "button primary small" : "button secondary small"
                  }
                  onClick={() => setSubscriptionMode("text")}
                >
                  {network.proxy.subscriptionText}
                </button>
              </div>
              <div className="config-grid">
                <Field label={network.proxy.subscriptionName}>
                  <input
                    value={subscriptionName}
                    onChange={(event) => setSubscriptionName(event.target.value)}
                    placeholder={network.proxy.subscription}
                  />
                </Field>
                {subscriptionMode === "url" ? (
                  <Field label={network.proxy.subscriptionUrl}>
                    <input
                      type="password"
                      value={subscriptionUrl}
                      onChange={(event) => setSubscriptionUrl(event.target.value)}
                      spellCheck={false}
                      autoComplete="off"
                    />
                  </Field>
                ) : (
                  <Field label={network.proxy.subscriptionText}>
                    <textarea
                      value={subscriptionText}
                      onChange={(event) => setSubscriptionText(event.target.value)}
                      rows={4}
                      spellCheck={false}
                    />
                  </Field>
                )}
              </div>
              <button
                type="button"
                className="button primary small"
                disabled={
                  busy ||
                  (subscriptionMode === "url" ? !subscriptionUrl.trim() : !subscriptionText.trim())
                }
                onClick={() => void startPreview()}
              >
                {busy ? network.proxy.previewing : network.proxy.preview}
              </button>

              {preview && (
                <div className="trace-result">
                  <div className="trace-row">
                    <span>{network.proxy.previewTitle}</span>
                    <code>
                      {preview.source} · {preview.format} · {preview.bytes} B
                    </code>
                  </div>
                  <div className="trace-row">
                    <span>{network.proxy.validNodes}</span>
                    <code>
                      {preview.nodes.length} · {network.proxy.unsupported}{" "}
                      {preview.unsupported.length}
                    </code>
                  </div>
                  {preview.nodes.length > 0 && (
                    <table className="table">
                      <thead>
                        <tr>
                          <th>{network.proxy.label}</th>
                          <th>{network.proxy.protocol}</th>
                          <th>{network.proxy.host}</th>
                        </tr>
                      </thead>
                      <tbody>
                        {preview.nodes.map((node, index) => (
                          <tr key={`${node.label}-${index}`}>
                            <td>{node.label}</td>
                            <td>{kindLabel(node.kind)}</td>
                            <td className="mono">
                              {node.endpoint.host}:{node.endpoint.port}
                              {node.has_credentials ? " · auth" : ""}
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  )}
                  {preview.unsupported.length > 0 && (
                    <ul className="plain-list">
                      {preview.unsupported.map((entry, index) => (
                        <li key={`${entry.name}-${index}`}>
                          <strong>{entry.name}</strong>
                          {entry.line ? ` · line ${entry.line}` : ""} — {entry.reason}
                        </li>
                      ))}
                    </ul>
                  )}
                  {preview.nodes.length === 0 ? (
                    <p className="hint">{network.proxy.previewEmpty}</p>
                  ) : (
                    <button
                      type="button"
                      className="button primary small"
                      disabled={busy}
                      onClick={() => void applyPreview()}
                    >
                      {network.proxy.applySubscription}
                    </button>
                  )}
                </div>
              )}

              {view.subscriptions.length === 0 ? (
                <p className="hint">—</p>
              ) : (
                <table className="table">
                  <thead>
                    <tr>
                      <th>{network.proxy.label}</th>
                      <th>{network.proxy.source}</th>
                      <th>{network.proxy.nodeCount}</th>
                      <th>{network.proxy.refreshable}</th>
                      <th />
                    </tr>
                  </thead>
                  <tbody>
                    {view.subscriptions.map((subscription) => (
                      <tr key={subscription.id}>
                        <td>{subscription.name}</td>
                        <td className="mono">{subscription.source ?? "—"}</td>
                        <td>{subscription.node_count}</td>
                        <td>
                          <Badge tone={subscription.refreshable ? "ok" : "idle"}>
                            {subscription.refreshable
                              ? network.proxy.refreshable
                              : network.proxy.pasteOnly}
                          </Badge>
                        </td>
                        <td>
                          <div className="inline-actions">
                            {subscription.refreshable && (
                              <button
                                type="button"
                                className="button secondary small"
                                disabled={busy}
                                onClick={() => void refreshSubscription(subscription.id)}
                              >
                                {network.proxy.refresh}
                              </button>
                            )}
                            <button
                              type="button"
                              className="button secondary small"
                              disabled={busy}
                              onClick={() => {
                                if (window.confirm(network.proxy.deleteSubscriptionConfirm)) {
                                  void run(
                                    () => api.gatewayDeleteSubscription(subscription.id),
                                    network.proxy.deleteSubscription,
                                  );
                                }
                              }}
                            >
                              {network.proxy.deleteSubscription}
                            </button>
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </details>
          </div>
        </>
      ) : tab === "rules" ? (
        <>
          <div className="rule-header">
            <p className="hint">{network.rules.orderHint}</p>
            <button type="button" className="button primary small" disabled={busy} onClick={openAddRule}>
              {network.rules.addOnly}
            </button>
          </div>
          {view.config.mode !== "rule" && (
            <div className="notice warn">
              <strong>{network.rules.pausedTitle}</strong>
              <span>
                {view.config.mode === "global"
                  ? network.rules.pausedGlobal
                  : network.rules.pausedDirect}
              </span>
            </div>
          )}
          <Card title={network.rules.rule}>
            <ul className="rule-list">
              {view.rules.map((rule, index) => (
                <li className="rule-row" key={rule.id}>
                  <span className="rule-order">{index + 1}</span>
                  <span className="rule-condition">
                    <span className="rule-kind">{ruleKindLabel(ui, rule.kind)}</span>
                    <code>{rule.value}</code>
                  </span>
                  <span className="rule-arrow" aria-hidden="true">
                    →
                  </span>
                  <span className="rule-target">
                    <strong>{rule.target_label}</strong>
                  </span>
                  <span className="rule-hits hint">
                    {network.rules.hits} {rule.hits}
                  </span>
                  <div className="inline-actions">
                    <button
                      type="button"
                      className="button secondary small"
                      aria-label={network.rules.moveUp}
                      disabled={busy || index === 0}
                      onClick={() =>
                        void run(
                          () => api.gatewayMoveRule(rule.id, true),
                          network.rules.moveUp,
                        )
                      }
                    >
                      ↑
                    </button>
                    <button
                      type="button"
                      className="button secondary small"
                      aria-label={network.rules.moveDown}
                      disabled={busy || index === view.rules.length - 1}
                      onClick={() =>
                        void run(
                          () => api.gatewayMoveRule(rule.id, false),
                          network.rules.moveDown,
                        )
                      }
                    >
                      ↓
                    </button>
                    <button
                      type="button"
                      className="button secondary small"
                      disabled={busy}
                      onClick={() => openEditRule(rule)}
                    >
                      {network.rules.editRule}
                    </button>
                    <button
                      type="button"
                      className="button secondary small"
                      disabled={busy}
                      onClick={() => {
                        if (window.confirm(network.rules.deleteRuleConfirm)) {
                          void run(
                            () => api.gatewayDeleteRule(rule.id),
                            network.rules.deleteRule,
                          );
                        }
                      }}
                    >
                      {network.rules.deleteRule}
                    </button>
                  </div>
                </li>
              ))}
              <li className="rule-row rule-row-default">
                <span className="rule-order">∞</span>
                <span className="rule-condition">
                  <span className="rule-kind">{network.rules.remainder}</span>
                </span>
                <span className="rule-arrow" aria-hidden="true">
                  →
                </span>
                <span className="rule-target">
                  <select
                    value={
                      view.default_rule.target.kind === "outbound"
                        ? view.default_rule.target.id
                        : view.default_rule.target.kind
                    }
                    disabled={busy}
                    onChange={(event) => void changeDefaultTarget(event.target.value)}
                  >
                    <option value="default_exit">{network.rules.defaultExit}</option>
                    {view.outbounds.map((outbound) => (
                      <option key={outbound.id} value={outbound.id}>
                        {outbound.label}
                      </option>
                    ))}
                    <option value="direct">{network.rules.direct}</option>
                    <option value="reject">{network.rules.reject}</option>
                  </select>
                </span>
                <span className="rule-hits hint">
                  {network.rules.hits} {view.default_rule.hits}
                </span>
                <span className="hint rule-fixed">{network.rules.defaultHint}</span>
              </li>
            </ul>
            {view.rules.length === 0 && <p className="hint">{network.rules.empty}</p>}
          </Card>
        </>
      ) : (
        <>
          <div className="connection-toolbar" role="tablist" aria-label={network.connections.categoriesLabel}>
            <button
              type="button"
              role="tab"
              aria-selected={category === "requests"}
              className={
                category === "requests" ? "button small primary" : "button small secondary"
              }
              onClick={() => setCategory("requests")}
            >
              {network.connections.categoryRequests}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={category === "processes"}
              className={
                category === "processes" ? "button small primary" : "button small secondary"
              }
              onClick={() => setCategory("processes")}
            >
              {network.connections.categoryProcesses}
            </button>
          </div>
          {category === "processes" ? (
            <ProcessesPanel ui={ui} dict={copy} notify={notify} />
          ) : (
            <>
          <div className="connection-toolbar" role="tablist" aria-label={network.connections.title}>
            <button
              type="button"
              role="tab"
              aria-selected={connectionView === "connections"}
              className={
                connectionView === "connections" ? "button small primary" : "button small secondary"
              }
              onClick={() => setConnectionView("connections")}
            >
              {network.connections.viewConnections}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={connectionView === "http"}
              className={
                connectionView === "http" ? "button small primary" : "button small secondary"
              }
              onClick={() => setConnectionView("http")}
            >
              {network.connections.viewHttp}
            </button>
            <span className="toolbar-spacer" />
            <button
              type="button"
              className="button secondary small"
              onClick={() => setDebugOpen(true)}
            >
              {network.connections.debugTitle}
            </button>
            <button
              type="button"
              className="button secondary small"
              onClick={() => setModulesOpen(true)}
            >
              {network.connections.modules}
            </button>
          </div>
          {connectionView === "http" ? (
            <HttpRequestsPanel
              ui={ui}
              dict={copy}
              debugOn={debugEnabled}
              onOpenDebug={() => setDebugOpen(true)}
              onOpenModules={() => setModulesOpen(true)}
            />
          ) : (
          <>
          {connectionError !== null && (
            <p className="hint danger-text">{describeError(connectionError)}</p>
          )}
          <div className="connection-stats" aria-label={network.connections.summary}>
            <span>
              <span className="stat-label">{network.connections.liveUpload}</span>
              <strong>{rate(snapshot?.stats.upload_bytes_per_sec ?? 0)}</strong>
            </span>
            <span>
              <span className="stat-label">{network.connections.liveDownload}</span>
              <strong>{rate(snapshot?.stats.download_bytes_per_sec ?? 0)}</strong>
            </span>
            <span>
              <span className="stat-label">{network.connections.active}</span>
              <strong>{snapshot?.stats.active ?? 0}</strong>
            </span>
          </div>
          <div className="connection-toolbar">
            <input
              className="inline-input search"
              value={search}
              onChange={(event) => setSearch(event.target.value)}
              placeholder={network.connections.search}
              aria-label={network.connections.search}
            />
            <select
              value={filter}
              onChange={(event) => setFilter(event.target.value as typeof filter)}
              aria-label={network.connections.filter}
            >
              <option value="all">{network.connections.all}</option>
              <option value="active">{network.connections.activeStatus}</option>
              <option value="failed">{network.connections.failedStatus}</option>
              <option value="rejected">{network.connections.rejectedStatus}</option>
              <option value="closed">{network.connections.closedStatus}</option>
            </select>
            <button
              type="button"
              className="button secondary small"
              onClick={() => void refreshConnections()}
            >
              {network.connections.refresh}
            </button>
          </div>

          <div className={selected ? "connections-layout with-detail" : "connections-layout"}>
            <Card title={network.connections.title}>
              {filteredConnections.length === 0 ? (
                <div className="empty-state">
                  <strong>{network.connections.empty}</strong>
                  <p className="hint">{network.connections.emptyNext}</p>
                </div>
              ) : (
                <div
                  className="connection-scroll"
                  ref={scrollRef}
                  onScroll={(event) => {
                    scrollTop.current = event.currentTarget.scrollTop;
                  }}
                >
                  <ul className="connection-list">
                    {filteredConnections.map((connection) => (
                      <li
                        key={connection.id}
                        className={
                          connection.id === selectedId
                            ? "connection-row selected"
                            : "connection-row"
                        }
                      >
                        <span className="conn-target mono" title={`${connection.target_host}:${connection.target_port}`}>
                          {connection.target_host}:{connection.target_port}
                          <span className="conn-protocol">
                            {network.connections.protocols[connection.protocol]}
                            {connection.app_name ? ` · ${connection.app_name}` : ""}
                          </span>
                        </span>
                        <span className="conn-exit">
                          <strong>{connection.outbound_label ?? "—"}</strong>
                          <span className="hint" title={connection.rule_label ?? undefined}>
                            {connection.rule_label ?? network.connections.matchedRule}
                          </span>
                        </span>
                        <span className="conn-traffic">
                          ↑ {formatBytes(connection.upload_bytes)} ↓{" "}
                          {formatBytes(connection.download_bytes)}
                        </span>
                        <span className="conn-status">
                          <Badge tone={stateTone(connection.status)}>
                            {connection.status === "failed" && connection.failure
                              ? network.connections.categories[connection.failure.category]
                              : network.connections.statuses[connection.status]}
                          </Badge>
                        </span>
                        <span className="conn-actions">
                          <button
                            type="button"
                            className="button secondary small"
                            aria-pressed={connection.id === selectedId}
                            onClick={() =>
                              setSelectedId(connection.id === selectedId ? null : connection.id)
                            }
                          >
                            {network.connections.showDetail}
                          </button>
                          {connection.disconnectable && (
                            <button
                              type="button"
                              className="button secondary small danger-text"
                              disabled={busy}
                              onClick={() => void disconnect(connection)}
                            >
                              {network.connections.disconnect}
                            </button>
                          )}
                        </span>
                      </li>
                    ))}
                  </ul>
                </div>
              )}
              <p className="hint">{network.connections.scopeNote}</p>
            </Card>

            {selected && (
              <aside className="connection-detail" aria-label={network.connections.detailPanel}>
                <div className="detail-head">
                  <h2>{network.connections.detailPanel}</h2>
                  <button
                    type="button"
                    className="button ghost small"
                    onClick={() => setSelectedId(null)}
                  >
                    {network.connections.closeDetail}
                  </button>
                </div>
                {selected.failure && (
                  <p className="detail-failure">
                    <strong>{network.connections.categories[selected.failure.category]}</strong>
                    {selected.failure.code && (
                      <span className="hint mono">
                        {network.connections.technicalCode}: {selected.failure.code}
                      </span>
                    )}
                  </p>
                )}
                <div className="metric-grid">
                  <ReadField label={network.connections.target} value={`${selected.target_host}:${selected.target_port}`} mono />
                  <ReadField
                    label={network.connections.protocol}
                    value={network.connections.protocols[selected.protocol]}
                  />
                  <ReadField label={network.connections.app} value={selected.app_name ?? "—"} />
                  <ReadField
                    label={network.connections.matchedRule}
                    value={selected.rule_label ?? "—"}
                    mono
                  />
                  <ReadField
                    label={network.connections.actualExit}
                    value={selected.outbound_label ?? "—"}
                    mono
                  />
                  <ReadField label={network.connections.upload} value={formatBytes(selected.upload_bytes)} />
                  <ReadField label={network.connections.download} value={formatBytes(selected.download_bytes)} />
                  <ReadField label={network.connections.duration} value={connectionDuration(selected)} />
                  <ReadField label={network.connections.started} value={formatTime(selected.started_at_ms)} />
                  <ReadField
                    label={network.connections.source}
                    value={`${selected.source_ip}:${selected.source_port}`}
                    mono
                  />
                  <ReadField
                    label={network.connections.resolved}
                    value={selected.resolved_ips.join(", ") || "—"}
                    mono
                  />
                  <ReadField label={network.connections.id} value={selected.id} mono />
                </div>
                {selected.failure?.message && (
                  <p className="hint mono">{selected.failure.message}</p>
                )}
              </aside>
            )}
          </div>

          <div className="secondary-entries">
            <details className="page-more">
              <summary>{network.connections.recentFailures}</summary>
              {!snapshot || snapshot.failures.length === 0 ? (
                <p className="hint">{network.connections.noFailures}</p>
              ) : (
                <ul className="failure-list">
                  {snapshot.failures.map((failure) => (
                    <li key={failure.id}>
                      <span className="mono">{formatTime(failure.at_ms)}</span>
                      <span className="mono">
                        {failure.target_host}:{failure.target_port}
                      </span>
                      <Badge tone={failure.category === "rule_rejected" ? "warn" : "danger"}>
                        {network.connections.categories[failure.category]}
                      </Badge>
                      <span className="hint" title={failure.message ?? undefined}>
                        {failure.message ?? failure.rule_label ?? "—"}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
            </details>
          </div>
          </>
          )}
            </>
          )}
        </>
      )}

      {modulesOpen && (
        <Modal
          title={network.connections.modulesTitle}
          onClose={() => setModulesOpen(false)}
          closeLabel={copy.common.close}
          wide
        >
          <ModulesPanel ui={ui} dict={copy} notify={notify} />
        </Modal>
      )}

      {debugOpen && (
        <Modal
          title={network.connections.debugTitle}
          onClose={() => {
            setDebugOpen(false);
            void refreshHttpsState();
          }}
          closeLabel={copy.common.close}
          wide
        >
          <HttpsDebugCard
            ui={ui}
            dict={copy}
            notify={notify}
            onChanged={() => void refreshHttpsState()}
          />
        </Modal>
      )}

      {confirmTakeOpen && (
        <Modal
          title={network.proxy.system.confirmTitle}
          onClose={() => setConfirmTakeOpen(false)}
          closeLabel={copy.common.close}
          footer={
            <>
              <button
                type="button"
                className="button ghost"
                onClick={() => setConfirmTakeOpen(false)}
              >
                {network.proxy.system.confirmCancel}
              </button>
              <button
                type="button"
                className="button primary"
                disabled={busy}
                onClick={() => {
                  const force = system?.state === "occupied";
                  setConfirmTakeOpen(false);
                  void applySystemProxy(true, force);
                }}
              >
                {network.proxy.system.confirmTake}
              </button>
            </>
          }
        >
          <p className="hint">{network.proxy.system.confirmBody}</p>
          <p className="hint mono">
            {network.proxy.system.occupiedEndpoint}:{" "}
            {(system?.endpoints ?? [])
              .filter((endpoint) => endpoint.enabled)
              .map((endpoint) => `${endpoint.host}:${endpoint.port}`)
              .join(" · ") || "—"}
          </p>
        </Modal>
      )}

      {addOpen && (
        <Modal
          title={manual.label.trim() || network.proxy.addManual}
          subtitle={network.proxy.authHint}
          onClose={() => setAddOpen(false)}
          closeLabel={copy.common.close}
          footer={
            <button
              type="button"
              className="button ghost"
              onClick={() => setAddOpen(false)}
            >
              {copy.common.close}
            </button>
          }
        >
          <div className="tab-row">
            <button
              type="button"
              className={addTab === "manual" ? "button primary small" : "button secondary small"}
              onClick={() => setAddTab("manual")}
            >
              {network.proxy.addManual}
            </button>
            <button
              type="button"
              className={addTab === "import" ? "button primary small" : "button secondary small"}
              onClick={() => setAddTab("import")}
            >
              {network.proxy.importNode}
            </button>
          </div>
          {addTab === "manual" ? (
            <>
              <div className="config-grid">
                <Field label={network.proxy.label}>
                  <input
                    value={manual.label}
                    onChange={(event) =>
                      setManual((current) => ({ ...current, label: event.target.value }))
                    }
                  />
                </Field>
                <Field label={network.proxy.protocol}>
                  <select
                    value={manual.protocol}
                    onChange={(event) =>
                      setManual((current) => ({
                        ...current,
                        protocol: event.target.value as typeof current.protocol,
                      }))
                    }
                  >
                    <option value="http_connect">HTTP CONNECT</option>
                    <option value="socks5">SOCKS5</option>
                    <option value="shadowsocks">Shadowsocks</option>
                  </select>
                </Field>
                <Field label={network.proxy.host}>
                  <input
                    value={manual.host}
                    onChange={(event) =>
                      setManual((current) => ({ ...current, host: event.target.value }))
                    }
                    spellCheck={false}
                  />
                </Field>
                <Field label={network.proxy.portLabel}>
                  <input
                    type="number"
                    value={manual.port}
                    onChange={(event) =>
                      setManual((current) => ({ ...current, port: event.target.value }))
                    }
                  />
                </Field>
                {manual.protocol === "shadowsocks" ? (
                  <Field label={copy.gateway.method}>
                    <select
                      value={manual.method}
                      onChange={(event) =>
                        setManual((current) => ({ ...current, method: event.target.value }))
                      }
                    >
                      {METHODS.map((method) => (
                        <option key={method} value={method}>
                          {method}
                        </option>
                      ))}
                    </select>
                  </Field>
                ) : (
                  <Field label={network.proxy.username}>
                    <input
                      value={manual.username}
                      autoComplete="off"
                      onChange={(event) =>
                        setManual((current) => ({ ...current, username: event.target.value }))
                      }
                    />
                  </Field>
                )}
                <Field label={network.proxy.password} hint={network.proxy.optionalAuth}>
                  <input
                    type="password"
                    value={manual.password}
                    autoComplete="off"
                    onChange={(event) =>
                      setManual((current) => ({ ...current, password: event.target.value }))
                    }
                  />
                </Field>
              </div>
              <button
                type="button"
                className="button primary"
                disabled={busy || !manual.host.trim()}
                onClick={() => void submitNode()}
              >
                {busy
                  ? network.proxy.adding
                  : conflict
                    ? network.proxy.updateNodeOk
                    : network.proxy.add}
              </button>
              {conflict && (
                <div className="notice warn">
                  <strong>{network.proxy.updateNodeTitle}</strong>
                  <span>
                    {network.proxy.updateNodeBody} · {conflict.label} · {conflict.endpoint}
                  </span>
                  <button
                    type="button"
                    className="button ghost small"
                    onClick={() => setConflict(null)}
                  >
                    {network.proxy.updateNodeCancel}
                  </button>
                </div>
              )}
              <p className="hint">{network.proxy.authHint}</p>
            </>
          ) : (
            <>
              <div className="config-grid">
                <Field label={network.proxy.link} hint={network.proxy.linkHint}>
                  <input
                    type="password"
                    value={importLink}
                    onChange={(event) => setImportLink(event.target.value)}
                    spellCheck={false}
                    autoComplete="off"
                    placeholder="ss://… / socks5://… / http://…"
                  />
                </Field>
                <Field label={network.proxy.label}>
                  <input
                    value={importLabel}
                    onChange={(event) => setImportLabel(event.target.value)}
                  />
                </Field>
              </div>
              <button
                type="button"
                className="button primary"
                disabled={busy || !importLink.trim()}
                onClick={() => void importNode()}
              >
                {busy ? network.proxy.importing : network.proxy.import}
              </button>
            </>
          )}
        </Modal>
      )}

      {ruleOpen && (
        <Modal
          title={editingRule ? network.rules.editTitle : network.rules.addOnly}
          subtitle={network.rules.addLead}
          onClose={() => setRuleOpen(false)}
          closeLabel={copy.common.close}
          footer={
            <>
              <button
                type="button"
                className="button ghost"
                onClick={() => setRuleOpen(false)}
              >
                {copy.common.close}
              </button>
              <button
                type="button"
                className="button primary"
                disabled={busy || !ruleValue.trim() || (ruleAction === "outbound" && !ruleOutbound)}
                onClick={() => void submitRule()}
              >
                {editingRule ? network.rules.save : network.rules.add}
              </button>
            </>
          }
        >
          <div className="config-grid">
            <Field label={network.rules.kind}>
              <select
                value={ruleKind}
                onChange={(event) => setRuleKind(event.target.value as GatewayRuleKind)}
              >
                <option value="domain_suffix">{network.rules.kinds.domain_suffix}</option>
                <option value="domain">{network.rules.kinds.domain}</option>
                <option value="ip_cidr">{network.rules.kinds.ip_cidr}</option>
              </select>
            </Field>
            <Field label={network.rules.value} hint={network.rules.ipHint}>
              <input
                value={ruleValue}
                onChange={(event) => setRuleValue(event.target.value)}
                placeholder={ruleKind === "ip_cidr" ? "10.0.0.0/8" : "example.com"}
                spellCheck={false}
              />
            </Field>
            <Field label={network.rules.action}>
              <select
                value={ruleAction}
                onChange={(event) => {
                  const value = event.target.value as typeof ruleAction;
                  setRuleAction(value);
                  if (value === "outbound" && !ruleOutbound) {
                    setRuleOutbound(view?.outbounds.find((outbound) => outbound.enabled)?.id ?? "");
                  }
                }}
              >
                <option value="default_exit">{network.rules.defaultExit}</option>
                <option value="outbound">{network.proxy.nodes}</option>
                <option value="direct">{network.rules.direct}</option>
                <option value="reject">{network.rules.reject}</option>
              </select>
            </Field>
            {ruleAction === "outbound" && (
              <Field label={network.proxy.nodes}>
                <select
                  value={ruleOutbound}
                  onChange={(event) => setRuleOutbound(event.target.value)}
                >
                  {(view?.outbounds ?? [])
                    .filter((outbound) => outbound.enabled)
                    .map((outbound) => (
                      <option key={outbound.id} value={outbound.id}>
                        {outbound.label}
                      </option>
                    ))}
                </select>
              </Field>
            )}
          </div>
        </Modal>
      )}
    </div>
  );
}

function SystemProxyControl(props: {
  ui: DesktopCopy;
  system: SystemProxyStatus | null;
  candidates: DiscoveredProxy[] | null;
  busy: boolean;
  running: boolean;
  onTake: () => void;
  onForceTake: () => void;
  onRestore: (force: boolean) => void;
}) {
  const { ui, system, busy, running } = props;
  const copy = ui.network.proxy.system;
  const state = system?.state ?? "disabled";
  // Four everyday states must be tellable apart at a glance: local-only
  // listening, MeshVia owning the system proxy, someone else owning it, and a
  // restore that failed. A live takeover keeps a journal for crash recovery,
  // so only `recovery_pending` means a previous exit did not restore.
  const recoveryPending = Boolean(system?.recovery_pending);
  const headline = recoveryPending
    ? copy.headline.failed
    : state === "failed"
      ? copy.headline.failed
      : state === "overridden"
        ? copy.headline.overridden
        : state === "occupied"
          ? occupantLabel(ui, system, props.candidates)
          : state === "active"
            ? copy.headline.active
            : running
              ? ui.network.proxy.localOnly
              : copy.headline.disabled;
  const endpoints = (system?.endpoints ?? []).filter((endpoint) => endpoint.enabled);
  const currentText = endpoints
    .map((endpoint) => `${endpoint.protocol} ${endpoint.host}:${endpoint.port}`)
    .join(" · ");
  const tone = recoveryPending || state === "failed"
    ? "danger"
    : state === "occupied" || state === "overridden"
      ? "warn"
      : state === "active"
        ? "ok"
        : "idle";
  const action = (() => {
    if (!system) return null;
    if (recoveryPending) {
      return (
        <button
          type="button"
          className="button primary"
          disabled={busy}
          onClick={() => props.onRestore(true)}
        >
          {copy.retry}
        </button>
      );
    }
    if (state === "active") {
      return (
        <button
          type="button"
          className="button secondary"
          disabled={busy}
          onClick={() => props.onRestore(false)}
        >
          {copy.restore}
        </button>
      );
    }
    if (state === "occupied") {
      return (
        <button
          type="button"
          className="button primary"
          disabled={busy || !running}
          onClick={props.onForceTake}
        >
          {copy.forceTake}
        </button>
      );
    }
    if (state === "overridden" || state === "failed") {
      return (
        <button
          type="button"
          className="button primary"
          disabled={busy}
          onClick={() => props.onRestore(true)}
        >
          {copy.retry}
        </button>
      );
    }
    if (state === "unsupported") return null;
    return (
      <button
        type="button"
        className="button primary"
        disabled={busy || !running || !system.supported}
        onClick={props.onTake}
      >
        {copy.take}
      </button>
    );
  })();

  return (
    <div className={`sysproxy-main tone-${tone} state-${state}`}>
      <div className="sysproxy-headline">
        <span className={`state-dot ${tone}`} aria-hidden="true" />
        <strong>{headline}</strong>
        <span className="hint">
          {system
            ? `${copy.current}: ${currentText || "—"}`
            : ui.common.loading}
        </span>
      </div>
      {action}
      {recoveryPending && (
        <p className="hint danger-text">{copy.pendingRestore}</p>
      )}
      {system?.detail && tone !== "ok" && <p className="hint">{system.detail}</p>}
      {system?.error && (
        <p className="hint danger-text">{system.error.context ?? system.error.code}</p>
      )}
      {!running && <p className="hint">{copy.notRunning}</p>}
    </div>
  );
}
