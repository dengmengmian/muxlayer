import { useEffect, useRef, useState } from "react";
import { api } from "./api";
import type { Dict } from "./copy";
import { errorText, formatTime, shortId } from "./format";
import type {
  DesktopSnapshot,
  ExitApplicationStatus,
  ExitGrantStatus,
  ExitNodeAdvertisementView,
  RemoteExitView,
} from "./types";
import { Badge, Card, Field, Modal, ReadField, Toggle } from "./ui";

type Notify = (message: string, tone?: "ok" | "warn" | "danger") => void;

function availabilityTone(
  availability: ExitNodeAdvertisementView["availability"],
): "ok" | "idle" | "warn" | "danger" {
  if (availability === "data_plane_ready") return "warn";
  if (availability === "withdrawn" || availability === "expired" || availability === "unsupported_type") {
    return "danger";
  }
  return "idle";
}

function applicationTone(status: ExitApplicationStatus): "ok" | "idle" | "warn" | "danger" {
  if (status === "approved") return "warn";
  if (status === "denied" || status === "revoked" || status === "withdrawn" || status === "expired") {
    return "danger";
  }
  return "idle";
}

function grantTone(status: ExitGrantStatus): "ok" | "idle" | "warn" | "danger" {
  if (status === "active") return "warn";
  if (status === "revoked" || status === "expired" || status === "withdrawn") return "danger";
  return "idle";
}

function statusLabel(copy: Dict, value: string): string {
  return (copy.exit.statuses as Record<string, string>)[value] ?? value;
}

function consumerEnabled(view: RemoteExitView, egressId: string): boolean {
  if (view.session.state !== "active" || view.session.role !== "consumer") return false;
  const grant = view.grants.find(
    (candidate) =>
      candidate.status === "active" &&
      candidate.consumer_device_id === view.local_device_id &&
      candidate.egress_id === egressId,
  );
  return grant !== undefined && view.session.grant_id === grant.grant_id;
}

export function ExitPage(props: {
  snapshot: DesktopSnapshot;
  copy: Dict;
  notify: Notify;
  onChanged: () => void;
}) {
  const { snapshot, copy, notify } = props;
  const networks = snapshot.networks;
  const [networkId, setNetworkId] = useState(networks[0]?.network_id ?? "");
  const [view, setView] = useState<RemoteExitView | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [display, setDisplay] = useState("");
  const [scope, setScope] = useState("");
  const [egress, setEgress] = useState("");
  const [reload, setReload] = useState(0);
  const [confirmAction, setConfirmAction] = useState<"publish" | "withdraw" | null>(null);
  const actionEpoch = useRef(0);

  useEffect(() => {
    if (networks.length === 0) return;
    if (!networks.some((network) => network.network_id === networkId)) {
      setNetworkId(networks[0].network_id);
      setView(null);
    }
  }, [networks, networkId]);

  useEffect(() => {
    if (!networkId) {
      setView(null);
      return;
    }
    let active = true;
    api
      .exitNodeView(networkId)
      .then((next) => {
        if (!active) return;
        setView(next);
        setError(null);
        setDisplay(
          (current) =>
            current ||
            next.nodes.find((node) => node.provider_device_id === next.local_device_id)
              ?.advertisement.body.display_name ||
            "",
        );
      })
      .catch((next) => {
        if (active) setError(next);
      });
    return () => {
      active = false;
    };
  }, [networkId, reload]);

  useEffect(() => {
    if (!view) return;
    const own = view.nodes.find((node) => node.provider_device_id === view.local_device_id);
    setScope((current) => {
      if (current) return current;
      if (own && own.advertisement.body.route_scope.prefixes.length > 0) {
        return own.advertisement.body.route_scope.prefixes
          .map((prefix) => `${prefix.address}/${prefix.prefix_len}`)
          .join(", ");
      }
      return "1.1.1.1/32, 10.9.9.1/32, 162.159.140.220/32, 34.160.111.145/32";
    });
    setEgress((current) => {
      if (current) return current;
      const advertised = own?.advertisement.body.capabilities.egress?.interface;
      if (advertised) return advertised;
      const primary =
        view.physical_interfaces.find((item) => item.primary) ?? view.physical_interfaces[0];
      return primary?.name ?? "";
    });
  }, [view]);

  const run = async (
    label: string,
    action: () => Promise<RemoteExitView>,
    success: string,
  ) => {
    const epoch = ++actionEpoch.current;
    setBusy(label);
    setError(null);
    try {
      const next = await action();
      if (epoch !== actionEpoch.current) return;
      setView(next);
      notify(success);
      props.onChanged();
    } catch (next) {
      if (epoch !== actionEpoch.current) return;
      setError(next);
      notify(errorText(next, copy), "danger");
    } finally {
      if (epoch === actionEpoch.current) setBusy(null);
    }
  };

  if (networks.length === 0) {
    return <div className="notice">{copy.exit.noNetworks}</div>;
  }

  const ownNode = view?.nodes.find((node) => node.provider_device_id === view.local_device_id);
  const otherNodes =
    view?.nodes.filter((node) => node.provider_device_id !== view.local_device_id) ?? [];
  const enabledEgressId = view
    ? (otherNodes.find((node) => consumerEnabled(view, node.egress_id))?.egress_id ?? null)
    : null;
  const meshReady =
    snapshot.session.state === "connected" || snapshot.session.state === "degraded";
  const sessionActive = view?.session.state === "active";
  const sessionTone =
    view?.session.state === "active"
      ? "ok"
      : view?.session.state === "recovering" ||
          view?.session.state === "degraded" ||
          view?.session.state === "activating"
        ? "warn"
        : "danger";
  const sessionLive =
    view !== null &&
    view.session.state !== "stopped" &&
    view.session.state !== "revoked" &&
    view.session.state !== "expired";
  const sessionRole = view?.session.role;
  const myApplications =
    view?.applications.filter(
      (application) => application.consumer_device_id === view.local_device_id,
    ) ?? [];

  return (
    <div className="page">
      <div className="page-bar">
        <select
          aria-label={copy.exit.network}
          value={networkId}
          onChange={(event) => setNetworkId(event.target.value)}
        >
          {networks.map((network) => (
            <option key={network.network_id} value={network.network_id}>
              {network.name} · {shortId(network.network_id, 8)}
            </option>
          ))}
        </select>
        <button
          type="button"
          className="button ghost small"
          onClick={() => setReload((value) => value + 1)}
        >
          {copy.exit.refresh}
        </button>
        {(view === null || error !== null) && (
          <button
            type="button"
            className="button danger small"
            disabled={busy === "restore-stop"}
            onClick={() =>
              void run(
                "restore-stop",
                () => api.exitSessionStop(networkId),
                copy.exit.sessionStopped,
              )
            }
          >
            {copy.exit.stopToRestore}
          </button>
        )}
      </div>
      <div className="notice">
          <strong>
            {view ? copy.exit.platformStates[view.data_plane_state] : copy.exit.unavailable}
          </strong>
          <p>{view?.data_plane_detail ?? copy.exit.unavailable}</p>
        </div>
        {view?.helper_blocked && (
          <div className="error-box" role="alert">
            <strong>{copy.exit.helperBlocked}</strong>
            <p>{view.blocked_reason ?? copy.exit.stopToRestore}</p>
            <button
              type="button"
              className="button danger"
              disabled={busy !== null}
              onClick={() =>
                void run(
                  "blocked-stop",
                  () => api.exitSessionStop(networkId),
                  copy.exit.sessionStopped,
                )
              }
            >
              {copy.exit.stopToRestore}
            </button>
          </div>
        )}
        {error !== null && (
          <div className="error-box" role="alert">
            <strong>{copy.exit.loadFailed}</strong>
            <p>{errorText(error, copy)}</p>
          </div>
        )}
        {!meshReady && <div className="notice">{copy.exit.sessionRequiresMesh}</div>}
        {view && view.session.state !== "stopped" && (
          <div className="stack tight">
            <div className="inline-actions">
              <strong>{copy.exit.session}</strong>
              <Badge tone={sessionTone}>
                {(copy.exit.sessionStates as Record<string, string>)[view.session.state] ??
                  view.session.state}
              </Badge>
            </div>
            <ReadField label={copy.exit.sessionDetail} value={view.session.detail} />
            {view.session.expires_at_ms && (
              <ReadField label={copy.exit.expires} value={formatTime(view.session.expires_at_ms)} />
            )}
            {view.session.error != null && (
              <div className="error-box" role="alert">
                <strong>{copy.exit.sessionFailed}</strong>
                <p>{errorText(view.session.error, copy)}</p>
              </div>
            )}
            {sessionLive && sessionRole === "consumer" && enabledEgressId === null && (
              <button
                type="button"
                className="button danger"
                disabled={busy !== null}
                onClick={() =>
                  void run(
                    "session-stop",
                    () => api.exitSessionStop(networkId),
                    copy.exit.sessionStopped,
                  )
                }
              >
                {copy.exit.disableConsumer}
              </button>
            )}
          </div>
        )}

      <section className="page-section">
        <h2>{copy.exit.provider}</h2>
        <div className="page-block">
          <Toggle
            checked={view?.provider_enabled ?? false}
            disabled={busy !== null || view === null}
            onChange={(checked) =>
              void run(
                "provider-set",
                () => api.exitProviderSet(networkId, checked),
                checked ? copy.exit.providerEnabledOn : copy.exit.providerEnabledOff,
              )
            }
            label={copy.exit.allowProvider}
          />
          {view?.provider_enabled && (
            <>
              <div className="notice">
                {ownNode ? copy.exit.providerEnabledDetail : copy.exit.providerWaiting}
              </div>
              <Toggle
                checked={view.provider_full_tunnel}
                disabled={busy !== null}
                onChange={(checked) =>
                  void run(
                    "provider-mode",
                    () => api.exitProviderModeSet(networkId, checked),
                    checked ? copy.exit.providerModeFull : copy.exit.providerModeTest,
                  )
                }
                label={copy.exit.providerModeFull}
              />
              <p className="field-hint">{copy.exit.providerModeHint}</p>
            </>
          )}
          {view?.active_exit?.full_tunnel && (
            <div className="notice">
              <strong>{copy.exit.fullTunnelActive}</strong>
              <p>
                {copy.exit.fullTunnelDns}: {(view.active_exit.dns_servers ?? []).join(", ") || "—"}
              </p>
              <p>
                {copy.exit.fullTunnelExcluded}:{" "}
                {(view.active_exit.exclude_routes ?? [])
                  .map((prefix) => `${prefix.address}/${prefix.prefix_len}`)
                  .join(", ") || "—"}
              </p>
            </div>
          )}
          {sessionActive && sessionRole === "provider" && (
            <div className="notice">{copy.exit.providerActiveDetail}</div>
          )}
        </div>
      </section>

      <section className="page-section">
        <h2>{copy.exit.consumer}</h2>
        {otherNodes.length === 0 ? (
          <div className="notice">{copy.exit.noNodes}</div>
        ) : (
          <div className="stack">
            {otherNodes.map((node) => {
              const ready = node.advertisement.body.capabilities.data_plane_ready;
              const grant = view?.grants.find(
                (candidate) =>
                  candidate.status === "active" &&
                  candidate.consumer_device_id === view?.local_device_id &&
                  candidate.egress_id === node.egress_id,
              );
              const enabledHere = node.egress_id === enabledEgressId;
              const fullTunnel = node.advertisement.body.route_scope.full_ipv4;
              return (
                <div className="page-block" key={node.egress_id}>
                  <div className="page-bar">
                    <strong>{node.advertisement.body.display_name}</strong>
                    <Badge tone={availabilityTone(node.availability)}>
                      {(copy.exit.availabilityLabels as Record<string, string>)[
                        node.availability
                      ] ?? node.availability}
                    </Badge>
                    <span className="push" />
                    {enabledHere ? (
                      <button
                        type="button"
                        className="button danger"
                        disabled={busy !== null}
                        onClick={() =>
                          void run(
                            "session-stop",
                            () => api.exitSessionStop(networkId),
                            copy.exit.sessionStopped,
                          )
                        }
                      >
                        {copy.exit.disableConsumer}
                      </button>
                    ) : (
                      <button
                        type="button"
                        className="button primary"
                        disabled={busy !== null || !meshReady || !ready}
                        onClick={() =>
                          void run(
                            `enable:${node.egress_id}`,
                            () => api.exitSessionEnable(networkId, node.egress_id),
                            copy.exit.sessionStarted,
                          )
                        }
                      >
                        {copy.exit.enableConsumer}
                      </button>
                    )}
                  </div>
                  {fullTunnel && (
                    <div className="notice" role="note">
                      {copy.exit.fullTunnelConsumerHint}
                    </div>
                  )}
                  {!ready && <div className="notice">{copy.exit.dataPlaneNotReady}</div>}
                  {grant && !enabledHere && (
                    <div className="notice">{copy.exit.authorizedNotUsable}</div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </section>

      <details className="page-more">
        <summary>{copy.exit.advanced}</summary>
        <div className="stack">
          <Card title={copy.exit.provider} subtitle={copy.exit.providerHint}>
            <div className="stack tight">
              {ownNode ? (
                <>
                  <ReadField
                    label={copy.exit.availability}
                    value={
                      (copy.exit.availabilityLabels as Record<string, string>)[
                        ownNode.availability
                      ] ?? ownNode.availability
                    }
                  />
                  <ReadField
                    label={copy.exit.generation}
                    value={ownNode.advertisement.body.generation}
                  />
                </>
              ) : (
                <div className="notice">{copy.exit.noOwnNode}</div>
              )}
              <Field label="Display name">
                <input
                  value={display}
                  placeholder={snapshot.device_name}
                  onChange={(event) => setDisplay(event.target.value)}
                />
              </Field>
              <Field label={copy.exit.testScope} hint={copy.exit.testScopeHint}>
                <input
                  value={scope}
                  placeholder="1.1.1.1/32, 10.9.9.1/32"
                  onChange={(event) => setScope(event.target.value)}
                />
              </Field>
              <Field label={copy.exit.egress} hint={copy.exit.egressHint}>
                <select value={egress} onChange={(event) => setEgress(event.target.value)}>
                  {view?.physical_interfaces.map((item) => (
                    <option key={item.name} value={item.name}>
                      {item.gateway ? `${item.name} → ${item.gateway}` : item.name}
                    </option>
                  ))}
                </select>
              </Field>
              <div className="inline-actions">
                {ownNode && (
                  <button
                    type="button"
                    className="button ghost danger"
                    disabled={busy !== null}
                    onClick={() => setConfirmAction("withdraw")}
                  >
                    {copy.exit.withdraw}
                  </button>
                )}
                <button
                  type="button"
                  className="button primary"
                  disabled={
                    busy !== null ||
                    display.trim().length === 0 ||
                    scope.trim().length === 0 ||
                    egress.length === 0
                  }
                  onClick={() => setConfirmAction("publish")}
                >
                  {ownNode ? copy.exit.republish : copy.exit.publish}
                </button>
              </div>
            </div>
          </Card>

          {myApplications.length > 0 && (
            <Card title={copy.exit.applications}>
              <div className="stack tight">
                {myApplications.map((application) => (
                  <div className="stack tight" key={application.application_id}>
                    <div className="inline-actions">
                      <span className="mono">{shortId(application.application_id, 16)}</span>
                      <Badge tone={applicationTone(application.status)}>
                        {statusLabel(copy, application.status)}
                      </Badge>
                    </div>
                    <ReadField label={copy.exit.egress} value={application.egress_id} mono />
                    <ReadField
                      label={copy.exit.consumerIpv4}
                      value={application.consumer_ipv4 ?? "—"}
                    />
                    {application.reason && (
                      <ReadField label={copy.exit.reason} value={application.reason} />
                    )}
                  </div>
                ))}
              </div>
            </Card>
          )}

          <Card title={copy.exit.applications}>
            {!view || view.applications.length === 0 ? (
              <div className="notice">{copy.exit.noApplications}</div>
            ) : (
              <div className="stack">
                {view.applications.map((application) => {
                  const node = view.nodes.find(
                    (candidate) => candidate.egress_id === application.egress_id,
                  );
                  const ready = node?.advertisement.body.capabilities.data_plane_ready ?? false;
                  return (
                    <div className="stack tight" key={application.application_id}>
                      <div className="inline-actions">
                        <span className="mono">{shortId(application.application_id, 16)}</span>
                        <Badge tone={applicationTone(application.status)}>
                          {statusLabel(copy, application.status)}
                        </Badge>
                      </div>
                      <ReadField label={copy.exit.egress} value={application.egress_id} mono />
                      <ReadField
                        label={copy.exit.consumerDevice}
                        value={shortId(application.consumer_device_id, 16)}
                        mono
                      />
                      <ReadField
                        label={copy.exit.providerDevice}
                        value={shortId(application.provider_device_id, 16)}
                        mono
                      />
                      <ReadField
                        label={copy.exit.consumerIpv4}
                        value={application.consumer_ipv4 ?? "—"}
                      />
                      {application.reason && (
                        <ReadField label={copy.exit.reason} value={application.reason} />
                      )}
                      {application.status === "pending" && view.can_approve && (
                        <div className="inline-actions">
                          <button
                            type="button"
                            className="button primary"
                            disabled={busy !== null || !ready}
                            title={ready ? undefined : copy.exit.approveDisabled}
                            onClick={() =>
                              void run(
                                `approve:${application.application_id}`,
                                () =>
                                  api.exitNodeApprove(
                                    networkId,
                                    application.application_id,
                                    null,
                                  ),
                                copy.exit.approved,
                              )
                            }
                          >
                            {copy.exit.approve}
                          </button>
                          <button
                            type="button"
                            className="button ghost danger"
                            disabled={busy !== null}
                            onClick={() =>
                              void run(
                                `deny:${application.application_id}`,
                                () =>
                                  api.exitNodeDeny(
                                    networkId,
                                    application.application_id,
                                    "denied by admin",
                                  ),
                                copy.exit.denied,
                              )
                            }
                          >
                            {copy.exit.deny}
                          </button>
                        </div>
                      )}
                      {application.status === "pending" && !view.can_approve && (
                        <div className="notice">{copy.exit.pending}</div>
                      )}
                    </div>
                  );
                })}
              </div>
            )}
          </Card>

          <Card title={copy.exit.grants}>
            {!view || view.grants.length === 0 ? (
              <div className="notice">{copy.exit.noGrants}</div>
            ) : (
              <div className="stack">
                {view.grants.map((grant) => (
                  <div className="stack tight" key={grant.grant_id}>
                    <div className="inline-actions">
                      <span className="mono">{shortId(grant.grant_id, 16)}</span>
                      <Badge tone={grantTone(grant.status)}>
                        {statusLabel(copy, grant.status)}
                      </Badge>
                    </div>
                    <ReadField label={copy.exit.egress} value={grant.egress_id} mono />
                    <ReadField
                      label={copy.exit.consumerDevice}
                      value={shortId(grant.consumer_device_id, 16)}
                      mono
                    />
                    <ReadField
                      label={copy.exit.expires}
                      value={formatTime(grant.expires_at_ms)}
                    />
                    {grant.reason && <ReadField label={copy.exit.reason} value={grant.reason} />}
                    {grant.status === "active" && (
                      <button
                        type="button"
                        className="button ghost danger"
                        disabled={busy !== null}
                        onClick={() =>
                          void run(
                            `revoke:${grant.grant_id}`,
                            () =>
                              api.exitNodeRevoke(
                                networkId,
                                grant.grant_id,
                                "revoked in desktop",
                              ),
                            copy.exit.revoked,
                          )
                        }
                      >
                        {copy.exit.revoke}
                      </button>
                    )}
                  </div>
                ))}
              </div>
            )}
          </Card>
        </div>
      </details>

      {confirmAction && (
        <Modal
          title={confirmAction === "publish" ? copy.exit.republish : copy.exit.withdraw}
          onClose={() => setConfirmAction(null)}
          footer={
            <>
              <button
                type="button"
                className="button ghost"
                onClick={() => setConfirmAction(null)}
              >
                {copy.common.cancel}
              </button>
              <button
                type="button"
                className={confirmAction === "publish" ? "button primary" : "button danger"}
                disabled={busy !== null}
                onClick={() => {
                  const action = confirmAction;
                  setConfirmAction(null);
                  if (action === "publish") {
                    void run(
                      "publish",
                      () =>
                        api.exitNodePublish(
                          networkId,
                          display || snapshot.device_name,
                          scope.trim(),
                          egress,
                        ),
                      copy.exit.published,
                    );
                  } else if (ownNode) {
                    void run(
                      "withdraw",
                      () => api.exitNodeWithdraw(networkId, ownNode.egress_id, "provider withdrew"),
                      copy.exit.withdrawn,
                    );
                  }
                }}
              >
                {copy.common.confirm}
              </button>
            </>
          }
        >
          <p>
            {confirmAction === "publish" ? copy.exit.publishWarning : copy.exit.confirmWithdraw}
          </p>
        </Modal>
      )}
    </div>
  );
}
