import { useEffect, useRef, useState } from "react";
import { api } from "./api";
import type { Dict, Lang } from "./copy";
import { errorText, formatBytes, formatDuration, formatTime, shortId } from "./format";
import { Badge, Card, DialogFrame, Field, ReadField, Toggle } from "./ui";
import type {
  BuildIdentity,
  ControllerProbe,
  ControlPlaneNetworkPolicy,
  DesktopSnapshot,
  DeviceView,
  InboundRemotePolicy,
  InviteView,
  JoinProgress,
  MembersView,
  PendingJoinView,
  RemoteService,
  RemoteServiceStatus,
} from "./types";

export type Notify = (message: string, tone?: "ok" | "warn" | "danger") => void;

const services: RemoteService[] = ["terminal", "files", "desktop"];

export function serviceName(copy: Dict, service: RemoteService): string {
  if (service === "terminal") return copy.remote.serviceTerminal;
  if (service === "files") return copy.remote.serviceFiles;
  return copy.remote.serviceDesktop;
}

function networkRole(snapshot: DesktopSnapshot, networkId: string): string {
  return snapshot.networks.find((network) => network.network_id === networkId)?.role ?? "member";
}

export function DevicesPage(props: {
  snapshot: DesktopSnapshot;
  copy: Dict;
  onConnect: (device: DeviceView) => void;
  onDisconnect: () => void;
  onTrust: (device: DeviceView) => void;
  onUntrust: (device: DeviceView) => void;
  onRevoke: (device: DeviceView) => void;
  onGrant: (device: DeviceView, services: RemoteService[], ttlSeconds: number) => void;
  onOpenTerminal: (device: DeviceView) => void;
  onOpenTerminalSettings: (device: DeviceView) => void;
  onOpenFiles: (device: DeviceView) => void;
  onOpenDesktop: (device: DeviceView) => void;
  onRenameDevice: (name: string) => void;
}) {
  const { snapshot, copy } = props;
  const [grantDevice, setGrantDevice] = useState<DeviceView | null>(null);
  const [grantSelection, setGrantSelection] = useState<RemoteService[]>([]);
  const [grantTtl, setGrantTtl] = useState(30);
  const [confirm, setConfirm] = useState<{ title: string; body: string; action: () => void } | null>(
    null,
  );
  const [editingName, setEditingName] = useState<string | null>(null);
  const [probe, setProbe] = useState<{ device: string; status?: RemoteServiceStatus; error?: string } | null>(
    null,
  );
  const local = snapshot.devices.find((device) => device.is_local);
  const peers = snapshot.devices.filter((device) => !device.is_local);
  const localKey = `${snapshot.identity.device_id}`;
  const discovered = snapshot.discovery.peers.filter(
    (peer) => !snapshot.devices.some((device) => device.device_id === peer.device_id),
  );

  const openGrant = (device: DeviceView) => {
    setGrantDevice(device);
    setGrantSelection(device.services.length ? device.services : ["terminal"]);
    setGrantTtl(30);
  };

  useEffect(() => {
    if (!probe) return;
    let cancelled = false;
    api
      .remoteStatus(probe.device)
      .then((status) => {
        if (!cancelled) setProbe({ device: probe.device, status });
      })
      .catch((error) => {
        if (!cancelled)
          setProbe({ device: probe.device, error: typeof error === "string" ? error : "检测失败" });
      });
    return () => {
      cancelled = true;
    };
  }, [probe?.device]);

  return (
    <div className="stack">
      <div className="status-grid">
        <div className="status-card ok">
          <span className="status-label">{copy.devices.local}</span>
          <strong>{snapshot.device_name}</strong>
          <span className="status-detail mono">{shortId(snapshot.identity.device_id, 20)}</span>
        </div>
        <div className="status-card idle">
          <span className="status-label">{copy.settings.discovery}</span>
          <strong>{snapshot.discovery.available ? snapshot.discovery.peers.length : "—"}</strong>
          <span className="status-detail">{snapshot.discovery.detail}</span>
        </div>
        <div className="status-card idle">
          <span className="status-label">{copy.settings.helper}</span>
          <strong>
            {snapshot.helper.available ? copy.settings.helperInstalled : copy.settings.helperMissing}
          </strong>
          <span className="status-detail">{snapshot.helper.detail}</span>
        </div>
        <div className="status-card idle">
          <span className="status-label">{copy.devices.session}</span>
          <strong>{copy.states[snapshot.session.state]}</strong>
          <span className="status-detail">
            {snapshot.session.peer_name ?? copy.states.notConnected}
            {snapshot.session.rtt_ms !== null && snapshot.session.rtt_ms !== undefined
              ? ` · ${snapshot.session.rtt_ms} ms`
              : ""}
          </span>
        </div>
      </div>

      {snapshot.session.state !== "idle" && (
        <Card
          title={copy.devices.session}
          subtitle={`${snapshot.session.network ?? "—"} · ${snapshot.session.role ?? "—"}`}
          actions={
            <button type="button" className="button ghost" onClick={props.onDisconnect}>
              {copy.common.disconnect}
            </button>
          }
        >
          <div className="metric-grid">
            <ReadField label={copy.devices.path} value={snapshot.session.path ?? "—"} />
            <ReadField
              label="Underlay"
              value={
                snapshot.session.underlay === "wss"
                  ? copy.states.underlayWss
                  : snapshot.session.underlay === "native_udp"
                    ? copy.states.underlayUdp
                    : snapshot.session.underlay ?? "—"
              }
            />
            <ReadField label={copy.devices.address} value={snapshot.session.local_ipv4 ?? "—"} mono />
            <ReadField label={copy.devices.address} value={snapshot.session.peer_ipv4 ?? "—"} mono />
            <ReadField label={copy.devices.rtt} value={snapshot.session.rtt_ms !== null ? `${snapshot.session.rtt_ms} ms` : "—"} />
            <ReadField
              label={copy.devices.traffic}
              value={`${formatBytes(snapshot.session.tx_bytes)} / ${formatBytes(snapshot.session.rx_bytes)}`}
            />
            <ReadField label="TUN" value={snapshot.session.tun ?? "—"} mono />
            <ReadField label="Remote 拒绝" value={snapshot.session.inbound_blocked.toString()} />
            <ReadField
              label="Rekey"
              value={`epoch ${snapshot.session.epoch} · 完成 ${snapshot.session.rekeys_completed} · 失败 ${snapshot.session.rekey_failures}`}
            />
            <ReadField
              label="Keepalive 超时"
              value={snapshot.session.keepalive_timeouts.toString()}
            />
            <ReadField
              label={copy.devices.session}
              value={snapshot.session.health ? copy.health[snapshot.session.health as keyof Dict["health"]] ?? snapshot.session.health : "—"}
            />
            {snapshot.session.relay_ticket && (
              <ReadField
                label="Relay"
                value={`${snapshot.session.relay_ticket.state} · ${formatDuration(
                  snapshot.session.relay_ticket.remaining_ms,
                )}`}
              />
            )}
            {snapshot.session.authorization && (
              <ReadField
                label="Lease"
                value={formatDuration(snapshot.session.authorization.lease_remaining_ms)}
              />
            )}
          </div>
          {snapshot.session.last_error && (
            <div className="error-box" role="alert">
              {copy.common.error}（{snapshot.session.last_error.code}）
              {snapshot.session.last_error.context ? ` · ${snapshot.session.last_error.context}` : ""}
            </div>
          )}
          {snapshot.session.last_rekey_error && (
            <div className="error-box" role="alert">
              Rekey（{snapshot.session.last_rekey_error.code}）
              {snapshot.session.last_rekey_error.context
                ? ` · ${snapshot.session.last_rekey_error.context}`
                : ""}
            </div>
          )}
        </Card>
      )}

      <Card
        title={copy.pages.devices}
        subtitle={copy.pageDescriptions.devices}
        actions={
          <button
            type="button"
            className="button ghost"
            onClick={() => {
              void api.refreshDirectory().catch(() => undefined);
            }}
          >
            {copy.common.refresh}
          </button>
        }
      >
        {!local && <div className="empty">{copy.devices.noNetworks}</div>}
        {local && (
          <div className="device-card local">
            <div className="device-head">
              <div className="device-avatar">本</div>
              <div className="device-title">
                {editingName === null ? (
                  <h3>{snapshot.device_name}</h3>
                ) : (
                  <input
                    value={editingName}
                    autoFocus
                    onChange={(event) => setEditingName(event.target.value)}
                  />
                )}
                <span className="mono">{snapshot.identity.fingerprint}</span>
              </div>
              <Badge tone="ok">{copy.devices.local}</Badge>
              {editingName === null ? (
                <button
                  type="button"
                  className="button ghost small"
                  onClick={() => setEditingName(snapshot.device_name)}
                >
                  {copy.common.edit}
                </button>
              ) : (
                <div className="inline-actions">
                  <button
                    type="button"
                    className="button ghost small"
                    onClick={() => setEditingName(null)}
                  >
                    {copy.common.cancel}
                  </button>
                  <button
                    type="button"
                    className="button primary small"
                    disabled={!editingName.trim()}
                    onClick={() => {
                      props.onRenameDevice(editingName.trim());
                      setEditingName(null);
                    }}
                  >
                    {copy.common.save}
                  </button>
                </div>
              )}
            </div>
            <div className="device-meta">
              <span>
                {copy.devices.deviceId} <code>{localKey.slice(0, 20)}…</code>
              </span>
              <span>
                {copy.settings.storage}: {snapshot.identity.store}
              </span>
              <span>{snapshot.networks.map((network) => network.name).join(" · ")}</span>
            </div>
          </div>
        )}

        {peers.length === 0 ? (
          <div className="empty">{copy.devices.noDevices}</div>
        ) : (
          <div className="device-list">
            {peers.map((device) => (
              <div className="device-card" key={`${device.network_id}:${device.device_id}`}>
                <div className="device-head">
                  <div className="device-avatar">{device.display_name.slice(0, 1).toUpperCase()}</div>
                  <div className="device-title">
                    <h3>{device.display_name}</h3>
                    <span className="mono">{shortId(device.device_id, 20)}</span>
                  </div>
                  <div className="device-badges">
                    <Badge tone={device.trusted ? "ok" : "warn"}>
                      {device.trusted ? copy.states.trusted : copy.states.untrusted}
                    </Badge>
                    <Badge tone={device.connected ? "ok" : "idle"}>
                      {device.connected ? copy.states.connected : copy.states.notConnected}
                    </Badge>
                    <Badge tone={device.role === "admin" ? "warn" : "idle"}>
                      {device.role === "admin" ? copy.devices.roleAdmin : copy.devices.roleMember}
                    </Badge>
                  </div>
                </div>
                <div className="device-meta">
                  <span>{device.network_name}</span>
                  <span className="mono">
                    {device.address_v4 ?? copy.devices.addressUnavailable} ·{" "}
                    {device.address_v6 ?? copy.devices.addressUnavailable}
                  </span>
                  {device.connected && snapshot.session.peer === device.device_id && (
                    <span>
                      {snapshot.session.path === "direct"
                        ? copy.states.pathDirect
                        : snapshot.session.path === "relayed"
                          ? copy.states.pathRelayed
                          : "—"}
                      {snapshot.session.rtt_ms !== null ? ` · ${snapshot.session.rtt_ms} ms` : ""}
                    </span>
                  )}
                  <span>
                    {device.ssh.state === "ready"
                      ? copy.devices.terminalReady
                      : copy.devices.terminalNeedsSetup}
                    {device.ssh.alias_installed && device.ssh.alias
                      ? ` · ssh ${device.ssh.alias}`
                      : ""}
                  </span>
                </div>

                <div className="device-actions">
                  {!device.trusted && (
                    <button
                      type="button"
                      className="button primary small"
                      onClick={() => props.onTrust(device)}
                    >
                      {copy.common.trust}
                    </button>
                  )}
                  {device.trusted && !device.connected && (
                    <button
                      type="button"
                      className="button primary small"
                      onClick={() => props.onConnect(device)}
                    >
                      {copy.common.connect}
                    </button>
                  )}
                  {device.connected && (
                    <button type="button" className="button secondary small" onClick={props.onDisconnect}>
                      {copy.common.disconnect}
                    </button>
                  )}
                  {device.trusted && (
                    <button
                      type="button"
                      className="button secondary small"
                      title={
                        device.ssh.state === "ready"
                          ? copy.devices.terminalReady
                          : copy.devices.terminalNeedsSetup
                      }
                      onClick={() => props.onOpenTerminal(device)}
                    >
                      {copy.terminal.title}
                    </button>
                  )}
                  {device.connected && (
                    <>
                      <button
                        type="button"
                        className="button secondary small"
                        title={copy.devices.grantFirst}
                        onClick={() => props.onOpenFiles(device)}
                      >
                        {copy.files.title}
                      </button>
                      <button
                        type="button"
                        className="button secondary small"
                        title={copy.devices.grantFirst}
                        onClick={() => props.onOpenDesktop(device)}
                      >
                        {copy.devices.remoteDesktop}
                      </button>
                      <button
                        type="button"
                        className="button ghost small"
                        onClick={() => setProbe({ device: device.device_id })}
                      >
                        {copy.devices.probe}
                      </button>
                    </>
                  )}
                  {device.ssh.configured && (
                    <button
                      type="button"
                      className="button ghost small"
                      onClick={() => props.onOpenTerminalSettings(device)}
                    >
                      {copy.devices.terminalSettings}
                    </button>
                  )}
                  <button type="button" className="button ghost small" onClick={() => openGrant(device)}>
                    {copy.devices.grantAccess}
                  </button>
                  {device.trusted && (
                    <button
                      type="button"
                      className="button ghost small"
                      onClick={() =>
                        setConfirm({
                          title: copy.devices.untrustConfirm,
                          body: copy.devices.untrustConfirm,
                          action: () => props.onUntrust(device),
                        })
                      }
                    >
                      {copy.common.untrust}
                    </button>
                  )}
                  {!device.is_local && networkRole(snapshot, device.network_id) === "admin" && (
                    <button
                      type="button"
                      className="button danger small"
                      onClick={() =>
                        setConfirm({
                          title: copy.networks.revokeMember,
                          body: copy.devices.revokeConfirm,
                          action: () => props.onRevoke(device),
                        })
                      }
                    >
                      {copy.common.revoke}
                    </button>
                  )}
                </div>

                {probe?.device === device.device_id && (
                  <div className="probe-box">
                    {probe.status && (
                      <div className="probe-grid">
                        <span>{copy.devices.sshListening}: {probe.status.ssh_listening ? copy.common.yes : copy.common.no}</span>
                        <span>
                          {copy.devices.screenListening}:{" "}
                          {probe.status.screen_sharing_listening ? copy.common.yes : copy.common.no}
                        </span>
                        <span className="mono">{probe.status.address}</span>
                      </div>
                    )}
                    {probe.error && <div className="probe-error">{probe.error}</div>}
                  </div>
                )}
              </div>
            ))}
          </div>
        )}
      </Card>

      <Card
        title={copy.devices.nearby}
        subtitle={copy.settings.discoveryDetail}
        actions={<Badge tone={snapshot.discovery.available ? "ok" : "warn"}>{snapshot.discovery.available ? copy.common.yes : copy.common.no}</Badge>}
      >
        {discovered.length === 0 ? (
          <div className="empty">{copy.devices.discoveryEmpty}</div>
        ) : (
          <div className="discovery-list">
            {discovered.map((peer) => (
              <div className="discovery-row" key={peer.device_id}>
                <div>
                  <strong>{peer.display_name}</strong>
                  <span className="mono">{shortId(peer.device_id, 20)}</span>
                </div>
                <div className="muted mono">{peer.addresses.join(", ") || "—"}</div>
                <div className="device-badges">
                  <Badge tone={peer.known_member ? "ok" : "warn"}>
                    {peer.known_member ? copy.networks.members : copy.devices.notMember}
                  </Badge>
                  {peer.trusted && <Badge tone="ok">{copy.states.trusted}</Badge>}
                </div>
              </div>
            ))}
          </div>
        )}
      </Card>

      {grantDevice && (
        <GrantDialog
          copy={copy}
          device={grantDevice}
          selection={grantSelection}
          ttl={grantTtl}
          onSelection={setGrantSelection}
          onTtl={setGrantTtl}
          onClose={() => setGrantDevice(null)}
          onConfirm={() => {
            props.onGrant(grantDevice, grantSelection, grantTtl * 86400);
            setGrantDevice(null);
          }}
        />
      )}
      {confirm && (
        <ConfirmDialog
          copy={copy}
          title={confirm.title}
          body={confirm.body}
          onCancel={() => setConfirm(null)}
          onConfirm={() => {
            confirm.action();
            setConfirm(null);
          }}
        />
      )}
    </div>
  );
}

function GrantDialog(props: {
  copy: Dict;
  device: DeviceView;
  selection: RemoteService[];
  ttl: number;
  onSelection: (selection: RemoteService[]) => void;
  onTtl: (ttl: number) => void;
  onClose: () => void;
  onConfirm: () => void;
}) {
  const toggle = (service: RemoteService) => {
    if (props.selection.includes(service)) {
      props.onSelection(props.selection.filter((item) => item !== service));
    } else {
      props.onSelection([...props.selection, service]);
    }
  };
  return (
    <DialogFrame onClose={props.onClose} label={props.copy.devices.grantTitle}>
        <header className="modal-header">
          <div>
            <h2>{props.copy.devices.grantTitle}</h2>
            <p>{props.device.display_name} · {props.copy.devices.grantBody}</p>
          </div>
          <button type="button" className="icon-button" onClick={props.onClose} aria-label={props.copy.common.close}>×</button>
        </header>
        <div className="modal-body">
          <div className="checkbox-list">
            {services.map((service) => (
              <Toggle
                key={service}
                checked={props.selection.includes(service)}
                onChange={() => toggle(service)}
                label={serviceName(props.copy, service)}
              />
            ))}
          </div>
          <Field label={props.copy.remote.duration}>
            <select value={props.ttl} onChange={(event) => props.onTtl(Number(event.target.value))}>
              <option value={1}>{props.copy.remote.duration1}</option>
              <option value={7}>{props.copy.remote.duration7}</option>
              <option value={30}>{props.copy.remote.duration30}</option>
            </select>
          </Field>
        </div>
        <footer className="modal-footer">
          <button type="button" className="button ghost" onClick={props.onClose}>
            {props.copy.common.cancel}
          </button>
          <button
            type="button"
            className="button primary"
            disabled={props.selection.length === 0}
            onClick={props.onConfirm}
          >
            {props.copy.remote.grant}
          </button>
        </footer>
    </DialogFrame>
  );
}

export function ConfirmDialog(props: {
  copy: Dict;
  title: string;
  body: string;
  confirmLabel?: string;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  return (
    <DialogFrame onClose={props.onCancel} label={props.title}>
        <header className="modal-header">
          <h2>{props.title}</h2>
          <button type="button" className="icon-button" onClick={props.onCancel} aria-label={props.copy.common.close}>×</button>
        </header>
        <div className="modal-body">
          <p>{props.body}</p>
        </div>
        <footer className="modal-footer">
          <button type="button" className="button ghost" data-initial-focus onClick={props.onCancel}>
            {props.copy.common.cancel}
          </button>
          <button type="button" className="button danger" onClick={props.onConfirm}>
            {props.confirmLabel ?? props.copy.common.confirm}
          </button>
        </footer>
    </DialogFrame>
  );
}

export function NetworksPage(props: {
  snapshot: DesktopSnapshot;
  copy: Dict;
  notify: Notify;
  onChanged: () => void;
}) {
  const { snapshot, copy, notify } = props;
  const [showCreate, setShowCreate] = useState(false);
  const [showJoin, setShowJoin] = useState(false);
  const [invite, setInvite] = useState<InviteView | null>(null);
  const [pending, setPending] = useState<{ network: string; items: PendingJoinView[] } | null>(null);
  const [members, setMembers] = useState<MembersView | null>(null);
  const [confirm, setConfirm] = useState<{ title: string; body: string; action: () => void } | null>(null);
  const [busy, setBusy] = useState(false);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    try {
      await action();
      props.onChanged();
    } catch (error) {
      notify(errorText(error, copy), "danger");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="page">
      <div className="page-bar">
        <button type="button" className="button primary" onClick={() => setShowCreate(true)} disabled={!snapshot.controller || busy}>
          {copy.networks.create}
        </button>
        <button type="button" className="button secondary" onClick={() => setShowJoin(true)} disabled={!snapshot.controller || busy}>
          {copy.networks.join}
        </button>
      </div>
      {!snapshot.controller && <div className="notice">{copy.networks.noController}</div>}

      {snapshot.networks.length === 0 ? (
        <div className="empty">{copy.networks.empty}</div>
      ) : (
        snapshot.networks.map((network) => (
          <section className="page-block" key={network.network_id}>
            <div className="page-block-head">
              <div>
                <h2>{network.name}</h2>
                <p className="page-lead">
                  {network.role === "admin" ? copy.devices.roleAdmin : copy.devices.roleMember}
                  {" · "}
                  {network.members.length} {copy.networks.memberCount}
                </p>
              </div>
            </div>
            <div className="page-bar">
              <button
                type="button"
                className="button primary small"
                disabled={busy}
                onClick={() =>
                  void run(async () => {
                    const created = await api.createInvite(network.network_id);
                    setInvite(created);
                  })
                }
              >
                {copy.networks.invite}
              </button>
              <button
                type="button"
                className="button secondary small"
                onClick={() =>
                  void (async () => {
                    try {
                      const items = await api.pendingJoins(network.network_id);
                      setPending({ network: network.network_id, items });
                    } catch (error) {
                      notify(errorText(error, copy), "danger");
                    }
                  })()
                }
              >
                {copy.networks.pending}
              </button>
              <button
                type="button"
                className="button ghost small"
                onClick={() =>
                  void (async () => {
                    try {
                      setMembers(await api.members(network.network_id));
                    } catch (error) {
                      notify(errorText(error, copy), "danger");
                    }
                  })()
                }
              >
                {copy.networks.members}
              </button>
              <button
                type="button"
                className="button danger small push"
                onClick={() =>
                  setConfirm({
                    title: copy.networks.leave,
                    body: copy.networks.leaveConfirm,
                    action: () => {
                      void run(async () => {
                        await api.leaveNetwork(network.network_id);
                      });
                    },
                  })
                }
              >
                {copy.networks.leave}
              </button>
            </div>
            <div className="network-members">
              {network.members.length === 0 ? (
                <div className="empty">{copy.common.loading}</div>
              ) : (
                network.members.map((member) => (
                  <div className="member-row" key={member.device_id}>
                    <div>
                      <strong>{member.display_name}</strong>
                      {member.is_local && <Badge tone="ok">{copy.devices.local}</Badge>}
                    </div>
                    <span className="mono">{member.address_v4 ?? "—"}</span>
                    <Badge tone={member.connected ? "ok" : "idle"}>
                      {member.connected ? copy.states.connected : copy.states.notConnected}
                    </Badge>
                  </div>
                ))
              )}
            </div>
            <div className="mono hint">{network.network_id}</div>
          </section>
        ))
      )}

      {showCreate && (
        <CreateNetworkDialog
          copy={copy}
          onClose={() => setShowCreate(false)}
          onCreate={(name) => {
            void run(async () => {
              await api.createNetwork(name);
              notify(copy.networks.approved, "ok");
              setShowCreate(false);
            });
          }}
          busy={busy}
        />
      )}
      {showJoin && (
        <JoinNetworkDialog
          copy={copy}
          onClose={() => setShowJoin(false)}
          onJoined={() => {
            notify(copy.networks.approved, "ok");
            props.onChanged();
            setShowJoin(false);
          }}
        />
      )}
      {invite && (
        <DialogFrame onClose={() => setInvite(null)} label={copy.networks.invite}>
            <header className="modal-header">
              <h2>{copy.networks.invite}</h2>
              <button type="button" className="icon-button" onClick={() => setInvite(null)} aria-label={copy.common.close}>×</button>
            </header>
            <div className="modal-body">
              <p>{copy.networks.inviteCreated}</p>
              <div className="invite-code mono">{invite.code}</div>
              <p className="hint">
                {copy.networks.expires}: {formatTime(invite.expires_at_ms)}
              </p>
              <button
                type="button"
                className="button secondary"
                onClick={() => {
                  void navigator.clipboard.writeText(invite.code);
                  notify(copy.common.copied, "ok");
                }}
              >
                {copy.common.copy}
              </button>
            </div>
        </DialogFrame>
      )}
      {pending && (
        <DialogFrame onClose={() => setPending(null)} label={copy.networks.pending}>
            <header className="modal-header">
              <h2>{copy.networks.pending}</h2>
              <button type="button" className="icon-button" onClick={() => setPending(null)} aria-label={copy.common.close}>×</button>
            </header>
            <div className="modal-body">
              {pending.items.length === 0 ? (
                <div className="empty">{copy.networks.pendingEmpty}</div>
              ) : (
                pending.items.map((item) => (
                  <div className="pending-row" key={item.pending_id}>
                    <div>
                      <strong>{item.display_name}</strong>
                      <span className="mono">{shortId(item.device_id, 24)}</span>
                    </div>
                    <div className="inline-actions">
                      <button
                        type="button"
                        className="button primary small"
                        onClick={() => {
                          void run(async () => {
                            await api.approveJoin(pending.network, item.pending_id);
                            setPending({
                              network: pending.network,
                              items: pending.items.filter((entry) => entry.pending_id !== item.pending_id),
                            });
                            notify(copy.networks.approved, "ok");
                          });
                        }}
                      >
                        {copy.common.confirm}
                      </button>
                      <button
                        type="button"
                        className="button ghost small"
                        onClick={() => {
                          void run(async () => {
                            await api.rejectJoin(pending.network, item.pending_id);
                            setPending({
                              network: pending.network,
                              items: pending.items.filter((entry) => entry.pending_id !== item.pending_id),
                            });
                          });
                        }}
                      >
                        {copy.common.cancel}
                      </button>
                    </div>
                  </div>
                ))
              )}
            </div>
        </DialogFrame>
      )}
      {members && (
        <MembersDialog
          copy={copy}
          members={members}
          snapshot={snapshot}
          onClose={() => setMembers(null)}
          onRevoke={(device) => {
            setConfirm({
              title: copy.networks.revokeMember,
              body: copy.networks.revokeConfirm,
              action: () => {
                void run(async () => {
                  await api.revokeDevice(members.network_id, device.device_id);
                  setMembers(null);
                });
              },
            });
          }}
        />
      )}
      {confirm && (
        <ConfirmDialog
          copy={copy}
          title={confirm.title}
          body={confirm.body}
          onCancel={() => setConfirm(null)}
          onConfirm={() => {
            confirm.action();
            setConfirm(null);
          }}
        />
      )}
    </div>
  );
}

export function CreateNetworkDialog(props: {
  copy: Dict;
  busy: boolean;
  onClose: () => void;
  onCreate: (name: string) => void;
}) {
  const [name, setName] = useState("");
  return (
    <DialogFrame onClose={props.onClose} label={props.copy.networks.create}>
        <header className="modal-header">
          <div>
            <h2>{props.copy.networks.create}</h2>
            <p>{props.copy.networks.createHint}</p>
          </div>
          <button type="button" className="icon-button" onClick={props.onClose} aria-label={props.copy.common.close}>×</button>
        </header>
        <div className="modal-body">
          <Field label={props.copy.networks.name}>
            <input value={name} autoFocus onChange={(event) => setName(event.target.value)} placeholder={props.copy.networks.namePlaceholder} />
          </Field>
        </div>
        <footer className="modal-footer">
          <button type="button" className="button ghost" onClick={props.onClose}>{props.copy.common.cancel}</button>
          <button
            type="button"
            className="button primary"
            disabled={!name.trim() || props.busy}
            onClick={() => props.onCreate(name.trim())}
          >
            {props.busy ? props.copy.common.loading : props.copy.networks.create}
          </button>
        </footer>
    </DialogFrame>
  );
}

export function JoinNetworkDialog(props: {
  copy: Dict;
  onClose: () => void;
  onJoined: () => void;
}) {
  const [code, setCode] = useState("");
  const [progress, setProgress] = useState<JoinProgress | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const timer = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (timer.current !== null) window.clearInterval(timer.current);
    };
  }, []);

  const poll = (initial: JoinProgress) => {
    if (timer.current !== null) window.clearInterval(timer.current);
    timer.current = window.setInterval(() => {
      void api
        .joinStatus(initial.network_id, initial.pending_id)
        .then((next) => {
          setProgress(next);
          if (next.status === "approved") {
            if (timer.current !== null) window.clearInterval(timer.current);
            props.onJoined();
          }
          if (next.status === "rejected" || next.status === "denied") {
            if (timer.current !== null) window.clearInterval(timer.current);
            setError(props.copy.networks.rejected);
          }
        })
        .catch((failure) => {
          setError(errorText(failure, props.copy));
          if (timer.current !== null) window.clearInterval(timer.current);
        });
    }, 2000);
  };

  return (
    <DialogFrame onClose={props.onClose} label={props.copy.networks.join}>
        <header className="modal-header">
          <div>
            <h2>{props.copy.networks.join}</h2>
            <p>{props.copy.networks.joinHint}</p>
          </div>
          <button type="button" className="icon-button" onClick={props.onClose} aria-label={props.copy.common.close}>×</button>
        </header>
        <div className="modal-body">
          <Field label={props.copy.networks.inviteCode}>
            <textarea
              value={code}
              rows={3}
              autoFocus
              onChange={(event) => setCode(event.target.value)}
              placeholder={props.copy.networks.inviteCodePlaceholder}
            />
          </Field>
          {progress && (
            <div className="notice">
              <strong>{props.copy.networks.joinPending}</strong>
              <p>{progress.status === "approved" ? props.copy.networks.approved : props.copy.networks.waitingApproval}</p>
              <span className="mono">{shortId(progress.network_id, 24)}</span>
            </div>
          )}
          {error && <div className="error-box">{error}</div>}
        </div>
        <footer className="modal-footer">
          <button type="button" className="button ghost" onClick={props.onClose}>{props.copy.common.cancel}</button>
          <button
            type="button"
            className="button primary"
            disabled={!code.trim() || busy || progress?.status === "pending"}
            onClick={() => {
              setBusy(true);
              setError(null);
              void api
                .requestJoin(code.trim())
                .then((joined) => {
                  setProgress(joined);
                  poll(joined);
                })
                .catch((failure) => setError(errorText(failure, props.copy)))
                .finally(() => setBusy(false));
            }}
          >
            {busy ? props.copy.common.loading : props.copy.networks.join}
          </button>
        </footer>
    </DialogFrame>
  );
}

function MembersDialog(props: {
  copy: Dict;
  members: MembersView;
  snapshot: DesktopSnapshot;
  onClose: () => void;
  onRevoke: (device: DeviceView) => void;
}) {
  const isAdmin = props.members.role === "admin";
  return (
    <DialogFrame onClose={props.onClose} wide label={`${props.members.name} · ${props.copy.networks.members}`}>
        <header className="modal-header">
          <div>
            <h2>{props.members.name} · {props.copy.networks.members}</h2>
            <p className="mono">{props.members.network_id}</p>
          </div>
          <button type="button" className="icon-button" onClick={props.onClose} aria-label={props.copy.common.close}>×</button>
        </header>
        <div className="modal-body">
          <table className="table">
            <thead>
              <tr>
                <th>{props.copy.networks.members}</th>
                <th>{props.copy.devices.address}</th>
                <th>{props.copy.devices.role}</th>
                <th>{props.copy.devices.session}</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {props.members.members.map((member) => (
                <tr key={member.device_id}>
                  <td>
                    {member.display_name}
                    {member.is_local && <Badge tone="ok">{props.copy.devices.local}</Badge>}
                  </td>
                  <td className="mono">{member.address_v4 ?? "—"}</td>
                  <td>{member.role === "admin" ? props.copy.devices.roleAdmin : props.copy.devices.roleMember}</td>
                  <td>
                    <Badge tone={member.connected ? "ok" : "idle"}>
                      {member.connected ? props.copy.states.connected : props.copy.states.notConnected}
                    </Badge>
                  </td>
                  <td>
                    {isAdmin && !member.is_local && (
                      <button
                        type="button"
                        className="button danger small"
                        onClick={() => props.onRevoke(member)}
                      >
                        {props.copy.common.revoke}
                      </button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          {props.members.revoked.length > 0 && (
            <div className="notice">
              <strong>{props.copy.common.revoke}</strong>
              <ul>
                {props.members.revoked.map((device) => (
                  <li className="mono" key={device}>{shortId(device, 32)}</li>
                ))}
              </ul>
            </div>
          )}
        </div>
    </DialogFrame>
  );
}

export function RemotePage(props: {
  snapshot: DesktopSnapshot;
  copy: Dict;
  notify: Notify;
  onChanged: () => void;
}) {
  const { snapshot, copy, notify } = props;
  const [busy, setBusy] = useState(false);
  const policy = snapshot.inbound_remote;
  const updatePolicy = (next: InboundRemotePolicy) => {
    setBusy(true);
    void api
      .setInboundRemote(next)
      .then(() => props.onChanged())
      .catch((error) => notify(errorText(error, copy), "danger"))
      .finally(() => setBusy(false));
  };
  return (
    <div className="page">
      <section className="page-section">
        <h2>{copy.remote.inboundTitle}</h2>
        <div className="page-block">
          <div className="toggle-list">
            <Toggle
              checked={policy.allow_trusted}
              disabled={busy}
              onChange={(value) => updatePolicy({ ...policy, allow_trusted: value })}
              label={copy.remote.allowTrusted}
            />
            <Toggle
              checked={policy.terminal}
              disabled={busy || !policy.allow_trusted}
              onChange={(value) => updatePolicy({ ...policy, terminal: value })}
              label={copy.remote.serviceTerminal}
            />
            <Toggle
              checked={policy.files}
              disabled={busy || !policy.allow_trusted}
              onChange={(value) => updatePolicy({ ...policy, files: value })}
              label={copy.remote.serviceFiles}
            />
            <Toggle
              checked={policy.desktop}
              disabled={busy || !policy.allow_trusted}
              onChange={(value) => updatePolicy({ ...policy, desktop: value })}
              label={copy.remote.serviceDesktop}
            />
          </div>
          <p className="hint">{copy.remote.systemNote}</p>
        </div>
      </section>

      <section className="page-section">
        <h2>{copy.remote.outboundTitle}</h2>
        {snapshot.remote_grants.length === 0 ? (
          <div className="empty">{copy.remote.noGrants}</div>
        ) : (
          <table className="table">
            <thead>
              <tr>
                <th>{copy.pages.devices}</th>
                <th>{copy.devices.services}</th>
                <th>{copy.remote.duration}</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {snapshot.remote_grants.map((grant) => (
                <tr key={`${grant.device_id}:${grant.service}`}>
                  <td>{grant.display_name}</td>
                  <td>{serviceName(copy, grant.service)}</td>
                  <td>{new Date(grant.expires_at_ms).toLocaleDateString()}</td>
                  <td>
                    <button
                      type="button"
                      className="button ghost small"
                      onClick={() => {
                        void api
                          .revokeRemote(grant.device_id, grant.service)
                          .then(() => props.onChanged())
                          .catch((error) => notify(errorText(error, copy), "danger"));
                      }}
                    >
                      {copy.remote.revoke}
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>

      <details className="page-more">
        <summary>{copy.devices.nearby}</summary>
        {snapshot.discovery.peers.length === 0 ? (
          <div className="empty">{copy.devices.discoveryEmpty}</div>
        ) : (
          snapshot.discovery.peers.map((peer) => (
            <div className="member-row" key={peer.device_id}>
              <strong>{peer.display_name}</strong>
              <span className="mono">{peer.addresses.join(", ") || "—"}</span>
              <Badge tone={peer.trusted ? "ok" : "warn"}>
                {peer.trusted ? copy.states.trusted : copy.states.untrusted}
              </Badge>
            </div>
          ))
        )}
      </details>
    </div>
  );
}

export function ControllerForm(props: {
  snapshot: DesktopSnapshot;
  copy: Dict;
  notify: Notify;
  onChanged: () => void;
}) {
  const existing = props.snapshot.controller;
  const [editing, setEditing] = useState(!existing);
  const [url, setUrl] = useState(existing?.url ?? "");
  const [probe, setProbe] = useState<ControllerProbe | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  if (existing && !editing) {
    return (
      <div className="stack tight">
        <ReadField label={props.copy.settings.controllerUrl} value={existing.url} mono />
        <ReadField label={props.copy.settings.pinned} value={existing.fingerprint} mono />
        {existing.error && <div className="error-box">{String(existing.error.context ?? existing.error.code)}</div>}
        <button type="button" className="button ghost small" onClick={() => setEditing(true)}>
          {props.copy.common.configure}
        </button>
      </div>
    );
  }

  return (
    <div className="stack tight">
      <Field label={props.copy.settings.controllerUrl} hint={props.copy.settings.controllerHint}>
        <input
          value={url}
          onChange={(event) => {
            setUrl(event.target.value);
            setProbe(null);
          }}
          placeholder="https://controller.example:443"
        />
      </Field>
      {url.startsWith("http://") && <p className="warn-text">HTTP 仅用于本机开发，公网必须使用 HTTPS。</p>}
      <div className="inline-actions">
        <button
          type="button"
          className="button secondary"
          disabled={!url.trim() || busy}
          onClick={() => {
            setBusy(true);
            setError(null);
            void api
              .probeController(url.trim())
              .then(setProbe)
              .catch((failure) => setError(errorText(failure, props.copy)))
              .finally(() => setBusy(false));
          }}
        >
          {props.copy.settings.probe}
        </button>
        {probe && (
          <button
            type="button"
            className="button primary"
            disabled={busy}
            onClick={() => {
              setBusy(true);
              void api
                .setController(probe.url, probe.public_hex)
                .then(() => {
                  props.notify(props.copy.settings.pinned, "ok");
                  setEditing(false);
                  props.onChanged();
                })
                .catch((failure) => setError(errorText(failure, props.copy)))
                .finally(() => setBusy(false));
            }}
          >
            {props.copy.settings.pinAndSave}
          </button>
        )}
      </div>
      {probe && (
        <div className="probe-grid">
          <span>{props.copy.settings.probeResult}: {probe.protocol} v{probe.version}</span>
          <span className="mono">Ed25519 {probe.fingerprint}</span>
        </div>
      )}
      {error && <div className="error-box">{error}</div>}
    </div>
  );
}

export function ControlPlaneProxyCard(props: {
  snapshot: DesktopSnapshot;
  copy: Dict;
  notify: Notify;
  onChanged: () => void;
}) {
  const { snapshot, copy } = props;
  const [mode, setMode] = useState<ControlPlaneNetworkPolicy["mode"]>(
    snapshot.control_plane_proxy.mode,
  );
  const [url, setUrl] = useState(
    snapshot.control_plane_proxy.mode === "explicit" ? snapshot.control_plane_proxy.url : "",
  );
  const [noProxy, setNoProxy] = useState(
    snapshot.control_plane_proxy.mode === "explicit"
      ? snapshot.control_plane_proxy.no_proxy ?? ""
      : "",
  );
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    setMode(snapshot.control_plane_proxy.mode);
    setUrl(
      snapshot.control_plane_proxy.mode === "explicit" ? snapshot.control_plane_proxy.url : "",
    );
    setNoProxy(
      snapshot.control_plane_proxy.mode === "explicit"
        ? snapshot.control_plane_proxy.no_proxy ?? ""
        : "",
    );
  }, [snapshot.control_plane_proxy]);

  const save = () => {
    const policy: ControlPlaneNetworkPolicy =
      mode === "explicit"
        ? {
            mode,
            url: url.trim(),
            no_proxy: noProxy.trim() ? noProxy.trim() : null,
          }
        : { mode };
    setBusy(true);
    void api
      .setControlPlaneProxy(policy)
      .then(() => {
        props.notify(copy.common.save, "ok");
        props.onChanged();
      })
      .catch((error) => props.notify(errorText(error, copy), "danger"))
      .finally(() => setBusy(false));
  };

  return (
    <section className="settings-group">
      <Field label={copy.settings.controlPlane}>
        <select value={mode} onChange={(event) => setMode(event.target.value as typeof mode)}>
          <option value="direct">{copy.settings.controlPlaneDirect}</option>
          <option value="environment">{copy.settings.controlPlaneEnvironment}</option>
          <option value="explicit">{copy.settings.controlPlaneExplicit}</option>
        </select>
      </Field>
      {mode === "explicit" && (
        <>
          <Field label={copy.settings.proxyUrl} hint={copy.settings.proxyUrlHint}>
            <input
              value={url}
              onChange={(event) => setUrl(event.target.value)}
              placeholder="http://127.0.0.1:7898"
              autoCapitalize="off"
              spellCheck={false}
            />
          </Field>
          <Field label={copy.settings.noProxy} hint={copy.settings.noProxyHint}>
            <input
              value={noProxy}
              onChange={(event) => setNoProxy(event.target.value)}
              placeholder="localhost,127.0.0.0/8"
              autoCapitalize="off"
              spellCheck={false}
            />
          </Field>
        </>
      )}
      <button
        type="button"
        className="button secondary small"
        disabled={busy || (mode === "explicit" && !url.trim())}
        onClick={save}
      >
        {copy.settings.save}
      </button>
    </section>
  );
}

export function SettingsPage(props: {
  snapshot: DesktopSnapshot;
  copy: Dict;
  lang: Lang;
  onLang: (lang: Lang) => void;
  notify: Notify;
  onChanged: () => void;
  onShowWizard: () => void;
}) {
  const { snapshot, copy } = props;
  const [name, setName] = useState(snapshot.device_name);
  const [stun, setStun] = useState(snapshot.stun_server ?? "");
  const [busy, setBusy] = useState(false);
  const [build, setBuild] = useState<BuildIdentity | null>(null);
  const installCommand = "sudo ./scripts/install-macos-helper.sh";
  useEffect(() => {
    setName(snapshot.device_name);
    setStun(snapshot.stun_server ?? "");
  }, [snapshot.device_name, snapshot.stun_server]);
  useEffect(() => {
    let active = true;
    void api
      .buildIdentity()
      .then((identity) => {
        if (active) setBuild(identity);
      })
      .catch(() => {
        // The diagnostics card already shows a typed placeholder when the
        // command is unavailable; do not invent a build identity.
      });
    return () => {
      active = false;
    };
  }, []);

  return (
    <div className="page">
      <section className="settings-group">
        <Field label={copy.settings.deviceName}>
          <input value={name} onChange={(event) => setName(event.target.value)} />
        </Field>
        <div>
          <button
            type="button"
            className="button primary"
            disabled={!name.trim() || busy}
            onClick={() => {
              setBusy(true);
              void api
                .setDeviceName(name.trim())
                .then(() => {
                  props.notify(copy.common.save, "ok");
                  props.onChanged();
                })
                .catch((error) => props.notify(errorText(error, copy), "danger"))
                .finally(() => setBusy(false));
            }}
          >
            {copy.common.save}
          </button>
        </div>
        <details className="page-more">
          <summary>{copy.settings.deviceId}</summary>
          <p className="hint">{copy.wizard.identityBody}</p>
          <div className="config-grid">
            <ReadField label={copy.settings.deviceId} value={snapshot.identity.device_id} mono />
            <ReadField label={copy.settings.fingerprint} value={snapshot.identity.fingerprint} mono />
            <ReadField label={copy.settings.storage} value={snapshot.identity.store} />
          </div>
        </details>
      </section>

      <section className="settings-group">
        <div className="page-block-head">
          <h2>{copy.settings.helper}</h2>
          <Badge tone={snapshot.helper.available ? "ok" : "danger"}>
            {snapshot.helper.available ? copy.settings.helperInstalled : copy.settings.helperMissing}
          </Badge>
        </div>
        {!snapshot.helper.available && snapshot.helper.detail && (
          <p className="page-lead">{snapshot.helper.detail}</p>
        )}
        {!snapshot.helper.available && (
          <>
            <p className="hint">{copy.settings.helperInstallHint}</p>
            <div className="command-row">
              <code>{installCommand}</code>
              <button
                type="button"
                className="button ghost small"
                onClick={() => {
                  void navigator.clipboard.writeText(installCommand);
                  props.notify(copy.common.copied, "ok");
                }}
              >
                {copy.settings.copyCommand}
              </button>
            </div>
          </>
        )}
      </section>

      <section className="settings-group">
        <h2>{copy.settings.controller}</h2>
        <ControllerForm
          snapshot={snapshot}
          copy={copy}
          notify={props.notify}
          onChanged={props.onChanged}
        />
      </section>

      <ControlPlaneProxyCard
        snapshot={snapshot}
        copy={copy}
        notify={props.notify}
        onChanged={props.onChanged}
      />

      <section className="settings-group">
        <div className="toggle-list">
          <Toggle
            checked={snapshot.auto_connect}
            onChange={(value) => {
              void api
                .setAutoConnect(value)
                .then(() => props.onChanged())
                .catch((error) => props.notify(errorText(error, copy), "danger"));
            }}
            label={copy.settings.autoConnect}
          />
        </div>
      </section>

      <section className="settings-group">
        <div>
          <button type="button" className="button secondary" onClick={() => void api.openSharingSettings().catch((error) => props.notify(errorText(error, copy), "danger"))}>
            {copy.settings.openSharing}
          </button>
        </div>
      </section>

      <details className="page-more">
        <summary>{copy.settings.diagnostics}</summary>
        <div className="config-grid">
          <ReadField label={copy.settings.stateDir} value={snapshot.state_dir} mono />
          <ReadField label={copy.settings.configPath} value={snapshot.config_path} mono />
          <ReadField
            label={copy.settings.version}
            value={build ? `${build.product_version} · ${build.profile}` : copy.common.loading}
          />
          <ReadField label="Build" value={build?.build_id ?? "—"} mono />
          <ReadField
            label="Git"
            value={build ? `${build.git_short} · ${build.source_state}` : "—"}
            mono
          />
          <ReadField label={copy.settings.language} value={props.lang === "zh" ? "中文" : "English"} />
        </div>
        <div className="inline-actions">
          <button type="button" className="button ghost small" onClick={() => props.onLang(props.lang === "zh" ? "en" : "zh")}>
            {copy.settings.language}
          </button>
          <button type="button" className="button ghost small" onClick={props.onShowWizard}>
            {copy.settings.onboarding}
          </button>
        </div>
        <p className="hint">{copy.settings.devBuild}</p>
        <Field label={copy.settings.stun} hint={copy.settings.stunHint}>
          <input value={stun} onChange={(event) => setStun(event.target.value)} placeholder="stun.example.com:3478" />
        </Field>
        <div>
          <button
            type="button"
            className="button secondary small"
            onClick={() => {
              void api
                .setStunServer(stun.trim() ? stun.trim() : null)
                .then(() => {
                  props.notify(copy.common.save, "ok");
                  props.onChanged();
                })
                .catch((error) => props.notify(errorText(error, copy), "danger"));
            }}
          >
            {copy.settings.save}
          </button>
        </div>
        <ReadField label="Socket" value={snapshot.helper.socket} mono />
        <div className="member-row">
          <span>{copy.settings.discovery}</span>
          <Badge tone={snapshot.discovery.available ? "ok" : "warn"}>
            {snapshot.discovery.available ? copy.common.yes : copy.common.no}
          </Badge>
        </div>
        {snapshot.discovery.detail && <p className="hint">{snapshot.discovery.detail}</p>}
        {snapshot.discovery.peers.map((peer) => (
          <div className="member-row" key={peer.device_id}>
            <strong>{peer.display_name}</strong>
            <span className="mono">{peer.addresses.join(", ") || "—"}</span>
            <Badge tone={peer.trusted ? "ok" : "warn"}>{peer.trusted ? copy.states.trusted : copy.states.untrusted}</Badge>
          </div>
        ))}
      </details>
    </div>
  );
}

export function PublishPage(props: { copy: Dict }) {
  return (
    <div className="page">
      <p className="page-lead">{props.copy.publish.body}</p>
    </div>
  );
}
