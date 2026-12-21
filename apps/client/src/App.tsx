import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, isSshError } from "./api";
import { t, type Lang } from "./copy";
import { desktopCopy, formatCopy, type DesktopCopy } from "./desktopCopy";
import { DeviceHome, groupDevices } from "./DeviceHome";
import { NetworkHome } from "./NetworkHome";
import { AddDeviceDialog, JoinPersonalProgress, Welcome } from "./Pairing";
import { SettingsHome } from "./SettingsHome";
import { VoicePage } from "./VoicePage";
import { errorText } from "./format";
import type {
  DesktopSnapshot,
  DeviceView,
  HostKeyPrompt,
  JoinProgress,
  RemoteExitView,
  RemoteService,
} from "./types";
import { Field, Icon, Modal, ReadField } from "./ui";

type Page = "devices" | "network" | "voice" | "settings";
type AddDeviceTab = "personal" | "connect" | "share";

interface Toast {
  id: number;
  message: string;
  tone: "ok" | "warn" | "danger";
}

type OpenIntent = "terminal" | "files";

interface TerminalSetup {
  device: DeviceView;
  intent: OpenIntent;
  username: string;
  password: string;
  installAlias: boolean;
  consent: boolean;
  hostKey?: HostKeyPrompt;
  error?: string;
  busy: boolean;
  changeConfirmed: boolean;
}

interface ConfirmRequest {
  title: string;
  body: string;
  action: () => void;
}

interface JoinState {
  code: string;
  requestId: string;
  ownerName: string;
  status: string;
  error: string | null;
}

interface PermissionGuide {
  device: DeviceView;
  kind: "desktop";
}

function storedLanguage(): Lang {
  return localStorage.getItem("meshvia.lang") === "en" ? "en" : "zh";
}

function newSessionId(): string {
  return `t${crypto.randomUUID().replace(/-/g, "")}`;
}

function moveFocus(event: { key: string; currentTarget: HTMLElement; preventDefault: () => void }) {
  if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
  const items = [...event.currentTarget.querySelectorAll<HTMLButtonElement>("button")];
  const index = items.indexOf(document.activeElement as HTMLButtonElement);
  if (index < 0) return;
  event.preventDefault();
  const delta = event.key === "ArrowDown" ? 1 : -1;
  items[(index + delta + items.length) % items.length]?.focus();
}

export function App() {
  const [lang, setLang] = useState<Lang>(storedLanguage);
  const copy = useMemo(() => t(lang), [lang]);
  const ui = useMemo(() => desktopCopy(lang), [lang]);
  const [page, setPage] = useState<Page>("devices");
  const [voiceActive, setVoiceActive] = useState(false);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [snapshot, setSnapshot] = useState<DesktopSnapshot | null>(null);
  const [snapshotError, setSnapshotError] = useState<unknown>(null);
  const [bootstrapError, setBootstrapError] = useState<string | null>(null);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [addDevice, setAddDevice] = useState<AddDeviceTab | null>(null);
  const [terminalSetup, setTerminalSetup] = useState<TerminalSetup | null>(null);
  const [terminalSettings, setTerminalSettings] = useState<DeviceView | null>(null);
  const [grantDevice, setGrantDevice] = useState<DeviceView | null>(null);
  const [confirm, setConfirm] = useState<ConfirmRequest | null>(null);
  const [joining, setJoining] = useState<JoinState | null>(null);
  const [permissionGuide, setPermissionGuide] = useState<PermissionGuide | null>(null);
  const [settingsAdvanced, setSettingsAdvanced] = useState<"diagnostics" | null>(null);
  const [exitView, setExitView] = useState<RemoteExitView | null>(null);
  const [exitBusy, setExitBusy] = useState(false);
  const [exitError, setExitError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const toastId = useRef(0);
  const toastTimers = useRef(new Map<number, number>());
  const busyCount = useRef(0);
  const bootstrapped = useRef(false);
  const joinRun = useRef(0);
  const joinActive = useRef(false);

  const describeError = useCallback((error: unknown) => errorText(error, copy), [copy]);

  const dismissToast = useCallback((id: number) => {
    const timer = toastTimers.current.get(id);
    if (timer !== undefined) window.clearTimeout(timer);
    toastTimers.current.delete(id);
    setToasts((current) => current.filter((toast) => toast.id !== id));
  }, []);

  const notify = useCallback(
    (message: string, tone: "ok" | "warn" | "danger" = "ok") => {
      toastId.current += 1;
      const id = toastId.current;
      setToasts((current) => [...current, { id, message, tone }]);
      const timer = window.setTimeout(() => dismissToast(id), 6000);
      toastTimers.current.set(id, timer);
    },
    [dismissToast],
  );

  const beginBusy = () => {
    busyCount.current += 1;
    setBusy(true);
  };
  const endBusy = () => {
    busyCount.current = Math.max(0, busyCount.current - 1);
    setBusy(busyCount.current > 0);
  };

  const refresh = useCallback(async (manual = false) => {
    if (manual) setRefreshing(true);
    try {
      const next = await api.snapshot();
      setSnapshot(next);
      setSnapshotError(null);
    } catch (error) {
      setSnapshotError(error);
    } finally {
      if (manual) setRefreshing(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 1500);
    return () => window.clearInterval(timer);
  }, [refresh]);

  useEffect(() => {
    if (bootstrapped.current) return;
    bootstrapped.current = true;
    void api
      .ensureDefaultController()
      .then(() => refresh())
      .catch((error) => setBootstrapError(describeError(error)));
  }, [describeError, refresh]);

  useEffect(() => {
    document.documentElement.lang = lang;
    localStorage.setItem("meshvia.lang", lang);
  }, [lang]);

  const groups = useMemo(() => (snapshot ? groupDevices(snapshot) : []), [snapshot]);
  const selectedGroup =
    groups.find((group) => group.device.device_id === selectedId) ??
    groups.find((group) => !group.device.is_local) ??
    groups[0] ??
    null;
  const selectedPeer = selectedGroup && !selectedGroup.device.is_local ? selectedGroup.device : null;

  useEffect(() => {
    if (!selectedPeer) {
      setExitView(null);
      setExitError(null);
      return;
    }
    let active = true;
    setExitView(null);
    setExitError(null);
    const load = () => {
      void api
        .exitNodeView(selectedPeer.network_id)
        .then((view) => {
          if (active) {
            setExitView(view);
            setExitError(null);
          }
        })
        .catch((error) => {
          if (active) setExitError(error);
        });
    };
    load();
    const timer = window.setInterval(load, 5000);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [selectedPeer?.network_id, selectedPeer?.device_id]);

  const run = async (action: () => Promise<unknown>, success?: string) => {
    beginBusy();
    try {
      await action();
      await refresh();
      if (success) notify(success, "ok");
    } catch (error) {
      notify(describeError(error), "danger");
    } finally {
      endBusy();
    }
  };

  const startPersonalGroup = async (allowExit: boolean) => {
    beginBusy();
    setBootstrapError(null);
    try {
      await api.ensureDefaultController();
      await api.createPersonalGroup(allowExit);
      await refresh();
      notify(ui.welcome.approved, "ok");
    } catch (error) {
      setBootstrapError(describeError(error));
    } finally {
      endBusy();
    }
  };

  const joinPersonal = (code: string) => {
    if (joinActive.current) return;
    joinActive.current = true;
    const runId = ++joinRun.current;
    setJoining({ code, requestId: "", ownerName: "", status: "requesting", error: null });
    void (async () => {
      try {
        await api.ensureDefaultController();
        const request = await api.shareRequest(code);
        if (runId !== joinRun.current) return;
        setJoining({
          code,
          requestId: request.request_id,
          ownerName: request.owner_name,
          status: request.status,
          error: null,
        });
        if (request.status === "approved") {
          await refresh();
          notify(ui.welcome.approved, "ok");
          setJoining(null);
          joinActive.current = false;
          return;
        }
        const deadline = Date.now() + 90_000;
        while (Date.now() < deadline && runId === joinRun.current) {
          const next = await api.shareStatus(request.request_id);
          if (runId !== joinRun.current) return;
          setJoining({
            code,
            requestId: next.request_id,
            ownerName: next.owner_name,
            status: next.status,
            error: null,
          });
          if (next.status === "approved") {
            await refresh();
            notify(
              next.purpose === "personal" ? ui.welcome.approved : ui.pairing.approved,
              "ok",
            );
            window.setTimeout(() => {
              if (runId === joinRun.current) setJoining(null);
            }, 900);
            joinActive.current = false;
            return;
          }
          if (next.status === "rejected") {
            setJoining({
              code,
              requestId: next.request_id,
              ownerName: next.owner_name,
              status: next.status,
              error: next.reason ?? ui.pairing.rejected,
            });
            joinActive.current = false;
            return;
          }
          await new Promise((resolve) => window.setTimeout(resolve, 1500));
        }
        if (runId === joinRun.current) {
          setJoining((current) =>
            current ? { ...current, error: ui.welcome.noResponse } : current,
          );
        }
      } catch (error) {
        if (runId === joinRun.current) {
          setJoining((current) =>
            current ? { ...current, error: describeError(error) } : current,
          );
        }
      } finally {
        if (runId === joinRun.current) joinActive.current = false;
      }
    })();
  };

  const waitForDeviceConnection = async (initial: DeviceView): Promise<DeviceView> => {
    if (initial.connected || initial.is_local) return initial;
    await api.connect(initial.network_id, initial.device_id);
    const deadline = Date.now() + 25_000;
    while (Date.now() < deadline) {
      await new Promise((resolve) => window.setTimeout(resolve, 700));
      const next = await api.snapshot();
      setSnapshot(next);
      const current = next.devices.find((item) => item.device_id === initial.device_id);
      if (current?.connected) return current;
      if (next.session.state === "failed" || next.session.state === "idle") break;
    }
    throw new Error(copy.errors.connectTimeout);
  };

  const openSetup = (device: DeviceView, intent: OpenIntent) => {
    setTerminalSetup({
      device,
      intent,
      username: device.ssh.username ?? "",
      password: "",
      installAlias: device.ssh.alias_include || !device.ssh.configured,
      consent: false,
      busy: false,
      changeConfirmed: false,
    });
  };

  const ensureReady = async (device: DeviceView, intent: OpenIntent): Promise<DeviceView | null> => {
    if (!device.trusted) {
      notify(ui.devices.untrustedNext, "warn");
      return null;
    }
    beginBusy();
    try {
      const connected = await waitForDeviceConnection(device);
      if (connected.ssh.state !== "ready") {
        openSetup(connected, intent);
        return null;
      }
      return connected;
    } catch (error) {
      notify(describeError(error), "danger");
      return null;
    } finally {
      endBusy();
    }
  };

  const openTerminal = async (device: DeviceView) => {
    try {
      const ready = await ensureReady(device, "terminal");
      if (!ready) return;
      setBusy(true);
      await api.openTerminalWindow(ready.device_id, ready.display_name, newSessionId());
    } catch (error) {
      notify(describeError(error), "danger");
    } finally {
      setBusy(false);
    }
  };

  const openFiles = async (device: DeviceView) => {
    try {
      const ready = await ensureReady(device, "files");
      if (!ready) return;
      setBusy(true);
      await api.openFilesWindow(ready.device_id, ready.display_name);
    } catch (error) {
      notify(describeError(error), "danger");
    } finally {
      setBusy(false);
    }
  };

  const openDesktop = async (device: DeviceView) => {
    if (!device.trusted) {
      notify(ui.devices.untrustedNext, "warn");
      return;
    }
    beginBusy();
    try {
      // Remote desktop is a system Screen Sharing session over the mesh. It
      // must not require the terminal's SSH profile: a first-time user can
      // open the screen without setting up a shell.
      const connected = await waitForDeviceConnection(device);
      const url = await api.openScreenSharing(connected.device_id);
      notify(`${ui.devices.remoteDesktop}: ${url}`, "ok");
    } catch (error) {
      if (isSshError(error) && error.kind === "remote_service_unavailable") {
        setPermissionGuide({ device, kind: "desktop" });
      } else {
        notify(describeError(error), "danger");
      }
    } finally {
      endBusy();
    }
  };

  const openPersistentSession = async (device: DeviceView, sessionId: string) => {
    const ready = await ensureReady(device, "terminal");
    if (!ready) return;
    try {
      await api.openTerminalWindow(ready.device_id, ready.display_name, sessionId);
    } catch (error) {
      notify(describeError(error), "danger");
    }
  };

  const endPersistentSession = async (device: DeviceView, sessionId: string) => {
    try {
      await api.endRemoteSessionById(device.device_id, sessionId);
      notify(ui.devices.sessionEnd, "ok");
    } catch (error) {
      notify(describeError(error), "danger");
    }
  };

  const submitTerminalSetup = async (request: TerminalSetup) => {
    setTerminalSetup({ ...request, busy: true, error: undefined });
    let device = request.device;
    try {
      await api.sshSetup(
        device.device_id,
        request.username.trim(),
        request.password ? request.password : null,
        request.hostKey?.fingerprint ?? null,
        request.hostKey?.changed ? request.changeConfirmed : false,
        request.installAlias,
      );
      const next = await api.snapshot();
      setSnapshot(next);
      device = next.devices.find((item) => item.device_id === device.device_id) ?? device;
      setTerminalSetup(null);
      if (request.intent === "terminal") {
        await api.openTerminalWindow(device.device_id, device.display_name, newSessionId());
      } else {
        await api.openFilesWindow(device.device_id, device.display_name);
      }
    } catch (error) {
      if (isSshError(error) && error.host_key) {
        setTerminalSetup({
          ...request,
          device,
          hostKey: error.host_key,
          busy: false,
          error: undefined,
          changeConfirmed: false,
        });
        return;
      }
      const friendly =
        isSshError(error) && error.kind === "connection_failed"
          ? formatCopy(ui.devices.permissionSshBody, { name: device.display_name })
          : describeError(error);
      setTerminalSetup({
        ...request,
        device,
        busy: false,
        error: friendly,
      });
    }
  };

  const revokeTerminal = async (device: DeviceView) => {
    try {
      const outcome = await api.sshRevoke(device.device_id);
      await refresh();
      setTerminalSettings(null);
      if (outcome.warning) {
        notify(`${copy.devices.terminalRevokeWarning}: ${outcome.warning}`, "warn");
      } else {
        notify(copy.devices.terminalRevoked, "ok");
      }
    } catch (error) {
      notify(describeError(error), "danger");
    }
  };

  const toggleTerminalAlias = async (device: DeviceView, enabled: boolean) => {
    try {
      await api.setSshAliasEnabled(device.device_id, enabled);
      const next = await api.snapshot();
      setSnapshot(next);
      const refreshed = next.devices.find((item) => item.device_id === device.device_id);
      if (refreshed) setTerminalSettings(refreshed);
    } catch (error) {
      notify(describeError(error), "danger");
    }
  };

  const grantServices = (device: DeviceView, selected: RemoteService[], ttlSeconds: number) => {
    void run(async () => {
      for (const service of selected) {
        await api.grantRemote(device.device_id, service, ttlSeconds);
      }
    }, copy.remote.grant);
  };

  const startExit = async (device: DeviceView, egressId: string) => {
    setExitBusy(true);
    setExitError(null);
    try {
      await waitForDeviceConnection(device);
      const next = await api.exitSessionEnable(device.network_id, egressId);
      setExitView(next);
      if (next.session.state === "active") {
        notify(ui.devices.exitActive.replace("{name}", device.display_name), "ok");
      } else {
        notify(ui.devices.exitSwitching, "warn");
      }
      await refresh();
    } catch (error) {
      setExitError(error);
      notify(describeError(error), "danger");
      try {
        setExitView(await api.exitNodeView(device.network_id));
      } catch {
        // Keep the typed error above; a failed status read must not invent a
        // successful exit state.
      }
    } finally {
      setExitBusy(false);
    }
  };

  const stopExit = async () => {
    if (!selectedPeer) return;
    setExitBusy(true);
    setExitError(null);
    try {
      const next = await api.exitSessionStop(selectedPeer.network_id);
      setExitView(next);
      notify(ui.devices.stopExit, "ok");
      await refresh();
    } catch (error) {
      setExitError(error);
      notify(describeError(error), "danger");
    } finally {
      setExitBusy(false);
    }
  };

  const needsWelcome = Boolean(
    snapshot && snapshot.networks.length === 0 && !snapshot.onboarding_complete,
  );

  if (!snapshot && snapshotError === null) {
    return <div className="boot-screen">{copy.common.loading}</div>;
  }

  if (!snapshot && snapshotError !== null) {
    return (
      <div className="boot-screen">
        <div className="error-box" role="alert">
          <strong>{copy.errors.initFailed}</strong>
          <p>{describeError(snapshotError)}</p>
          <button type="button" className="button secondary" onClick={() => void refresh(true)}>
            {copy.common.retry}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="shell app-shell">
      <aside className="sidebar app-sidebar">
        <div className="brand">
          <span className="brand-mark">M</span>
          <span className="brand-name">{copy.app}</span>
        </div>
        <nav className="app-nav" onKeyDown={moveFocus}>
          <button
            type="button"
            className={page === "devices" ? "nav-button active" : "nav-button"}
            onClick={() => setPage("devices")}
          >
            <span className="nav-icon"><Icon name="peer" size={18} /></span>
            {ui.nav.devices}
          </button>
          <button
            type="button"
            className={page === "network" ? "nav-button active" : "nav-button"}
            onClick={() => setPage("network")}
          >
            <span className="nav-icon"><Icon name="network" size={18} /></span>
            {ui.nav.network}
          </button>
          <button
            type="button"
            className={page === "voice" ? "nav-button active" : "nav-button"}
            onClick={() => setPage("voice")}
          >
            <span className="nav-icon"><Icon name="voice" size={18} /></span>
            {voiceActive ? ui.nav.voiceActive : ui.nav.voice}
          </button>
        </nav>
        <div className="sidebar-spacer" />
        <div className="sidebar-device">
          <span className={`status-dot ${snapshot?.helper.available ? "online" : "offline"}`} />
          <div>
            <strong>{snapshot?.device_name ?? "—"}</strong>
            <small>{snapshot?.helper.available ? ui.settings.helperInstalled : ui.settings.helperMissing}</small>
          </div>
        </div>
        <nav className="app-nav">
          <button
            type="button"
            className={page === "settings" ? "nav-button active" : "nav-button"}
            onClick={() => {
              setSettingsAdvanced(null);
              setPage("settings");
            }}
          >
            <span className="nav-icon"><Icon name="settings" size={18} /></span>
            {ui.nav.settings}
          </button>
        </nav>
      </aside>

      <main className="workspace app-main">
        <header className="app-topbar">
          <div className="app-topbar-actions">
            <button
              type="button"
              className="button secondary small"
              disabled={refreshing}
              onClick={() => void refresh(true)}
            >
              {refreshing ? ui.common.loading : ui.common.refresh}
            </button>
            <span className={`topbar-state ${snapshot?.session.state === "connected" ? "online" : ""}`}>
              <span className={`status-dot ${snapshot?.session.state === "connected" ? "online" : "offline"}`} />
              {copy.states[snapshot?.session.state ?? "idle"]}
            </span>
          </div>
        </header>

        {snapshotError !== null && (
          <div className="error-box" role="alert">
            <strong>{copy.common.error}</strong>
            <p>{describeError(snapshotError)}</p>
          </div>
        )}

        {snapshot && page === "devices" && (
          needsWelcome ? (
            <Welcome
              ui={ui}
              busy={busy}
              error={bootstrapError}
              onStart={(allowExit) => void startPersonalGroup(allowExit)}
              onJoin={joinPersonal}
            />
          ) : (
            <DeviceHome
              snapshot={snapshot}
              selectedId={selectedId}
              copy={ui}
              busy={busy}
              exitView={exitView}
              exitBusy={exitBusy}
              exitError={exitError}
              onSelect={(device) => setSelectedId(device.device_id)}
              onTerminal={(device) => void openTerminal(device)}
              onFiles={(device) => void openFiles(device)}
              onDesktop={(device) => void openDesktop(device)}
              onConnect={(device) =>
                void run(
                  () => api.connect(device.network_id, device.device_id),
                  copy.states.connecting,
                )
              }
              onTrust={(device) => void run(() => api.trustDevice(device.device_id), copy.states.trusted)}
              onDisconnect={() => void run(() => api.disconnect(), copy.states.idle)}
              onTerminalSettings={(device) => setTerminalSettings(device)}
              onRename={(name) => void run(() => api.setDeviceName(name), ui.settings.saved)}
              onOpenSession={openPersistentSession}
              onEndSession={endPersistentSession}
              onGrantAccess={(device) => setGrantDevice(device)}
              onUntrust={(device) =>
                setConfirm({
                  title: copy.devices.untrustConfirm,
                  body: copy.devices.untrustConfirm,
                  action: () => void run(() => api.untrustDevice(device.device_id), copy.common.untrust),
                })
              }
              onRevokeDevice={(device) =>
                setConfirm({
                  title: copy.networks.revokeMember,
                  body: copy.devices.revokeConfirm,
                  action: () =>
                    void run(
                      () => api.revokeDevice(device.network_id, device.device_id),
                      copy.common.revoke,
                    ),
                })
              }
              onRevokeShare={(device) =>
                void run(() => api.shareRevoke(device.device_id), ui.pairing.shareRevoke)
              }
              onAddDevice={() => setAddDevice("personal")}
              onOpenShareSettings={() => setAddDevice("share")}
              onExitStart={(device, egressId) => void startExit(device, egressId)}
              onExitStop={() => void stopExit()}
              onOpenDiagnostics={() => {
                setSettingsAdvanced("diagnostics");
                setPage("settings");
              }}
              onChanged={() => void refresh()}
              notify={notify}
            />
          )
        )}

        {snapshot && page === "network" && (
          <NetworkHome ui={ui} copy={copy} notify={notify} />
        )}

        {snapshot && page === "voice" && (
          <VoicePage
            networks={snapshot.networks}
            lang={lang}
            personalNetworkId={snapshot.personal_network_id}
            onActive={setVoiceActive}
          />
        )}

        {snapshot && page === "settings" && (
          <SettingsHome
            snapshot={snapshot}
            ui={ui}
            copy={copy}
            lang={lang}
            onLang={setLang}
            notify={notify}
            describeError={describeError}
            onChanged={() => void refresh()}
            onOpenShare={() => setAddDevice("share")}
            onShowWizard={() => setAddDevice("personal")}
            initialAdvanced={settingsAdvanced}
          />
        )}
      </main>

      {snapshot && addDevice && (
        <AddDeviceDialog
          snapshot={snapshot}
          ui={ui}
          notify={notify}
          describeError={describeError}
          initialTab={addDevice}
          onClose={() => setAddDevice(null)}
          onChanged={() => void refresh()}
        />
      )}

      {joining && (
        <JoinPersonalProgress
          ui={ui}
          progress={{
            network_id: "",
            pending_id: joining.requestId,
            status: joining.status,
            network_name: joining.ownerName || null,
          } satisfies JoinProgress}
          error={joining.error}
          onClose={() => {
            joinRun.current += 1;
            joinActive.current = false;
            setJoining(null);
          }}
          onRetry={() => {
            const code = joining.code;
            joinRun.current += 1;
            joinActive.current = false;
            setJoining(null);
            joinPersonal(code);
          }}
        />
      )}

      {permissionGuide && (
        <PermissionGuideDialog
          guide={permissionGuide}
          ui={ui}
          copy={copy}
          onClose={() => setPermissionGuide(null)}
          onRetry={() => {
            const device = permissionGuide.device;
            setPermissionGuide(null);
            void openDesktop(device);
          }}
        />
      )}

      {terminalSetup && (
        <TerminalSetupDialog
          request={terminalSetup}
          copy={copy}
          ui={ui}
          onChange={setTerminalSetup}
          onCancel={() => setTerminalSetup(null)}
          onSubmit={() => void submitTerminalSetup(terminalSetup)}
        />
      )}

      {terminalSettings && (
        <TerminalSettingsDialog
          device={terminalSettings}
          copy={copy}
          onClose={() => setTerminalSettings(null)}
          onToggleAlias={(enabled) => void toggleTerminalAlias(terminalSettings, enabled)}
          onRevoke={() => void revokeTerminal(terminalSettings)}
        />
      )}

      {grantDevice && (
        <GrantAccessDialog
          device={grantDevice}
          copy={copy}
          onClose={() => setGrantDevice(null)}
          onConfirm={(services, ttl) => {
            grantServices(grantDevice, services, ttl);
            setGrantDevice(null);
          }}
        />
      )}

      {confirm && (
        <Modal
          title={confirm.title}
          closeLabel={copy.common.close}
          onClose={() => setConfirm(null)}
          footer={
            <>
              <button type="button" className="button ghost" data-initial-focus onClick={() => setConfirm(null)}>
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

      <div className="toast-stack" aria-live="polite">
        {toasts.map((toast) => (
          <button
            key={toast.id}
            type="button"
            className={`toast ${toast.tone}`}
            onClick={() => dismissToast(toast.id)}
          >
            {toast.message}
          </button>
        ))}
      </div>
    </div>
  );
}

function PermissionGuideDialog(props: {
  guide: PermissionGuide;
  ui: DesktopCopy;
  copy: ReturnType<typeof t>;
  onClose: () => void;
  onRetry: () => void;
}) {
  const { guide, ui, copy } = props;
  const name = guide.device.display_name;
  return (
    <Modal
      title={ui.devices.permissionDesktopTitle}
      subtitle={name}
      onClose={props.onClose}
      footer={
        <>
          <button type="button" className="button ghost" onClick={props.onClose}>
            {copy.common.close}
          </button>
          <button type="button" className="button primary" onClick={props.onRetry}>
            {ui.devices.permissionRetry}
          </button>
        </>
      }
    >
      <div className="stack">
        <p>{formatCopy(ui.devices.permissionDesktopBody, { name })}</p>
        <ol className="permission-steps">
          <li>{ui.devices.permissionDesktopStep1}</li>
          <li>{ui.devices.permissionDesktopStep2}</li>
        </ol>
        <p className="hint">{ui.welcome.systemNote}</p>
      </div>
    </Modal>
  );
}

function TerminalSetupDialog(props: {
  request: TerminalSetup;
  copy: ReturnType<typeof t>;
  ui: DesktopCopy;
  onChange: (request: TerminalSetup) => void;
  onCancel: () => void;
  onSubmit: () => void;
}) {
  const { request, copy } = props;
  const hostKey = request.hostKey;
  const canSubmit =
    !request.busy &&
    request.username.trim().length > 0 &&
    request.consent &&
    (!hostKey?.changed || request.changeConfirmed);
  return (
    <Modal
      title={request.intent === "files" ? props.ui.devices.filesSetupTitle : copy.devices.terminalSetupTitle}
      subtitle={request.device.display_name}
      onClose={props.onCancel}
      footer={
        <>
          <button type="button" className="button ghost" onClick={props.onCancel}>
            {copy.common.cancel}
          </button>
          <button
            type="button"
            className={hostKey?.changed ? "button danger" : "button primary"}
            disabled={!canSubmit}
            onClick={props.onSubmit}
          >
            {hostKey ? copy.devices.terminalSetupConfirmFingerprint : copy.devices.terminalSetupSubmit}
          </button>
        </>
      }
    >
      <div className="stack">
        {!hostKey && <p>{copy.devices.terminalSetupBody}</p>}
        {hostKey && (
          <>
            <p>
              {hostKey.changed
                ? copy.devices.terminalHostKeyChanged
                : copy.devices.terminalHostKeyNew}
            </p>
            <div className="host-key">
              <span className="mono">{hostKey.fingerprint}</span>
              <span className="muted">{hostKey.algorithm}</span>
            </div>
            {!hostKey.changed && <p className="hint">{copy.devices.terminalHostKeyConfirmHint}</p>}
            {hostKey.changed && (
              <label className="checkbox">
                <input
                  type="checkbox"
                  checked={request.changeConfirmed}
                  onChange={(event) =>
                    props.onChange({ ...request, changeConfirmed: event.target.checked })
                  }
                />
                <span>{copy.devices.terminalHostKeyChangedConfirm}</span>
              </label>
            )}
          </>
        )}
        <Field label={copy.devices.sshUsername}>
          <input
            value={request.username}
            autoFocus={!hostKey}
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            disabled={request.busy}
            onChange={(event) => props.onChange({ ...request, username: event.target.value })}
          />
        </Field>
        <Field label={copy.devices.terminalPassword} hint={copy.devices.terminalPasswordHint}>
          <input
            type="password"
            value={request.password}
            autoComplete="off"
            disabled={request.busy}
            onChange={(event) => props.onChange({ ...request, password: event.target.value })}
          />
        </Field>
        <label className="checkbox">
          <input
            type="checkbox"
            checked={request.installAlias}
            disabled={request.busy}
            onChange={(event) => props.onChange({ ...request, installAlias: event.target.checked })}
          />
          <span>{copy.devices.terminalAlias}</span>
        </label>
        {request.installAlias && (
          <p className="hint">
            {copy.devices.terminalAliasHint}{" "}
            <code>ssh {request.device.ssh.alias ?? "设备名.meshvia"}</code>
          </p>
        )}
        <p className="hint">{copy.devices.terminalConsentKey}</p>
        <label className="checkbox">
          <input
            type="checkbox"
            checked={request.consent}
            disabled={request.busy}
            onChange={(event) => props.onChange({ ...request, consent: event.target.checked })}
          />
          <span>{copy.devices.terminalConsentConfirm}</span>
        </label>
        <p className="hint">{copy.devices.terminalRemoteLoginHint}</p>
        <p className="hint">
          {formatCopy(props.ui.devices.permissionSshBody, { name: request.device.display_name })}
        </p>
        {request.error && <div className="error-box">{request.error}</div>}
      </div>
    </Modal>
  );
}

function TerminalSettingsDialog(props: {
  device: DeviceView;
  copy: ReturnType<typeof t>;
  onClose: () => void;
  onToggleAlias: (enabled: boolean) => void;
  onRevoke: () => void;
}) {
  const { device, copy } = props;
  const [confirmRevoke, setConfirmRevoke] = useState(false);
  return (
    <Modal
      title={copy.devices.terminalAdvanced}
      subtitle={device.display_name}
      onClose={props.onClose}
      footer={
        <button type="button" className="button ghost" onClick={props.onClose}>
          {copy.common.close}
        </button>
      }
    >
      <div className="stack">
        <ReadField label={copy.devices.terminalTargetUser} value={device.ssh.username ?? "—"} />
        <ReadField label={copy.devices.terminalFingerprint} value={device.ssh.host_key_fingerprint ?? "—"} mono />
        <ReadField label={copy.devices.terminalAliasLabel} value={device.ssh.alias ?? "—"} mono />
        <ReadField label={copy.devices.terminalKeyLabel} value={device.ssh.key_present ? "MeshVia · Ed25519" : "—"} />
        <label className="checkbox">
          <input
            type="checkbox"
            checked={device.ssh.alias_include}
            onChange={(event) => props.onToggleAlias(event.target.checked)}
          />
          <span>{copy.devices.terminalAliasToggle}</span>
        </label>
        <p className="hint">
          {device.ssh.alias_installed ? copy.devices.terminalAliasStatusOn : copy.devices.terminalAliasStatusOff}
        </p>
        {device.ssh.alias_error && (
          <div className="error-box">
            {copy.devices.terminalAliasError}: {device.ssh.alias_error}
          </div>
        )}
        {confirmRevoke ? (
          <>
            <p className="hint">{copy.devices.terminalRevokeBody}</p>
            <button type="button" className="button danger" onClick={props.onRevoke}>
              {copy.devices.terminalRevoke}
            </button>
          </>
        ) : (
          <button type="button" className="button danger" onClick={() => setConfirmRevoke(true)}>
            {copy.devices.terminalRevoke}
          </button>
        )}
      </div>
    </Modal>
  );
}

function GrantAccessDialog(props: {
  device: DeviceView;
  copy: ReturnType<typeof t>;
  onClose: () => void;
  onConfirm: (services: RemoteService[], ttlSeconds: number) => void;
}) {
  const { copy, device } = props;
  const [services, setServices] = useState<RemoteService[]>(
    device.services.length ? device.services : ["terminal"],
  );
  const [ttl, setTtl] = useState(30);
  const toggle = (service: RemoteService) => {
    setServices((current) =>
      current.includes(service) ? current.filter((item) => item !== service) : [...current, service],
    );
  };
  return (
    <Modal
      title={copy.devices.grantTitle}
      subtitle={device.display_name}
      onClose={props.onClose}
      footer={
        <>
          <button type="button" className="button ghost" onClick={props.onClose}>
            {copy.common.cancel}
          </button>
          <button
            type="button"
            className="button primary"
            disabled={services.length === 0}
            onClick={() => props.onConfirm(services, ttl * 60)}
          >
            {copy.common.confirm}
          </button>
        </>
      }
    >
      <div className="stack">
        <p className="hint">{copy.devices.grantBody}</p>
        <label className="checkbox">
          <input type="checkbox" checked={services.includes("terminal")} onChange={() => toggle("terminal")} />
          <span>{copy.terminal.title}</span>
        </label>
        <label className="checkbox">
          <input type="checkbox" checked={services.includes("files")} onChange={() => toggle("files")} />
          <span>{copy.files.title}</span>
        </label>
        <label className="checkbox">
          <input type="checkbox" checked={services.includes("desktop")} onChange={() => toggle("desktop")} />
          <span>{copy.devices.remoteDesktop}</span>
        </label>
        <label className="field">
          <span>{copy.devices.session}</span>
          <select value={ttl} onChange={(event) => setTtl(Number(event.target.value))}>
            <option value={30}>30 {copy.common.minutes}</option>
            <option value={60}>60 {copy.common.minutes}</option>
            <option value={240}>240 {copy.common.minutes}</option>
          </select>
        </label>
        <p className="hint">
          终端与文件共用目标 macOS 的 TCP 22 和同一个系统用户；这两个开关不是更细的文件系统隔离。
        </p>
      </div>
    </Modal>
  );
}
