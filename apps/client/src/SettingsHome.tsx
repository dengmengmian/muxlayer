import { useEffect, useState } from "react";
import { api } from "./api";
import type { Dict, Lang } from "./copy";
import type { DesktopCopy } from "./desktopCopy";
import { formatTime } from "./format";
import type {
  BuildIdentity,
  DesktopSnapshot,
  InboundRemotePolicy,
  RemoteExitView,
} from "./types";
import { ReadField, Toggle } from "./ui";
import {
  ControllerForm,
  ControlPlaneProxyCard,
  NetworksPage,
  PublishPage,
  RemotePage,
} from "./pages";
import { ExitPage } from "./ExitPage";
import { NetworkPage } from "./NetworkPage";

type Advanced =
  | null
  | "networks"
  | "permissions"
  | "exit"
  | "publish"
  | "controller"
  | "diagnostics";

export function SettingsHome(props: {
  snapshot: DesktopSnapshot;
  ui: DesktopCopy;
  copy: Dict;
  lang: Lang;
  onLang: (lang: Lang) => void;
  notify: (message: string, tone?: "ok" | "warn" | "danger") => void;
  describeError: (error: unknown) => string;
  onChanged: () => void;
  onOpenShare: () => void;
  onShowWizard: () => void;
  initialAdvanced?: Advanced;
}) {
  const { snapshot, ui } = props;
  const [advanced, setAdvanced] = useState<Advanced>(props.initialAdvanced ?? null);
  useEffect(() => {
    if (props.initialAdvanced) setAdvanced(props.initialAdvanced);
  }, [props.initialAdvanced]);
  const [name, setName] = useState(snapshot.device_name);
  const [nameBusy, setNameBusy] = useState(false);
  const [policyBusy, setPolicyBusy] = useState(false);
  const [exitView, setExitView] = useState<RemoteExitView | null>(null);
  const [exitBusy, setExitBusy] = useState(false);
  const [exitError, setExitError] = useState<string | null>(null);
  const [fullTunnel, setFullTunnel] = useState(true);

  useEffect(() => {
    setName(snapshot.device_name);
  }, [snapshot.device_name]);

  const network =
    snapshot.networks.find((item) => item.network_id === snapshot.personal_network_id) ??
    snapshot.networks[0] ??
    null;
  const networkId = network?.network_id ?? null;

  useEffect(() => {
    if (!networkId) {
      setExitView(null);
      return;
    }
    let active = true;
    const load = () => {
      api
        .exitNodeView(networkId)
        .then((view) => {
          if (!active) return;
          setExitView(view);
          setFullTunnel(view.provider_full_tunnel);
          setExitError(null);
        })
        .catch((error) => {
          if (active) setExitError(props.describeError(error));
        });
    };
    load();
    const timer = window.setInterval(load, 10_000);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [networkId, props.describeError]);

  const updatePolicy = (next: InboundRemotePolicy) => {
    setPolicyBusy(true);
    void api
      .setInboundRemote(next)
      .then(() => props.onChanged())
      .catch((error) => props.notify(props.describeError(error), "danger"))
      .finally(() => setPolicyBusy(false));
  };

  const saveName = () => {
    setNameBusy(true);
    void api
      .setDeviceName(name.trim())
      .then(() => {
        props.notify(ui.settings.saved, "ok");
        props.onChanged();
      })
      .catch((error) => props.notify(props.describeError(error), "danger"))
      .finally(() => setNameBusy(false));
  };

  const setExitSharing = async (enabled: boolean) => {
    if (!networkId) return;
    setExitBusy(true);
    setExitError(null);
    try {
      let next = await api.exitProviderSet(networkId, enabled);
      if (enabled) {
        next = await api.exitProviderModeSet(networkId, fullTunnel);
      }
      setExitView(next);
      props.onChanged();
    } catch (error) {
      setExitError(props.describeError(error));
    } finally {
      setExitBusy(false);
    }
  };

  if (advanced) {
    return (
      <div className="settings-page">
        <button type="button" className="button ghost small" onClick={() => setAdvanced(null)}>
          ← {ui.common.back}
        </button>
        <h1 className="settings-title">
          {advanced === "networks"
            ? ui.settings.manualNetworks
            : advanced === "permissions"
              ? ui.settings.finePermissions
              : advanced === "exit"
                ? ui.settings.exitAdvanced
                : advanced === "publish"
                  ? ui.settings.publish
                  : advanced === "controller"
                    ? ui.settings.controller
                    : ui.settings.diagnostics}
        </h1>
        {advanced === "networks" && (
          <NetworksPage
            snapshot={snapshot}
            copy={props.copy}
            notify={props.notify}
            onChanged={props.onChanged}
          />
        )}
        {advanced === "permissions" && (
          <RemotePage
            snapshot={snapshot}
            copy={props.copy}
            notify={props.notify}
            onChanged={props.onChanged}
          />
        )}
        {advanced === "exit" && (
          <ExitPage
            snapshot={snapshot}
            copy={props.copy}
            notify={props.notify}
            onChanged={props.onChanged}
          />
        )}
        {advanced === "publish" && <PublishPage copy={props.copy} />}
        {advanced === "controller" && (
          <div className="stack">
            <ControllerForm
              snapshot={snapshot}
              copy={props.copy}
              notify={props.notify}
              onChanged={props.onChanged}
            />
            <ControlPlaneProxyCard
              snapshot={snapshot}
              copy={props.copy}
              notify={props.notify}
              onChanged={props.onChanged}
            />
          </div>
        )}
        {advanced === "diagnostics" && (
          <DiagnosticsSection
            snapshot={snapshot}
            ui={ui}
            copy={props.copy}
            notify={props.notify}
            onLang={props.onLang}
            lang={props.lang}
            onShowWizard={props.onShowWizard}
          />
        )}
      </div>
    );
  }

  return (
    <div className="settings-page">
      <h1 className="settings-title">{ui.settings.title}</h1>

      <section className="settings-section">
        <h2>{ui.settings.deviceName}</h2>
        <div className="inline-form">
          <input
            value={name}
            onChange={(event) => setName(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && name.trim()) saveName();
            }}
          />
          <button
            type="button"
            className="button primary"
            disabled={nameBusy || !name.trim() || name.trim() === snapshot.device_name}
            onClick={saveName}
          >
            {ui.common.save}
          </button>
        </div>
        <p className="hint">{ui.settings.deviceNameHint}</p>
        <div className="fact-row">
          <ReadField label={ui.devices.deviceId} value={snapshot.identity.device_id} mono />
          <ReadField label={ui.settings.helper} value={snapshot.helper.available ? ui.settings.helperInstalled : ui.settings.helperMissing} />
        </div>
      </section>

      <section className="settings-section">
        <div className="settings-section-head">
          <div>
            <h2>{ui.settings.sharing}</h2>
            <p>{ui.settings.sharingBody}</p>
          </div>
          <button type="button" className="button secondary small" onClick={props.onOpenShare}>
            {ui.settings.shareThisMac}
          </button>
        </div>
        <div className="toggle-list">
          <Toggle
            checked={snapshot.inbound_remote.allow_trusted}
            disabled={policyBusy}
            onChange={(value) => updatePolicy({ ...snapshot.inbound_remote, allow_trusted: value })}
            label={ui.settings.allowTrusted}
          />
          <Toggle
            checked={snapshot.inbound_remote.terminal}
            disabled={policyBusy || !snapshot.inbound_remote.allow_trusted}
            onChange={(value) => updatePolicy({ ...snapshot.inbound_remote, terminal: value })}
            label={ui.settings.terminal}
          />
          <Toggle
            checked={snapshot.inbound_remote.files}
            disabled={policyBusy || !snapshot.inbound_remote.allow_trusted}
            onChange={(value) => updatePolicy({ ...snapshot.inbound_remote, files: value })}
            label={ui.settings.files}
          />
          <Toggle
            checked={snapshot.inbound_remote.desktop}
            disabled={policyBusy || !snapshot.inbound_remote.allow_trusted}
            onChange={(value) => updatePolicy({ ...snapshot.inbound_remote, desktop: value })}
            label={ui.settings.desktop}
          />
        </div>
      </section>

      <section className="settings-section">
        <h2>{ui.settings.exitSharing}</h2>
        <p className="hint">{ui.settings.exitSharingBody}</p>
        {exitView && !exitView.data_plane_supported && (
          <div className="notice warn">{ui.settings.exitUnsupported}</div>
        )}
        <Toggle
          checked={exitView?.provider_enabled ?? false}
          disabled={exitBusy || !networkId || !exitView || !exitView.data_plane_supported}
          onChange={(value) => void setExitSharing(value)}
          label={ui.settings.exitSharingToggle}
        />
        {exitView?.provider_enabled && (
          <>
            <Toggle
              checked={fullTunnel}
              disabled={exitBusy}
              onChange={(value) => {
                setFullTunnel(value);
                if (networkId) {
                  void api
                    .exitProviderModeSet(networkId, value)
                    .then((next) => {
                      setExitView(next);
                      props.onChanged();
                    })
                    .catch((error) => setExitError(props.describeError(error)));
                }
              }}
              label={ui.settings.exitFullTunnel}
              hint={ui.settings.exitFullTunnelHint}
            />
            <div className="fact-row">
              <ReadField label="Helper" value={exitView.data_plane_state} mono />
              <ReadField
                label={ui.settings.exitSharing}
                value={exitView.nodes.some((node) => node.provider_device_id === exitView.local_device_id) ? "advertised" : "publishing"}
              />
            </div>
          </>
        )}
        {exitError && <div className="error-box">{exitError}</div>}
      </section>

      <section className="settings-section advanced-card">
        <h2>{ui.settings.advanced}</h2>
        <p className="hint">{ui.settings.advancedHint}</p>
        <div className="advanced-grid">
          <button type="button" className="advanced-button" onClick={() => setAdvanced("networks")}>
            {ui.settings.manualNetworks}
          </button>
          <button type="button" className="advanced-button" onClick={() => setAdvanced("permissions")}>
            {ui.settings.finePermissions}
          </button>
          <button type="button" className="advanced-button" onClick={() => setAdvanced("exit")}>
            {ui.settings.exitAdvanced}
          </button>
          <button type="button" className="advanced-button" onClick={() => setAdvanced("publish")}>
            {ui.settings.publish}
          </button>
          <button type="button" className="advanced-button" onClick={() => setAdvanced("controller")}>
            {ui.settings.controller}
          </button>
          <button type="button" className="advanced-button" onClick={() => setAdvanced("diagnostics")}>
            {ui.settings.diagnostics}
          </button>
        </div>
      </section>
    </div>
  );
}

function DiagnosticsSection(props: {
  snapshot: DesktopSnapshot;
  ui: DesktopCopy;
  copy: Dict;
  notify: (message: string, tone?: "ok" | "warn" | "danger") => void;
  lang: Lang;
  onLang: (lang: Lang) => void;
  onShowWizard: () => void;
}) {
  const { snapshot, ui } = props;
  const [build, setBuild] = useState<BuildIdentity | null>(null);
  const [showNetwork, setShowNetwork] = useState(false);
  useEffect(() => {
    let active = true;
    void api
      .buildIdentity()
      .then((identity) => {
        if (active) setBuild(identity);
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, []);
  return (
    <div className="stack">
      <div className="fact-row">
        <ReadField label={ui.settings.helper} value={snapshot.helper.available ? ui.settings.helperInstalled : ui.settings.helperMissing} />
        <ReadField label="Controller" value={snapshot.controller?.url ?? "—"} mono />
        <ReadField label={ui.settings.stateDir} value={snapshot.state_dir} mono />
        <ReadField label={ui.settings.configPath} value={snapshot.config_path} mono />
        <ReadField label={ui.settings.build} value={build ? `${build.product_version} · ${build.git_short} · ${build.source_state}` : ui.common.loading} />
        <ReadField label={ui.settings.discovery} value={snapshot.discovery.available ? ui.common.yes : ui.common.no} />
        <ReadField label="Refreshed" value={formatTime(snapshot.refreshed_at_ms)} />
      </div>
      <div className="inline-actions">
        <button type="button" className="button secondary" onClick={() => setShowNetwork((value) => !value)}>
          {showNetwork ? ui.common.close : ui.settings.diagnostics}
        </button>
        <button type="button" className="button ghost" onClick={() => props.onLang(props.lang === "zh" ? "en" : "zh")}>
          {ui.settings.language}: {props.lang === "zh" ? "中文" : "English"}
        </button>
        <button type="button" className="button ghost" onClick={props.onShowWizard}>
          {ui.settings.onboarding}
        </button>
      </div>
      <p className="hint">{ui.settings.diagnosticsBody}</p>
      {showNetwork && <NetworkPage copy={props.copy} notify={props.notify} />}
    </div>
  );
}
