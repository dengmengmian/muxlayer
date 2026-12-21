import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "./api";
import type { DesktopSnapshot, DeviceView, RemoteExitView, RemoteServiceStatus, RemoteTerminalSession } from "./types";
import type { DesktopCopy } from "./desktopCopy";
import { formatCopy } from "./desktopCopy";
import { shortId } from "./format";
import { Badge, Icon, Modal, ReadField } from "./ui";

export interface DeviceGroup {
  device: DeviceView;
  memberships: DeviceView[];
  personal: boolean;
  shared: DeviceView | null;
  legacy: boolean;
  online: boolean;
}

const DISCOVERY_ONLINE_MS = 90_000;

export function groupDevices(snapshot: DesktopSnapshot, now = Date.now()): DeviceGroup[] {
  const groups = new Map<string, DeviceView[]>();
  for (const device of snapshot.devices) {
    const list = groups.get(device.device_id) ?? [];
    list.push(device);
    groups.set(device.device_id, list);
  }
  const discovered = new Map(
    snapshot.discovery.peers.map((peer) => [peer.device_id, peer.last_seen_ms]),
  );
  return [...groups.entries()].map(([deviceId, memberships]) => {
    const local = memberships.find((device) => device.is_local) ?? null;
    const personalMembership = memberships.find((device) => device.personal) ?? null;
    const sharedMembership = memberships.find((device) => device.shared_direction) ?? null;
    const connected = memberships.find((device) => device.connected) ?? null;
    const representative =
      local ??
      personalMembership ??
      sharedMembership ??
      connected ??
      memberships[0];
    const personal = memberships.some((device) => device.personal) || representative.is_local;
    const shared = sharedMembership;
    const legacy = !personal && !shared;
    const lastSeen = discovered.get(deviceId) ?? 0;
    return {
      device: representative,
      memberships,
      personal,
      shared,
      legacy,
      online:
        representative.is_local ||
        representative.connected ||
        (lastSeen > 0 && now - lastSeen <= DISCOVERY_ONLINE_MS),
    };
  });
}

function peerSession(snapshot: DesktopSnapshot, deviceId: string): string | null {
  return snapshot.session.peer === deviceId ? snapshot.session.state : null;
}

function statusFor(group: DeviceGroup, copy: DesktopCopy, snapshot: DesktopSnapshot): string {
  const { device } = group;
  if (device.is_local) return copy.common.local;
  if (device.shared_direction === "granted_by_me") return copy.devices.sharedByMe;
  if (!device.trusted) return copy.devices.statusUntrusted;
  const session = peerSession(snapshot, device.device_id);
  if (session === "connecting") return copy.devices.statusConnecting;
  if (session === "reconnecting") return copy.common.reconnecting;
  if (session === "degraded") return copy.devices.statusDegraded;
  if (session === "failed") return copy.devices.statusFailed;
  if (device.connected) return copy.devices.statusSession;
  if (group.online) return copy.devices.statusDiscovered;
  return copy.devices.statusOffline;
}

function nextStepFor(group: DeviceGroup, copy: DesktopCopy, snapshot: DesktopSnapshot): string | null {
  const { device } = group;
  if (device.is_local) return null;
  if (device.shared_direction === "granted_by_me") return null;
  if (!device.trusted) return copy.devices.untrustedNext;
  const session = peerSession(snapshot, device.device_id);
  if (session === "connecting" || session === "reconnecting") return copy.devices.connectingNext;
  if (session === "degraded") return copy.devices.degradedNext;
  if (session === "failed") return copy.devices.failedNext;
  if (device.connected) return null;
  if (group.online) return copy.devices.onlineNext;
  return copy.devices.offlineNext;
}

function supports(group: DeviceGroup, service: "terminal" | "files" | "desktop" | "exit"): boolean {
  const { device } = group;
  if (device.is_local) return false;
  if (device.shared_direction === "granted_by_me") return false;
  if (device.shared_direction === "granted_to_me") {
    return device.shared_services.includes(service);
  }
  // Personal-group and legacy trusted devices keep their existing capability
  // surface. The peer's own inbound policy remains the final authority.
  return device.trusted;
}


export function DeviceHome(props: {
  snapshot: DesktopSnapshot;
  selectedId: string | null;
  copy: DesktopCopy;
  busy: boolean;
  exitView: RemoteExitView | null;
  exitBusy: boolean;
  exitError: unknown;
  onSelect: (device: DeviceView) => void;
  onTerminal: (device: DeviceView) => void;
  onFiles: (device: DeviceView) => void;
  onDesktop: (device: DeviceView) => void;
  onConnect: (device: DeviceView) => void;
  onTrust: (device: DeviceView) => void;
  onDisconnect: () => void;
  onTerminalSettings: (device: DeviceView) => void;
  onRename: (name: string) => void;
  onOpenSession: (device: DeviceView, sessionId: string) => void;
  onEndSession: (device: DeviceView, sessionId: string) => Promise<void>;
  onGrantAccess: (device: DeviceView) => void;
  onUntrust: (device: DeviceView) => void;
  onRevokeDevice: (device: DeviceView) => void;
  onRevokeShare: (device: DeviceView) => void;
  onAddDevice: () => void;
  onOpenShareSettings: () => void;
  onExitStart: (device: DeviceView, egressId: string) => void;
  onExitStop: () => void;
  onOpenDiagnostics: (device: DeviceView) => void;
  onChanged: () => void;
  notify: (message: string, tone?: "ok" | "warn" | "danger") => void;
}) {
  const { snapshot, copy } = props;
  const groups = useMemo(() => groupDevices(snapshot), [snapshot]);
  const selected =
    groups.find((group) => group.device.device_id === props.selectedId) ??
    groups.find((group) => !group.device.is_local) ??
    groups[0] ??
    null;
  const myDevices = groups.filter((group) => group.personal);
  const sharedDevices = groups.filter((group) => !group.personal && group.shared);
  const legacyDevices = groups.filter((group) => group.legacy);
  const local = groups.find((group) => group.device.is_local) ?? null;

  const section = (
    title: string,
    items: DeviceGroup[],
    empty: string,
  ) => (
    <div className="device-list-group">
      <div className="device-list-label">
        <span>{title}</span>
        <span className="device-list-count">{items.length}</span>
      </div>
      {items.length === 0 ? (
        <div className="device-list-empty">{empty}</div>
      ) : (
        items.map((group) => (
          <button
            type="button"
            key={group.device.device_id}
            className={
              selected?.device.device_id === group.device.device_id
                ? "device-list-item active"
                : "device-list-item"
            }
            onClick={() => props.onSelect(group.device)}
          >
            <span
              className={`device-list-dot ${
                group.device.is_local || group.online || group.device.connected
                  ? "online"
                  : "offline"
              }`}
              aria-hidden="true"
            />
            <span className="device-list-text">
              <strong>{group.device.display_name}</strong>
              <small>{statusFor(group, copy, snapshot)}</small>
            </span>
            {group.device.is_local && <span className="device-pill">{copy.common.local}</span>}
            {group.device.shared_direction === "granted_to_me" && (
              <span className="device-pill">{copy.common.shared}</span>
            )}
            {group.device.shared_direction === "granted_by_me" && (
              <span className="device-pill">{copy.devices.sharedByMe}</span>
            )}
          </button>
        ))
      )}
    </div>
  );

  return (
    <div className="device-home">
      <aside className="device-list" aria-label={copy.devices.list}>
        <div className="device-list-head">
          <h1>{copy.devices.list}</h1>
          <button
            type="button"
            className="button primary small"
            onClick={props.onAddDevice}
          >
            {myDevices.length <= 1 && sharedDevices.length === 0
              ? copy.devices.connectMyOtherDevice
              : `+ ${copy.devices.addDevice}`}
          </button>
        </div>
        {section(copy.devices.myDevices, myDevices, copy.devices.noPeers)}
        {sharedDevices.length > 0 &&
          section(copy.devices.sharedDevices, sharedDevices, copy.devices.noDevices)}
        {legacyDevices.length > 0 && section(copy.devices.legacyDevices, legacyDevices, copy.devices.noDevices)}
        {groups.length === 0 && (
          <div className="device-list-empty">
            <p>{copy.devices.noDevices}</p>
            <button type="button" className="button secondary small" onClick={props.onAddDevice}>
              {copy.devices.addDevice}
            </button>
          </div>
        )}
      </aside>
      <section className="device-detail">
        {selected ? (
          <DeviceDetail
            key={selected.device.device_id}
            group={selected}
            snapshot={snapshot}
            copy={copy}
            busy={props.busy}
            exitView={props.exitView}
            exitBusy={props.exitBusy}
            exitError={props.exitError}
            onTerminal={props.onTerminal}
            onFiles={props.onFiles}
            onDesktop={props.onDesktop}
            onConnect={props.onConnect}
            onTrust={props.onTrust}
            onDisconnect={props.onDisconnect}
            onTerminalSettings={props.onTerminalSettings}
            onRename={props.onRename}
            onOpenSession={props.onOpenSession}
            onEndSession={props.onEndSession}
            onGrantAccess={props.onGrantAccess}
            onUntrust={props.onUntrust}
            onRevokeDevice={props.onRevokeDevice}
            onRevokeShare={props.onRevokeShare}
            onExitStart={props.onExitStart}
            onExitStop={props.onExitStop}
            onOpenDiagnostics={props.onOpenDiagnostics}
            onOpenShareSettings={props.onOpenShareSettings}
            onAddDevice={props.onAddDevice}
            onChanged={props.onChanged}
            notify={props.notify}
            local={local}
          />
        ) : (
          <div className="device-detail-empty">
            <Icon name="peer" size={28} />
            <h2>{copy.devices.noDevices}</h2>
            <p>{copy.devices.noPeers}</p>
            <button type="button" className="button primary" onClick={props.onAddDevice}>
              {copy.devices.addDevice}
            </button>
          </div>
        )}
      </section>
    </div>
  );
}

function DeviceDetail(props: {
  group: DeviceGroup;
  snapshot: DesktopSnapshot;
  local: DeviceGroup | null;
  copy: DesktopCopy;
  busy: boolean;
  exitView: RemoteExitView | null;
  exitBusy: boolean;
  exitError: unknown;
  onTerminal: (device: DeviceView) => void;
  onFiles: (device: DeviceView) => void;
  onDesktop: (device: DeviceView) => void;
  onConnect: (device: DeviceView) => void;
  onTrust: (device: DeviceView) => void;
  onDisconnect: () => void;
  onTerminalSettings: (device: DeviceView) => void;
  onRename: (name: string) => void;
  onOpenSession: (device: DeviceView, sessionId: string) => void;
  onEndSession: (device: DeviceView, sessionId: string) => Promise<void>;
  onGrantAccess: (device: DeviceView) => void;
  onUntrust: (device: DeviceView) => void;
  onRevokeDevice: (device: DeviceView) => void;
  onRevokeShare: (device: DeviceView) => void;
  onExitStart: (device: DeviceView, egressId: string) => void;
  onExitStop: () => void;
  onOpenDiagnostics: (device: DeviceView) => void;
  onOpenShareSettings: () => void;
  onAddDevice: () => void;
  onChanged: () => void;
  notify: (message: string, tone?: "ok" | "warn" | "danger") => void;
}) {
  const { group, copy, exitView } = props;
  const device = group.device;
  const local = device.is_local;
  const [sessions, setSessions] = useState<RemoteTerminalSession[]>([]);
  const [sessionsLoading, setSessionsLoading] = useState(false);
  const [probe, setProbe] = useState<RemoteServiceStatus | null>(null);
  const [probeError, setProbeError] = useState<string | null>(null);
  const [diagnostics, setDiagnostics] = useState(false);
  const [renameOpen, setRenameOpen] = useState(false);
  const [rename, setRename] = useState(device.display_name);
  const [moreOpen, setMoreOpen] = useState(false);
  const [confirm, setConfirm] = useState<{ title: string; body: string; action: () => void } | null>(
    null,
  );

  const canListSessions =
    !local && device.trusted && device.connected && device.shared_direction !== "granted_by_me";
  const loadSessions = useCallback(async () => {
    if (!canListSessions) {
      setSessions([]);
      return;
    }
    setSessionsLoading(true);
    try {
      setSessions(await api.listRemoteSessions(device.device_id));
    } catch {
      setSessions([]);
    } finally {
      setSessionsLoading(false);
    }
  }, [canListSessions, device.device_id]);

  useEffect(() => {
    void loadSessions();
  }, [loadSessions]);

  useEffect(() => {
    if (!device.connected || local) {
      setProbe(null);
      setProbeError(null);
      return;
    }
    let active = true;
    api
      .probePeerServices(device.device_id)
      .then((status) => {
        if (active) {
          setProbe(status);
          setProbeError(null);
        }
      })
      .catch((error) => {
        if (!active) return;
        setProbe(null);
        setProbeError(typeof error === "string" ? error : "probe failed");
      });
    return () => {
      active = false;
    };
  }, [device.connected, device.device_id, local]);

  useEffect(() => {
    const onPointer = (event: MouseEvent) => {
      if (moreOpen && !(event.target as Element).closest(".device-more")) setMoreOpen(false);
    };
    document.addEventListener("mousedown", onPointer);
    return () => document.removeEventListener("mousedown", onPointer);
  }, [moreOpen]);

  const detached = sessions.filter((session) => !session.attached);
  const networkRole = props.snapshot.networks.find(
    (network) => network.network_id === device.network_id,
  )?.role;
  const canTerminal = supports(group, "terminal");
  const canExit = supports(group, "exit") || local;
  const exitNode =
    exitView?.nodes.find(
      (node) =>
        node.provider_device_id === device.device_id &&
        (node.availability === "advertised" || node.availability === "data_plane_ready"),
    ) ?? null;
  const exitDataReady = exitNode?.advertisement.body.capabilities.data_plane_ready ?? false;
  const activeGrant =
    exitView?.session.state === "active" && exitView.session.role === "consumer"
      ? exitView.grants.find(
          (grant) => grant.status === "active" && grant.grant_id === exitView.session.grant_id,
        ) ?? null
      : null;
  const activeNode = activeGrant
    ? exitView?.nodes.find((node) => node.egress_id === activeGrant.egress_id) ?? null
    : null;
  const exitActiveHere = activeNode?.provider_device_id === device.device_id;
  const exitGrantedHere =
    activeGrant !== null && activeNode?.provider_device_id === device.device_id;
  const exitPending =
    exitView?.session.state === "activating" ||
    exitView?.session.state === "degraded" ||
    exitView?.session.state === "recovering";
  const status = statusFor(group, copy, props.snapshot);
  const nextStep = nextStepFor(group, copy, props.snapshot);
  const sessionState = peerSession(props.snapshot, device.device_id);
  const sessionBusy = sessionState === "connecting" || sessionState === "reconnecting";
  const deviceOnline =
    local ||
    device.connected ||
    group.online ||
    sessionBusy ||
    sessionState === "degraded";
  const probeKnown = device.connected && probe !== null;
  const dotOnline = deviceOnline;
  const sshAddress =
    device.ssh.alias ??
    (device.ssh.username && device.address_v4
      ? `ssh ${device.ssh.username}@${device.address_v4}`
      : device.address_v4
        ? `ssh ${device.address_v4}`
        : "—");

  type ActionKind = "terminal" | "files" | "desktop";
  const availability = (kind: ActionKind): { enabled: boolean; detail: string } => {
    if (local || device.shared_direction === "granted_by_me") {
      return { enabled: false, detail: "" };
    }
    if (!device.trusted) {
      return { enabled: false, detail: copy.devices.untrustedNext };
    }
    if (
      device.shared_direction === "granted_to_me" &&
      !device.shared_services.includes(kind)
    ) {
      return { enabled: false, detail: copy.devices.notShared };
    }
    if (!deviceOnline) {
      return { enabled: false, detail: copy.devices.actionOffline };
    }
    if (sessionBusy) {
      return { enabled: false, detail: copy.devices.actionConnecting };
    }
    if (sessionState === "failed") {
      return { enabled: false, detail: copy.devices.failedNext };
    }
    if (probeKnown && probe) {
      if (kind === "desktop" && !probe.screen_sharing_listening) {
        return { enabled: false, detail: copy.devices.desktopUnavailable };
      }
      if ((kind === "terminal" || kind === "files") && !probe.ssh_listening) {
        return { enabled: false, detail: copy.devices.sshUnavailable };
      }
    }
    if ((kind === "terminal" || kind === "files") && !device.ssh.configured) {
      return { enabled: true, detail: copy.devices.firstSetup };
    }
    const base =
      kind === "desktop"
        ? copy.devices.remoteDesktopDetail
        : kind === "files"
          ? copy.devices.filesDetail
          : copy.devices.terminalDetail;
    return {
      enabled: true,
      detail: device.connected ? base : `${base} · ${copy.devices.actionConnects}`,
    };
  };

  const terminalState = availability("terminal");
  const filesState = availability("files");
  const desktopState = availability("desktop");

  const exitAvailability = (() => {
    if (local) return { enabled: false, detail: "" };
    if (!device.trusted) return { enabled: false, detail: copy.devices.untrustedNext };
    if (!deviceOnline) return { enabled: false, detail: copy.devices.actionOffline };
    if (sessionBusy) return { enabled: false, detail: copy.devices.actionConnecting };
    if (sessionState === "failed") return { enabled: false, detail: copy.devices.failedNext };
    if (exitActiveHere || exitGrantedHere || exitPending) {
      return {
        enabled: true,
        detail: exitActiveHere
          ? copy.devices.exitActiveDetail
          : exitPending
            ? copy.devices.exitSwitching
            : copy.devices.exitGrantedDetail,
      };
    }
    if (!exitView) return { enabled: false, detail: copy.devices.exitChecking };
    if (!exitView.data_plane_supported) {
      return { enabled: false, detail: copy.settings.exitUnsupported };
    }
    if (!exitNode) return { enabled: false, detail: copy.devices.exitUnavailable };
    if (!exitDataReady) return { enabled: false, detail: copy.devices.exitNotReady };
    return { enabled: true, detail: copy.devices.exitReady };
  })();

  const actionSummary = (() => {
    if (local || device.shared_direction === "granted_by_me") return "—";
    if (!device.trusted) return copy.devices.stateUntrusted;
    if (!deviceOnline) return copy.devices.opsOffline;
    if (sessionBusy) return copy.devices.opsConnecting;
    const available: string[] = [];
    if (desktopState.enabled) available.push(copy.devices.remoteDesktop);
    if (filesState.enabled) available.push(copy.devices.files);
    if (terminalState.enabled) available.push(copy.devices.terminal);
    if (available.length === 3) return copy.devices.opsReady;
    if (available.length > 0) {
      return formatCopy(copy.devices.opsPartial, { available: available.join("、") });
    }
    return formatCopy(copy.devices.opsUnavailable, {
      reason: desktopState.detail || filesState.detail || terminalState.detail,
    });
  })();

  const exitSummary = (() => {
    if (local) return copy.devices.exitLocal;
    if (device.shared_direction === "granted_by_me") return "—";
    if (exitActiveHere) return formatCopy(copy.devices.exitActive, { name: device.display_name });
    if (exitPending) return copy.devices.exitSwitching;
    if (exitGrantedHere) return copy.devices.exitGrantedDetail;
    if (!deviceOnline) return copy.devices.stateOffline;
    if (!exitView) return copy.devices.exitChecking;
    if (!exitNode) return copy.devices.exitUnavailable;
    if (!exitDataReady) return copy.devices.exitNotReady;
    return formatCopy(copy.devices.exitAvailable, { name: device.display_name });
  })();

  const deviceStateLabel = local
    ? copy.devices.stateLocal
    : device.trusted
      ? (sessionState === "degraded" ? copy.devices.statusDegraded : status)
      : copy.devices.stateUntrusted;

  const action = (
    label: string,
    detail: string,
    icon: "remote" | "peer" | "exit" | "local",
    onClick: () => void,
    disabled: boolean,
    tone?: "primary",
  ) => (
    <button
      type="button"
      className={`action-card${tone === "primary" ? " primary" : ""}`}
      disabled={disabled || props.busy}
      onClick={onClick}
    >
      <span className="action-icon">
        <Icon name={icon} size={20} />
      </span>
      <span className="action-text">
        <strong>{label}</strong>
        <small>{detail}</small>
      </span>
    </button>
  );

  const openTerminal = () => {
    if (detached.length > 0) {
      props.onOpenSession(device, detached[0].id);
      return;
    }
    props.onTerminal(device);
  };

  return (
    <div className="device-detail-body">
      <header className="device-detail-head">
        <div className="device-detail-title">
          <span className={`device-avatar ${dotOnline ? "online" : "offline"}`}>
            <Icon name={local ? "local" : "peer"} size={24} />
          </span>
          <div>
            <div className="device-title-line">
              <h2>{device.display_name}</h2>
              {local && <Badge tone="ok">{copy.common.local}</Badge>}
              {device.shared_direction === "granted_to_me" && (
                <Badge tone="warn">{copy.devices.sharedToMe}</Badge>
              )}
              {device.shared_direction === "granted_by_me" && (
                <Badge tone="idle">{copy.devices.sharedByMe}</Badge>
              )}
              {group.legacy && <Badge tone="idle">{copy.devices.legacyDevices}</Badge>}
            </div>
            <div className="device-subline">
              <span className={`status-line ${dotOnline ? "online" : "offline"}`}>
                <span className={`status-dot ${dotOnline ? "online" : "offline"}`} />
                {status}
              </span>
              <span className="muted">{device.personal ? copy.devices.personalGroup : device.network_name}</span>
              {device.address_v4 && <span className="mono">{device.address_v4}</span>}
            </div>
          </div>
        </div>
        <div className="device-detail-actions">
          {local && (
            <>
              <button type="button" className="button secondary small" onClick={props.onOpenShareSettings}>
                {copy.settings.shareThisMac}
              </button>
              <button type="button" className="button primary small" onClick={props.onAddDevice}>
                {copy.devices.connectMyOtherDevice}
              </button>
            </>
          )}
          {!local && !device.trusted && (
            <button type="button" className="button primary" onClick={() => props.onTrust(device)}>
              {copy.common.trust}
            </button>
          )}
          <div className="device-more">
            <button
              type="button"
              className="button ghost small"
              aria-expanded={moreOpen}
              onClick={() => setMoreOpen((value) => !value)}
            >
              {copy.common.more} ▾
            </button>
            {moreOpen && (
              <div className="device-more-menu">
                {local && (
                  <button
                    type="button"
                    onClick={() => {
                      setMoreOpen(false);
                      setRename(device.display_name);
                      setRenameOpen(true);
                    }}
                  >
                    {copy.common.rename}
                  </button>
                )}
                {!local && device.ssh.configured && (
                  <button
                    type="button"
                    onClick={() => {
                      setMoreOpen(false);
                      props.onTerminalSettings(device);
                    }}
                  >
                    {copy.devices.terminalSettings}
                  </button>
                )}
                {!local && device.shared_direction !== "granted_by_me" && (
                  <button
                    type="button"
                    onClick={() => {
                      setMoreOpen(false);
                      props.onGrantAccess(device);
                    }}
                  >
                    {copy.devices.grantAccess}
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => {
                    setMoreOpen(false);
                    setDiagnostics(true);
                  }}
                >
                  {copy.common.viewDetails}
                </button>
                {!local && device.connected && (
                  <button
                    type="button"
                    onClick={() => {
                      setMoreOpen(false);
                      props.onDisconnect();
                    }}
                  >
                    {copy.common.disconnect}
                  </button>
                )}
                {local && (
                  <button type="button" onClick={props.onOpenShareSettings}>
                    {copy.devices.shareSettings}
                  </button>
                )}
                {!local && device.shared_direction && (
                  <button
                    type="button"
                    className="danger"
                    onClick={() => {
                      setMoreOpen(false);
                      setConfirm({
                        title: copy.pairing.shareRevoke,
                        body: copy.pairing.shareRevokeConfirm,
                        action: () => props.onRevokeShare(device),
                      });
                    }}
                  >
                    {copy.common.revoke}
                  </button>
                )}
                {!local && !device.shared_direction && device.trusted && (
                  <button
                    type="button"
                    className="danger"
                    onClick={() => {
                      setMoreOpen(false);
                      setConfirm({
                        title: copy.common.untrust,
                        body: copy.common.untrust,
                        action: () => props.onUntrust(device),
                      });
                    }}
                  >
                    {copy.common.untrust}
                  </button>
                )}
                {!local && !device.shared_direction && networkRole === "admin" && (
                  <button
                    type="button"
                    className="danger"
                    onClick={() => {
                      setMoreOpen(false);
                      setConfirm({
                        title: copy.common.revoke,
                        body: copy.common.revoke,
                        action: () => props.onRevokeDevice(device),
                      });
                    }}
                  >
                    {copy.common.revoke}
                  </button>
                )}
              </div>
            )}
          </div>
        </div>
      </header>

      {!local && device.shared_direction !== "granted_by_me" && (
        <div className="status-summary">
          <div className="status-summary-item">
            <span>{copy.devices.deviceState}</span>
            <strong>{deviceStateLabel}</strong>
          </div>
          <div className="status-summary-item">
            <span>{copy.devices.operationsState}</span>
            <strong>{actionSummary}</strong>
          </div>
          <div className="status-summary-item">
            <span>{copy.devices.exitState}</span>
            <strong>{exitSummary}</strong>
          </div>
        </div>
      )}

      {nextStep && (
        <div className={`device-next ${!device.trusted ? "warn" : "idle"}`}>
          <div>
            <strong>{status}</strong>
            <p>{nextStep}</p>
          </div>
          {!device.trusted ? (
            <button type="button" className="button primary small" onClick={() => props.onTrust(device)}>
              {copy.common.trust}
            </button>
          ) : device.connected || sessionBusy ? null : (
            <button
              type="button"
              className="button secondary small"
              disabled={props.busy}
              onClick={() => props.onConnect(device)}
            >
              {copy.common.connect}
            </button>
          )}
        </div>
      )}

      {local ? (
        <div className="local-card">
          <p>{copy.devices.localHint}</p>
          <div className="inline-actions">
            <button type="button" className="button secondary" onClick={props.onOpenShareSettings}>
              {copy.settings.shareThisMac}
            </button>
            <button type="button" className="button ghost" onClick={props.onAddDevice}>
              {copy.devices.connectMyOtherDevice}
            </button>
          </div>
        </div>
      ) : device.shared_direction === "granted_by_me" ? (
        <div className="local-card">
          <p>
            {device.display_name} · {copy.devices.sharedByMe}
          </p>
          <div className="service-tags">
            {device.shared_services.map((service) => (
              <span key={service} className="service-tag">
                {(copy.pairing.shareServices as Record<string, string>)[service] ?? service}
              </span>
            ))}
          </div>
          <button
            type="button"
            className="button danger small"
            onClick={() =>
              setConfirm({
                title: copy.pairing.shareRevoke,
                body: copy.pairing.shareRevokeConfirm,
                action: () => props.onRevokeShare(device),
              })
            }
          >
            {copy.pairing.shareRevoke}
          </button>
        </div>
      ) : (
        <>
          <div className="action-grid">
            {action(
              copy.devices.remoteDesktop,
              desktopState.detail || copy.devices.remoteDesktopDetail,
              "remote",
              () => props.onDesktop(device),
              !desktopState.enabled,
            )}
            {action(
              copy.devices.files,
              filesState.detail || copy.devices.filesDetail,
              "peer",
              () => props.onFiles(device),
              !filesState.enabled,
            )}
            {action(
              copy.devices.terminal,
              terminalState.detail || copy.devices.terminalDetail,
              "local",
              openTerminal,
              !terminalState.enabled,
              "primary",
            )}
            {canExit && (
              action(
                exitActiveHere || exitGrantedHere || exitPending
                  ? copy.devices.stopExit
                  : copy.devices.exit,
                exitAvailability.detail,
                "exit",
                () => {
                  if (exitActiveHere || exitGrantedHere || exitPending) {
                    props.onExitStop();
                  } else if (exitNode && exitDataReady) {
                    props.onExitStart(device, exitNode.egress_id);
                  }
                },
                !exitAvailability.enabled || props.exitBusy,
              )
            )}
          </div>
          {canTerminal && !device.ssh.configured && (
            <div className="inline-note">
              {copy.devices.terminalNeedsSetup}
              <button
                type="button"
                className="link-button"
                onClick={() => props.onTerminalSettings(device)}
              >
                {copy.devices.terminalSetup}
              </button>
            </div>
          )}

          {detached.length > 0 && (
            <div className="resume-strip">
              <div>
                <strong>{copy.devices.terminalResume}</strong>
                <span>
                  {shortId(detached[0].id, 12)} · {copy.devices.sessionDetached}
                </span>
              </div>
              <button
                type="button"
                className="button secondary small"
                onClick={() => props.onOpenSession(device, detached[0].id)}
              >
                {copy.devices.sessionOpen}
              </button>
            </div>
          )}

          {(props.exitBusy ||
            exitActiveHere ||
            exitGrantedHere ||
            exitPending ||
            props.exitError !== null) && (
            <div
              className={`exit-status ${
                props.exitBusy
                  ? "warn"
                  : exitActiveHere
                    ? "ok"
                    : exitPending || exitGrantedHere
                      ? "warn"
                      : "danger"
              }`}
            >
              <div>
                <strong>
                  {props.exitBusy
                    ? exitActiveHere || exitGrantedHere
                      ? copy.devices.exitStopping
                      : copy.devices.exitSwitching
                    : exitActiveHere
                      ? formatCopy(copy.devices.exitActive, { name: device.display_name })
                      : exitView?.session.state === "recovering"
                        ? copy.devices.exitRestoring
                        : exitPending
                          ? copy.devices.exitSwitching
                          : exitGrantedHere
                            ? copy.devices.exitGrantedDetail
                            : copy.devices.exitFailed}
                </strong>
                {props.exitError !== null && (
                  <p>{typeof props.exitError === "string" ? props.exitError : copy.errors.exitStartFailed}</p>
                )}
                {exitView !== null && !exitNode && !exitActiveHere && !exitPending && !props.exitBusy && (
                  <p>{copy.devices.exitProviderDisabledHint}</p>
                )}
              </div>
              {(exitActiveHere || exitGrantedHere || exitPending) && !props.exitBusy && (
                <button type="button" className="button danger small" onClick={props.onExitStop}>
                  {copy.devices.stopExit}
                </button>
              )}
            </div>
          )}
        </>
      )}

      <section className="detail-section">
        <button
          type="button"
          className="detail-toggle"
          aria-expanded={diagnostics}
          onClick={() => setDiagnostics((value) => !value)}
        >
          <strong>{copy.devices.connectionDetails}</strong>
          <span>{diagnostics ? "−" : "+"}</span>
        </button>
        {diagnostics && (
          <div className="detail-grid">
            <ReadField label={copy.devices.virtualIp} value={device.address_v4 ?? "—"} mono />
            <ReadField label={copy.devices.sshAddress} value={sshAddress} mono />
            <ReadField
              label={copy.devices.path}
              value={
                props.snapshot.session.peer === device.device_id
                  ? pathLabel(props.snapshot, copy)
                  : "—"
              }
            />
            <ReadField label={copy.devices.deviceId} value={device.device_id} mono />
            <ReadField label={copy.devices.network} value={device.network_name} />
            <ReadField
              label={copy.devices.probeSsh}
              value={
                probe
                  ? probe.ssh_listening
                    ? copy.devices.reachable
                    : copy.devices.unreachable
                  : copy.devices.notProbed
              }
            />
            <ReadField
              label={copy.devices.probeDesktop}
              value={
                probe
                  ? probe.screen_sharing_listening
                    ? copy.devices.reachable
                    : copy.devices.unreachable
                  : copy.devices.notProbed
              }
            />
            {probeError && <ReadField label="probe" value={probeError} mono />}
          </div>
        )}
        <button type="button" className="link-button" onClick={() => setDiagnostics(true)}>
          {copy.devices.openDiagnostics}
        </button>
      </section>

      {sessions.length > 0 && (
        <section className="detail-section">
          <div className="detail-head">
            <strong>{copy.devices.sessions}</strong>
            <button
              type="button"
              className="button ghost small"
              disabled={sessionsLoading}
              onClick={() => void loadSessions()}
            >
              {copy.common.refresh}
            </button>
          </div>
          {sessions.map((session) => (
            <div className="session-row" key={session.id}>
              <span className="mono">{shortId(session.id, 12)}</span>
              <span className="muted">
                {session.attached ? copy.devices.sessionAttached : copy.devices.sessionDetached}
              </span>
              <button
                type="button"
                className="button ghost small"
                onClick={() => props.onOpenSession(device, session.id)}
              >
                {copy.devices.sessionOpen}
              </button>
              <button
                type="button"
                className="button ghost small danger"
                onClick={() =>
                  setConfirm({
                    title: copy.devices.sessionEnd,
                    body: copy.devices.sessionEndConfirm,
                    action: () => {
                      void props.onEndSession(device, session.id).then(() => void loadSessions());
                    },
                  })
                }
              >
                {copy.devices.sessionEnd}
              </button>
            </div>
          ))}
        </section>
      )}

      {renameOpen && (
        <Modal
          title={copy.devices.renameTitle}
          subtitle={copy.devices.renameBody}
          onClose={() => setRenameOpen(false)}
          footer={
            <>
              <button type="button" className="button ghost" onClick={() => setRenameOpen(false)}>
                {copy.common.cancel}
              </button>
              <button
                type="button"
                className="button primary"
                disabled={!rename.trim()}
                onClick={() => {
                  props.onRename(rename.trim());
                  setRenameOpen(false);
                }}
              >
                {copy.common.save}
              </button>
            </>
          }
        >
          <label className="field">
            <span>{copy.settings.deviceName}</span>
            <input
              autoFocus
              value={rename}
              onChange={(event) => setRename(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && rename.trim()) {
                  props.onRename(rename.trim());
                  setRenameOpen(false);
                }
              }}
            />
            <small className="field-hint">{copy.settings.deviceNameHint}</small>
          </label>
        </Modal>
      )}

      {diagnostics && (
        <DiagnosticsModal
          group={group}
          snapshot={props.snapshot}
          copy={copy}
          probe={probe}
          probeError={probeError}
          exitView={exitView}
          onClose={() => setDiagnostics(false)}
          onOpenAdvanced={() => {
            setDiagnostics(false);
            props.onOpenDiagnostics(device);
          }}
          onProbe={() => {
            void api
              .probePeerServices(device.device_id)
              .then((status) => {
                setProbe(status);
                setProbeError(null);
              })
              .catch((error) => {
                setProbe(null);
                setProbeError(typeof error === "string" ? error : "probe failed");
              });
          }}
        />
      )}

      {confirm && (
        <Modal
          title={confirm.title}
          onClose={() => setConfirm(null)}
          footer={
            <>
              <button type="button" className="button ghost" onClick={() => setConfirm(null)}>
                {copy.common.cancel}
              </button>
              <button
                type="button"
                className="button danger"
                onClick={() => {
                  confirm.action();
                  setConfirm(null);
                }}
              >
                {copy.common.confirm}
              </button>
            </>
          }
        >
          <p>{confirm.body}</p>
        </Modal>
      )}
    </div>
  );
}

function pathLabel(snapshot: DesktopSnapshot, copy: DesktopCopy): string {
  if (snapshot.session.path === "direct") return copy.devices.direct;
  if (snapshot.session.path === "relayed") return copy.devices.relayed;
  return snapshot.session.path ?? "—";
}

function DiagnosticsModal(props: {
  group: DeviceGroup;
  snapshot: DesktopSnapshot;
  copy: DesktopCopy;
  probe: RemoteServiceStatus | null;
  probeError: string | null;
  exitView: RemoteExitView | null;
  onClose: () => void;
  onOpenAdvanced: () => void;
  onProbe: () => void;
}) {
  const { group, copy } = props;
  return (
    <Modal
      title={copy.diagnostics.title}
      subtitle={group.device.display_name}
      onClose={props.onClose}
      footer={
        <>
          <button type="button" className="button ghost" onClick={props.onClose}>
            {copy.common.close}
          </button>
          <button type="button" className="button secondary" onClick={props.onProbe}>
            {copy.devices.probe}
          </button>
          <button type="button" className="button primary" onClick={props.onOpenAdvanced}>
            {copy.diagnostics.openAdvanced}
          </button>
        </>
      }
    >
      <div className="detail-grid">
        <ReadField label={copy.devices.deviceId} value={group.device.device_id} mono />
        <ReadField label={copy.devices.virtualIp} value={group.device.address_v4 ?? "—"} mono />
        <ReadField label={copy.diagnostics.helper} value={group.device.connected ? "connected" : "idle"} />
        <ReadField
          label={copy.devices.probeSsh}
          value={
            props.probe
              ? props.probe.ssh_listening
                ? copy.devices.reachable
                : copy.devices.unreachable
              : copy.devices.notProbed
          }
        />
        <ReadField
          label={copy.devices.probeDesktop}
          value={
            props.probe
              ? props.probe.screen_sharing_listening
                ? copy.devices.reachable
                : copy.devices.unreachable
              : copy.devices.notProbed
          }
        />
        {props.probeError && <ReadField label="probe" value={props.probeError} mono />}
        <ReadField label={copy.diagnostics.session} value={props.snapshot.session.state} />
        <ReadField
          label={copy.devices.path}
          value={
            props.snapshot.session.peer === group.device.device_id
              ? pathLabel(props.snapshot, copy)
              : "—"
          }
        />
        <ReadField label={copy.diagnostics.underlay} value={props.snapshot.session.underlay ?? "—"} />
        <ReadField
          label={copy.diagnostics.rtt}
          value={props.snapshot.session.rtt_ms !== null ? `${props.snapshot.session.rtt_ms} ms` : "—"}
        />
        <ReadField label={copy.diagnostics.tun} value={props.snapshot.session.tun ?? "—"} mono />
        <ReadField
          label={copy.diagnostics.relay}
          value={
            props.snapshot.session.relay_ticket
              ? `${props.snapshot.session.relay_ticket.state} · gen ${props.snapshot.session.relay_ticket.generation}`
              : "—"
          }
        />
        <ReadField
          label={copy.diagnostics.lease}
          value={
            props.snapshot.session.authorization
              ? `${Math.ceil(props.snapshot.session.authorization.lease_remaining_ms / 1000)}s`
              : "—"
          }
        />
        <ReadField
          label={copy.diagnostics.lastError}
          value={
            props.snapshot.session.last_error
              ? `${props.snapshot.session.last_error.code}${props.snapshot.session.last_error.context ? ` · ${props.snapshot.session.last_error.context}` : ""}`
              : copy.diagnostics.noError
          }
        />
        <ReadField
          label={copy.devices.exitState}
          value={
            props.exitView
              ? `${props.exitView.session.state}${props.exitView.session.role ? ` · ${props.exitView.session.role}` : ""}`
              : "—"
          }
        />
        <ReadField label="Exit data plane" value={props.exitView?.data_plane_state ?? "—"} mono />
        {props.exitView?.session.detail && (
          <ReadField label="Exit detail" value={props.exitView.session.detail} mono />
        )}
        <ReadField
          label={copy.diagnostics.helper}
          value={props.snapshot.helper.available ? copy.settings.helperInstalled : copy.settings.helperMissing}
        />
        <ReadField
          label={copy.diagnostics.controller}
          value={props.snapshot.controller?.url ?? "—"}
          mono
        />
      </div>
      <p className="hint">{copy.settings.diagnosticsBody}</p>
    </Modal>
  );
}
