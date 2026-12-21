import { useCallback, useEffect, useState } from "react";
import { api } from "./api";
import type { Dict } from "./copy";
import type { DesktopCopy } from "./desktopCopy";
import { errorText, formatTime } from "./format";
import type {
  HttpRequestView,
  HttpsDebugView,
  ModuleEntryView,
  ModulePreviewView,
  ModuleSetView,
} from "./types";
import { Badge, Card, Field, Modal, ReadField } from "./ui";

type Notify = (message: string, tone?: "ok" | "warn" | "danger") => void;

/** Which list the Connections page is showing. */
export type ConnectionView = "connections" | "http";

function failureKindLabel(ui: DesktopCopy, kind: string | null): string {
  if (!kind) return "";
  const map = ui.network.connections.httpFailureKinds as Record<string, string>;
  return map[kind] ?? kind;
}

function scriptOutcomeLabel(ui: DesktopCopy, outcome: string): string {
  const map = ui.network.connections.httpScriptOutcomes as Record<string, string>;
  return map[outcome] ?? outcome;
}

function prettyJson(text: string): string {
  try {
    return JSON.stringify(JSON.parse(text), null, 2);
  } catch {
    return text;
  }
}

/**
 * Opt-in HTTPS debugging controls.
 *
 * The card never claims interception is working: it reports the CA state, the
 * exact authorized hosts, and the real capture counters. Host authorization is
 * a separate, explicit text list because a module can never widen it.
 */
export function HttpsDebugCard(props: {
  ui: DesktopCopy;
  /** Full i18n dictionary, needed for `errorText`. */
  dict: Dict;
  notify: Notify;
  onChanged?: () => void;
}) {
  const { ui, dict, notify } = props;
  const copy = ui.network.connections;
  const [view, setView] = useState<HttpsDebugView | null>(null);
  const [hosts, setHosts] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [confirmRemove, setConfirmRemove] = useState(false);

  const refresh = useCallback(async () => {
    try {
      const next = await api.httpsDebugView();
      setView(next);
      setHosts(next.settings.authorized_hosts.join("\n"));
      setError(null);
    } catch (next) {
      setError(next);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const apply = useCallback(
    async (
      run: () => Promise<HttpsDebugView>,
      message: string,
      tone: "ok" | "warn" | "danger" = "ok",
    ) => {
      setBusy(true);
      try {
        const next = await run();
        setView(next);
        setHosts(next.settings.authorized_hosts.join("\n"));
        setError(null);
        notify(message, tone);
        props.onChanged?.();
      } catch (next) {
        setError(next);
      } finally {
        setBusy(false);
      }
    },
    [notify, props],
  );

  const saveSettings = useCallback(
    async (enabled: boolean, nextHosts?: string[]) => {
      const parsed = (nextHosts ?? hosts.split("\n"))
        .map((line) => line.trim())
        .filter((line) => line.length > 0);
      await apply(
        () =>
          api.httpsDebugSetSettings({
            enabled,
            authorized_hosts: parsed,
            max_body_bytes: view?.settings.max_body_bytes ?? 262144,
          }),
        ui.common.save,
      );
    },
    [apply, hosts, ui.common.save, view?.settings.max_body_bytes],
  );

  if (!view) {
    return (
      <Card title={copy.debugTitle}>
        {error !== null ? (
          <p className="hint danger-text">{errorText(error, dict)}</p>
        ) : (
          <p className="hint">{ui.common.loading}</p>
        )}
      </Card>
    );
  }

  return (
    <Card
      title={copy.debugTitle}
      subtitle={copy.debugLead}
      actions={
        <span className="badge-row">
          <Badge tone={view.settings.enabled ? "ok" : "idle"}>
            {view.settings.enabled ? copy.debugEnabledState : copy.debugDisabledState}
          </Badge>
          <Badge tone={view.ca_present ? (view.settings.enabled ? "ok" : "idle") : "warn"}>
            {view.ca_present ? copy.debugCaPresent : copy.debugCaMissing}
          </Badge>
        </span>
      }
    >
      {error !== null && <p className="hint danger-text">{errorText(error, dict)}</p>}

      <label className="toggle">
        <input
          type="checkbox"
          checked={view.settings.enabled}
          disabled={busy || !view.ca_present}
          onChange={(event) => void saveSettings(event.target.checked)}
        />
        <span className="toggle-track" aria-hidden="true">
          <span className="toggle-dot" />
        </span>
        <span className="toggle-text">
          <strong>{copy.debugSwitch}</strong>
          <small>{copy.debugLead}</small>
        </span>
      </label>

      <div className="metric-grid">
        <ReadField
          label={copy.debugCa}
          value={view.ca_present ? copy.debugCaPresent : copy.debugCaMissing}
        />
        <ReadField
          label={copy.debugFingerprint}
          value={view.ca_fingerprint ?? "—"}
          mono
        />
        <ReadField label={copy.httpCaptured} value={view.captured_requests} />
        <ReadField
          label={copy.httpAuthorizedScope}
          value={
            view.settings.authorized_hosts.join(" · ") || copy.httpNoAuthorizedHosts
          }
          mono
        />
      </div>
      <p className="hint">{copy.debugTrustHint}</p>

      <div className="row-buttons">
        <button
          type="button"
          className="button secondary small"
          disabled={busy}
          onClick={() =>
            void apply(api.httpsDebugGenerateCa, copy.debugGenerate)
          }
        >
          {copy.debugGenerate}
        </button>
        <button
          type="button"
          className="button secondary small danger-text"
          disabled={busy || !view.ca_present}
          onClick={() => setConfirmRemove(true)}
        >
          {copy.debugRemove}
        </button>
        {view.ca_cert_pem && (
          <button
            type="button"
            className="button ghost small"
            onClick={() => {
              void navigator.clipboard
                ?.writeText(view.ca_cert_pem ?? "")
                .then(() => notify(ui.common.copied, "ok"))
                .catch(() => undefined);
            }}
          >
            {ui.common.copy}
          </button>
        )}
      </div>

      <Field label={copy.debugHosts} hint={copy.debugHostHint}>
        <textarea
          rows={3}
          value={hosts}
          disabled={busy}
          onChange={(event) => setHosts(event.target.value)}
          placeholder="app.test.local"
        />
      </Field>
      <div className="row-buttons">
        <button
          type="button"
          className="button primary small"
          disabled={busy}
          onClick={() => void saveSettings(view.settings.enabled)}
        >
          {copy.debugSave}
        </button>
      </div>

      <details className="page-more">
        <summary>{copy.debugLimitations}</summary>
        <ul className="hint">
          {view.limitations.map((line) => (
            <li key={line}>{line}</li>
          ))}
        </ul>
      </details>

      {confirmRemove && (
        <Modal
          title={copy.debugRemove}
          onClose={() => setConfirmRemove(false)}
          closeLabel={ui.common.close}
          footer={
            <>
              <button
                type="button"
                className="button ghost"
                onClick={() => setConfirmRemove(false)}
              >
                {ui.common.cancel}
              </button>
              <button
                type="button"
                className="button primary danger-text"
                disabled={busy}
                onClick={() => {
                  setConfirmRemove(false);
                  void apply(api.httpsDebugRemoveCa, copy.debugRemove, "warn");
                }}
              >
                {copy.debugRemove}
              </button>
            </>
          }
        >
          <p className="hint">{copy.debugRemoveConfirm}</p>
        </Modal>
      )}
    </Card>
  );
}

/** HTTP request list with a persistent detail sidebar. */
export function HttpRequestsPanel(props: {
  ui: DesktopCopy;
  dict: Dict;
  debugOn: boolean;
  onOpenDebug?: () => void;
  onOpenModules?: () => void;
}) {
  const { ui, dict } = props;
  const copy = ui.network.connections;
  const [requests, setRequests] = useState<HttpRequestView[]>([]);
  const [debugView, setDebugView] = useState<HttpsDebugView | null>(null);
  const [moduleView, setModuleView] = useState<ModuleSetView | null>(null);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [error, setError] = useState<unknown>(null);

  const refresh = useCallback(async () => {
    try {
      const [nextRequests, nextDebug, nextModules] = await Promise.all([
        api.httpsDebugRequests(),
        api.httpsDebugView(),
        api.moduleView(),
      ]);
      setRequests(nextRequests);
      setDebugView(nextDebug);
      setModuleView(nextModules);
      setError(null);
    } catch (next) {
      setError(next);
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 1000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  // Re-look-up by id so a refresh never closes an open detail.
  const selected = requests.find((request) => request.id === selectedId) ?? null;
  const activeModules =
    moduleView?.modules.filter((module) => module.active) ?? [];
  const captureOn = debugView?.settings.enabled ?? props.debugOn;

  return (
    <>
      {error !== null && <p className="hint danger-text">{errorText(error, dict)}</p>}
      <div className="connection-toolbar http-scope-summary">
        <Badge tone={captureOn ? "ok" : "idle"}>
          {copy.httpCaptureState}:{" "}
          {captureOn ? copy.debugEnabledState : copy.debugDisabledState}
        </Badge>
        <span className="hint">
          {copy.httpAuthorizedScope}:{" "}
          <span className="mono">
            {debugView?.settings.authorized_hosts.join(" · ") ||
              copy.httpNoAuthorizedHosts}
          </span>
        </span>
        <span className="hint">
          {copy.httpActiveModules}:{" "}
          <strong>
            {activeModules.map((module) => module.name).join(" · ") || "—"}
          </strong>
        </span>
        <span className="toolbar-spacer" />
        {props.onOpenDebug && (
          <button
            type="button"
            className="button secondary small"
            onClick={props.onOpenDebug}
          >
            {copy.debugTitle}
          </button>
        )}
        {props.onOpenModules && (
          <button
            type="button"
            className="button secondary small"
            onClick={props.onOpenModules}
          >
            {copy.modules}
          </button>
        )}
      </div>
      <div className="connection-toolbar">
        <span className="hint">
          {copy.httpCaptured} {requests.length}
        </span>
        <button
          type="button"
          className="button secondary small"
          onClick={() => void refresh()}
        >
          {ui.common.refresh}
        </button>
        <button
          type="button"
          className="button secondary small danger-text"
          onClick={async () => {
            await api.httpsDebugClearCapture();
            setSelectedId(null);
            await refresh();
          }}
        >
          {copy.httpClear}
        </button>
      </div>

      <div className={selected ? "connections-layout with-detail" : "connections-layout"}>
        <Card title={copy.httpTitle}>
          {requests.length === 0 ? (
            <div className="empty-state">
              <strong>{copy.httpEmpty}</strong>
              <p className="hint">{captureOn ? copy.httpLead : copy.debugLead}</p>
            </div>
          ) : (
            <div className="connection-scroll">
              <ul className="connection-list">
                {requests.map((request) => {
                  const scriptFailed = request.scripts.some((script) => script.error);
                  const failureLabel = failureKindLabel(ui, request.failure_kind);
                  return (
                    <li
                      key={request.id}
                      className={
                        request.id === selectedId
                          ? "connection-row selected"
                          : "connection-row"
                      }
                    >
                      <span className="conn-target mono" title={request.url}>
                        <span className="http-target-line">
                          <Badge tone="idle">{request.method}</Badge>
                          <strong>{request.host}</strong>
                        </span>
                        <span className="conn-protocol">{request.url}</span>
                      </span>
                      <span className="conn-traffic">
                        <strong>{request.status ?? "—"}</strong>
                        <span className="hint">{request.duration_ms} ms</span>
                      </span>
                      <span className="conn-exit">
                        <strong>{request.outbound_label}</strong>
                        <span className="hint" title={request.rule_label}>
                          {request.rule_label}
                        </span>
                      </span>
                      <span className="conn-status">
                        <Badge
                          tone={
                            request.failure
                              ? "danger"
                              : scriptFailed
                                ? "warn"
                                : request.modules.length > 0
                                  ? "ok"
                                  : "idle"
                          }
                        >
                          {request.failure
                            ? failureLabel || copy.httpFailure
                            : scriptFailed
                              ? `${copy.httpScriptFailed} · ${
                                  request.modules.join(" · ") || "—"
                                }`
                              : request.modules.length > 0
                                ? request.modules.join(" · ")
                                : copy.httpNoScripts}
                        </Badge>
                      </span>
                      <span className="conn-actions">
                        <button
                          type="button"
                          className="button secondary small"
                          aria-pressed={request.id === selectedId}
                          onClick={() =>
                            setSelectedId(request.id === selectedId ? null : request.id)
                          }
                        >
                          {ui.common.viewDetails}
                        </button>
                      </span>
                    </li>
                  );
                })}
              </ul>
            </div>
          )}
        </Card>

        {selected && (
          <aside className="connection-detail" aria-label={copy.httpTitle}>
            <div className="detail-head">
              <h2>
                {selected.method} {selected.host} · {selected.status ?? "—"}
              </h2>
              <button
                type="button"
                className="button ghost small"
                onClick={() => setSelectedId(null)}
              >
                {copy.closeDetail}
              </button>
            </div>
            {selected.failure && (
              <p className="detail-failure">
                <strong>
                  {copy.httpFailure}
                  {selected.failure_kind
                    ? ` · ${failureKindLabel(ui, selected.failure_kind)}`
                    : ""}
                </strong>
                <span className="hint">{selected.failure}</span>
              </p>
            )}
            <div className="metric-grid">
              <ReadField label={copy.httpUrl} value={selected.url} mono />
              <ReadField
                label={copy.httpStatus}
                value={selected.status ?? "—"}
                mono
              />
              <ReadField
                label={copy.httpDuration}
                value={`${selected.duration_ms} ms`}
              />
              <ReadField
                label={copy.matchedRule}
                value={selected.rule_label}
                mono
              />
              <ReadField
                label={copy.actualExit}
                value={selected.outbound_label}
                mono
              />
              <ReadField
                label={copy.httpModules}
                value={selected.modules.join(" · ") || "—"}
              />
              <ReadField
                label={copy.started}
                value={formatTime(selected.started_at_ms)}
              />
            </div>

            <details className="page-more" open>
              <summary>
                {copy.httpScripts} · {copy.httpRewriteResult}
              </summary>
              {selected.scripts.length === 0 ? (
                <p className="hint">{copy.httpNoScripts}</p>
              ) : (
                <ul className="failure-list">
                  {selected.scripts.map((script, index) => (
                    <li key={`${script.module}-${script.script}-${index}`}>
                      <Badge
                        tone={
                          script.error
                            ? "danger"
                            : script.outcome === "applied"
                              ? "ok"
                              : "idle"
                        }
                      >
                        {scriptOutcomeLabel(ui, script.outcome)}
                      </Badge>
                      <span className="mono">
                        {script.module} / {script.script}
                      </span>
                      <span className="hint">
                        {script.stage} · {script.duration_ms} ms
                        {script.changed.length > 0
                          ? ` · ${copy.httpRewriteResult}: ${script.changed.join(", ")}`
                          : ""}
                      </span>
                      {script.error && (
                        <span className="hint danger-text">{script.error}</span>
                      )}
                      {script.notes.length > 0 && (
                        <span className="hint">{script.notes.join(" · ")}</span>
                      )}
                      {script.unsupported.length > 0 && (
                        <span className="hint">
                          {script.unsupported.join(", ")}
                        </span>
                      )}
                    </li>
                  ))}
                </ul>
              )}
            </details>

            <HeaderList title={copy.httpRequestHeaders} pairs={selected.request_headers} />
            {selected.request_body && (
              <div className="detail-body">
                <strong>{copy.httpRequestBody}</strong>
                {selected.request_body_truncated && (
                  <span className="hint">{copy.httpTruncated}</span>
                )}
                <pre className="mono">{prettyJson(selected.request_body)}</pre>
              </div>
            )}

            <HeaderList
              title={copy.httpResponseHeaders}
              pairs={selected.response_headers}
            />
            {selected.response_body && (
              <div className="detail-body">
                <strong>{copy.httpResponseBody}</strong>
                <pre className="mono">{prettyJson(selected.response_body)}</pre>
              </div>
            )}

            {selected.notes.length > 0 && (
              <details className="page-more" open>
                <summary>{copy.httpNotes}</summary>
                <ul className="hint">
                  {selected.notes.map((note) => (
                    <li key={note}>{note}</li>
                  ))}
                </ul>
              </details>
            )}
            {selected.body_redacted && <p className="hint">{copy.httpRedacted}</p>}
          </aside>
        )}
      </div>
    </>
  );
}

function HeaderList(props: {
  title: string;
  pairs: { name: string; value: string }[];
}) {
  if (props.pairs.length === 0) return null;
  return (
    <details className="page-more">
      <summary>
        {props.title} ({props.pairs.length})
      </summary>
      <ul className="hint mono">
        {props.pairs.map((pair, index) => (
          <li key={`${pair.name}-${index}`}>
            {pair.name}: {pair.value}
          </li>
        ))}
      </ul>
    </details>
  );
}

/** Local `.sgmodule` import, preview and atomic enable/disable. */
export function ModulesPanel(props: { ui: DesktopCopy; dict: Dict; notify: Notify }) {
  const { ui, dict, notify } = props;
  const copy = ui.network.connections;
  const [modules, setModules] = useState<ModuleSetView | null>(null);
  const [text, setText] = useState("");
  const [preview, setPreview] = useState<ModulePreviewView | null>(null);
  const [confirmEnable, setConfirmEnable] = useState<ModuleEntryView | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);

  const refresh = useCallback(async () => {
    try {
      setModules(await api.moduleView());
      setError(null);
    } catch (next) {
      setError(next);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const setEnabled = useCallback(
    async (id: string, enabled: boolean) => {
      setBusy(true);
      try {
        const next = await api.moduleSetEnabled(id, enabled);
        setModules(next);
        setError(null);
        setConfirmEnable(null);
        const module = next.modules.find((entry) => entry.id === id);
        if (enabled) {
          notify(
            `${copy.modulesEnabledNotice}: ${
              module?.effective.join(" · ") || copy.modulesNoEffectiveCapability
            }`,
            "ok",
          );
        } else {
          notify(copy.modulesDisabledNotice, "ok");
        }
      } catch (nextError) {
        setError(nextError);
      } finally {
        setBusy(false);
      }
    },
    [copy, notify],
  );

  return (
    <Card title={copy.modulesTitle} subtitle={copy.modulesLead}>
      {error !== null && <p className="hint danger-text">{errorText(error, dict)}</p>}

      {modules && modules.modules.length > 0 ? (
        <ul className="failure-list">
          {modules.modules.map((module) => (
            <li key={module.id}>
              <Badge tone={module.active ? "ok" : "idle"}>
                {module.active ? copy.modulesActive : copy.modulesInactive}
              </Badge>
              <span className="mono">{module.name}</span>
              <span className="hint">
                {copy.modulesRules} {module.rules} · {copy.modulesScripts}{" "}
                {module.scripts} · {copy.modulesUnsupported} {module.unsupported}
              </span>
              <span className="hint mono">{module.hosts.join(" · ") || "—"}</span>
              <span className="hint">
                {copy.modulesEffective}: {module.effective.join(" · ")}
              </span>
              {module.rules > 0 && (
                <span className="hint">
                  <Badge tone="warn">{copy.modulesRulePreviewBadge}</Badge>{" "}
                  [Rule] {module.rules}
                </span>
              )}
              {module.unsupported > 0 && (
                <span className="hint">
                  <Badge tone="idle">{copy.modulesHeaderUnsupportedBadge}</Badge>{" "}
                  {copy.modulesHeaderStatus}: {module.header_status}
                </span>
              )}
              {module.external_resources.length > 0 && (
                <span className="hint danger-text">
                  {copy.modulesExternal}: {module.external_resources.join(" · ")}
                </span>
              )}
              {module.error && (
                <span className="hint danger-text">{module.error}</span>
              )}
              <span className="conn-actions">
                <button
                  type="button"
                  className="button secondary small"
                  disabled={busy}
                  onClick={() => {
                    if (module.enabled) {
                      void setEnabled(module.id, false);
                    } else {
                      setConfirmEnable(module);
                    }
                  }}
                >
                  {module.enabled ? copy.modulesDisable : copy.modulesEnable}
                </button>
                <button
                  type="button"
                  className="button secondary small danger-text"
                  disabled={busy}
                  onClick={async () => {
                    setBusy(true);
                    try {
                      setModules(await api.moduleRemove(module.id));
                      setError(null);
                    } catch (next) {
                      setError(next);
                    } finally {
                      setBusy(false);
                    }
                  }}
                >
                  {copy.modulesRemove}
                </button>
              </span>
            </li>
          ))}
        </ul>
      ) : (
        <p className="hint">{copy.modulesEmpty}</p>
      )}

      <Field label={copy.modulesPaste} hint={copy.modulesLead}>
        <textarea
          rows={6}
          className="mono"
          value={text}
          onChange={(event) => {
            setText(event.target.value);
            setPreview(null);
          }}
          placeholder={"#!name=示例模块\n[Rule]\nDOMAIN,app.test.local,PROXY"}
        />
      </Field>
      <div className="row-buttons">
        <button
          type="button"
          className="button secondary small"
          disabled={busy || text.trim().length === 0}
          onClick={async () => {
            setBusy(true);
            try {
              setPreview(await api.modulePreview(text));
              setError(null);
            } catch (next) {
              setError(next);
              setPreview(null);
            } finally {
              setBusy(false);
            }
          }}
        >
          {copy.modulesPreview}
        </button>
        <button
          type="button"
          className="button primary small"
          disabled={busy || !preview || !preview.can_enable}
          onClick={async () => {
            setBusy(true);
            try {
              setModules(await api.moduleImport(text));
              setPreview(null);
              setText("");
              setError(null);
              notify(copy.modulesConfirmImport, "ok");
            } catch (next) {
              setError(next);
            } finally {
              setBusy(false);
            }
          }}
        >
          {copy.modulesConfirmImport}
        </button>
      </div>

      {preview && (
        <div className="module-preview">
          <ReadField label={copy.modulesTitle} value={preview.name} />
          {preview.description && (
            <p className="hint">{preview.description}</p>
          )}
          <ReadField
            label={`${copy.modulesEffective}（${copy.modulesCapabilitiesTitle}）`}
            value={preview.effective.join(" · ") || copy.modulesNoEffectiveCapability}
          />
          <ReadField
            label={copy.modulesRuleStatus}
            value={preview.rule_status}
          />
          {preview.rule_lines.length > 0 && (
            <div className="detail-body">
              <span>
                <Badge tone="warn">{copy.modulesRulePreviewBadge}</Badge>
              </span>
              <ul className="hint mono">
                {preview.rule_lines.map((line) => (
                  <li key={line}>{line}</li>
                ))}
              </ul>
            </div>
          )}
          <ReadField
            label={copy.modulesHeaderStatus}
            value={preview.header_status}
          />
          {preview.preview_only.length > 0 && (
            <p className="hint">
              {copy.modulesPreviewOnly}: {preview.preview_only.join(" · ")}
            </p>
          )}
          <ReadField
            label={copy.modulesHosts}
            value={preview.requested_hosts.join(" · ") || "—"}
            mono
          />
          {preview.unauthorized_hosts.length > 0 && (
            <p className="hint">
              {copy.modulesUnauthorizedHosts}:{" "}
              {preview.unauthorized_hosts.join(" · ")}
            </p>
          )}
          {preview.script_previews.length > 0 && (
            <ul className="hint">
              {preview.script_previews.map((script) => (
                <li key={`${script.name}-${script.stage}`}>
                  <Badge tone={script.supported ? "ok" : "warn"}>
                    {script.stage}
                  </Badge>{" "}
                  {script.name} · {script.notes.join(" ")}
                </li>
              ))}
            </ul>
          )}
          {preview.unsupported.length > 0 && (
            <details className="page-more" open>
              <summary>
                {copy.modulesUnsupported} ({preview.unsupported.length})
              </summary>
              <ul className="hint">
                {preview.unsupported.map((line) => (
                  <li key={`${line.line}-${line.reason}`}>
                    第 {line.line} 行：{line.reason}
                  </li>
                ))}
              </ul>
            </details>
          )}
          {preview.blockers.map((blocker) => (
            <p className="hint danger-text" key={blocker}>
              {copy.modulesBlockers}: {blocker}
            </p>
          ))}
          {preview.warnings.map((warning) => (
            <p className="hint" key={warning}>
              {copy.modulesWarnings}: {warning}
            </p>
          ))}
        </div>
      )}

      {confirmEnable && (
        <Modal
          title={copy.modulesEnableConfirmTitle}
          onClose={() => setConfirmEnable(null)}
          closeLabel={ui.common.close}
          footer={
            <>
              <button
                type="button"
                className="button ghost"
                onClick={() => setConfirmEnable(null)}
              >
                {ui.common.cancel}
              </button>
              <button
                type="button"
                className="button primary"
                disabled={busy}
                onClick={() => void setEnabled(confirmEnable.id, true)}
              >
                {copy.modulesEnableConfirm}
              </button>
            </>
          }
        >
          <p className="hint">{copy.modulesEnableConfirmBody}</p>
          <div className="module-preview">
            <ReadField
              label={copy.modulesEffective}
              value={
                confirmEnable.effective.join(" · ") ||
                copy.modulesNoEffectiveCapability
              }
            />
            <ReadField
              label={copy.modulesRuleStatus}
              value={confirmEnable.rule_status}
            />
            <ReadField
              label={copy.modulesHeaderStatus}
              value={confirmEnable.header_status}
            />
            {confirmEnable.preview_only.length > 0 && (
              <p className="hint">
                {copy.modulesPreviewOnly}: {confirmEnable.preview_only.join(" · ")}
              </p>
            )}
            {confirmEnable.unsupported > 0 && (
              <p className="hint">
                {copy.modulesUnsupported}: {confirmEnable.unsupported}
              </p>
            )}
          </div>
        </Modal>
      )}
    </Card>
  );
}
