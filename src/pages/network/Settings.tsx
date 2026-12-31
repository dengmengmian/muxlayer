import { Link } from "react-router-dom";
import { useState } from "react";
import { CopyAction } from "@/components/common/CopyAction";
import {
  Button,
  Dialog,
  Field,
  UnsavedGuard,
  useConfirm,
  LoadFailed,
  Loading,
  Notice,
  Switch,
  Tag,
} from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { LocalProxyPort, parsePort, PortConflict } from "./LocalProxyPort";
import { useI18n } from "@/lib/i18n";
import type { NetworkOverview, Profile } from "@/types/network";
import {
  extensionStatus,
  IssueList,
  Panel,
  useLocalize,
  useNetworkChanged,
  notifyNetworkChanged,
  useResource,
  useSubmit,
} from "./shared";

const loadSettings = () =>
  Promise.all([
    networkApi.getConfig(),
    networkApi.getActiveProfile(),
    networkApi.startupWarnings(),
    networkApi.transparentStatus(),
    networkApi.takeoverView(),
  ]).then(([config, profile, startupWarnings, transparent, takeover]) => ({
    config,
    profile,
    startupWarnings,
    transparent,
    takeover,
  }));

interface SettingsForm {
  mixed_port: string;
  system_proxy: boolean;
  auto_connect: boolean;
  local_on_launch: boolean;
  auto_select: boolean;
  fallback_direct: boolean;
  probe_target: string;
  probe_interval: string;
}

function toForm(profile: Profile): SettingsForm {
  return {
    mixed_port: String(profile.inbound.mixed_port),
    system_proxy: profile.inbound.system_proxy,
    auto_connect: profile.inbound.auto_connect,
    local_on_launch: !!profile.inbound.local_on_launch,
    auto_select: profile.runtime.auto_select ?? true,
    fallback_direct: profile.runtime.fallback_direct ?? false,
    probe_target: profile.runtime.probe_target,
    probe_interval: String(profile.runtime.probe_interval_seconds),
  };
}

export function terminalCommand(listen?: string | null) {
  return listen && !listen.endsWith(":0")
    ? [
        `export HTTP_PROXY=http://${listen}`,
        `export HTTPS_PROXY=http://${listen}`,
        `export ALL_PROXY=socks5h://${listen}`,
        `export NO_PROXY=localhost,127.0.0.1,::1`,
        `export http_proxy=http://${listen}`,
        `export https_proxy=http://${listen}`,
        `export all_proxy=socks5h://${listen}`,
        `export no_proxy=localhost,127.0.0.1,::1`,
      ].join("\n")
    : null;
}
export function Settings({
  section,
  overview,
}: {
  section: string;
  overview: NetworkOverview | null;
}) {
  const { t } = useI18n();
  const localize = useLocalize();
  const res = useResource(loadSettings, 0);
  const submit = useSubmit();
  const [ask, confirmation] = useConfirm();
  const [serviceWarnings, warn] = useState<string[]>([]);
  const [draft, setDraft] = useState<SettingsForm | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [newName, setNewName] = useState<string | null>(null);
  const [importText, setImportText] = useState<string | null>(null);
  const [exported, setExported] = useState<{
    json: string;
    note: string;
  } | null>(null);
  const [pendingDelete, setPendingDelete] = useState<Profile | null>(null);
  const [showAllWarnings, setShowAllWarnings] = useState(false);
  const [uninstallOpen, setUninstallOpen] = useState(false);
  const [uninstallAck, setUninstallAck] = useState(false);
  useNetworkChanged(() => void res.refreshSilent());

  if (res.loading && !res.data) return <Loading />;
  if (!res.data)
    return (
      <LoadFailed
        title={t("net.load_failed")}
        message={res.error ?? ""}
        busy={res.busy}
        onRetry={() => void res.refresh()}
      />
    );
  const { config, profile, startupWarnings, transparent } = res.data;
  const extension = extensionStatus(transparent.host);
  const extensionPresent = Boolean(
    transparent.host.embedded &&
    (transparent.host.configured ||
      transparent.host.activation_state === "activated")
  );
  const form = draft ?? toForm(profile);
  const refresh = () => void res.refreshSilent();
  const visibleWarnings = showAllWarnings
    ? profile.import_issues
    : profile.import_issues.slice(0, 4);

  const port = parsePort(form.mixed_port);
  const save = async () => {
    if (port === null) return;
    setFormError(null);
    const interval = Number(form.probe_interval);
    if (!Number.isInteger(interval) || interval < 5 || interval > 86400) {
      setFormError(t("net.validation.probe_interval"));
      return;
    }
    const probe = form.probe_target.trim();
    try {
      const legacy = !probe.includes("://") && /:\d+$/.test(probe);
      const url = new URL(legacy ? "http://" + probe : probe);
      if (
        !["http:", "https:"].includes(url.protocol) ||
        (!legacy && !/^https?:\/\//i.test(probe)) ||
        url.username ||
        url.password ||
        url.port === "0" ||
        probe.includes("#") ||
        /[\s\\]/.test(probe) ||
        probe.length > 512
      ) {
        setFormError(t("net.validation.probe_target"));
        return;
      }
    } catch {
      setFormError(t("net.validation.probe_target"));
      return;
    }
    const next: Profile = {
      ...profile,
      inbound: {
        ...profile.inbound,
        mixed_port: port,
        system_proxy: form.system_proxy,
        auto_connect: form.auto_connect,
        local_on_launch: form.local_on_launch,
      },
      runtime: {
        ...profile.runtime,
        auto_select: form.auto_select,
        fallback_direct: form.fallback_direct,
        probe_target: probe,
        probe_interval_seconds: interval,
      },
    };
    const ok = await submit.run(
      () => networkApi.saveProfile(next),
      t("net.save")
    );
    if (ok) {
      setDraft(null);
      notifyNetworkChanged();
    }
  };

  const setActive = (id: string) =>
    void submit
      .run(() => networkApi.setActiveProfile(id), t("net.active"))
      .then(() => {
        setDraft(null);
        refresh();
      });

  const createProfile = async () => {
    if (!newName?.trim()) return;
    const ok = await submit.run(
      () => networkApi.createProfile(newName.trim()),
      t("net.save")
    );
    if (ok) {
      setNewName(null);
      refresh();
    }
  };

  const importConfig = async () => {
    if (!importText?.trim()) return;
    const ok = await submit.run(
      () => networkApi.importConfig(importText),
      t("net.save")
    );
    if (ok) {
      setImportText(null);
      refresh();
    }
  };

  const deleteProfile = async () => {
    if (!pendingDelete) return;
    const ok = await submit.run(
      () => networkApi.deleteProfile(pendingDelete.id),
      t("net.delete")
    );
    if (ok) {
      setPendingDelete(null);
      setDraft(null);
      refresh();
    }
  };

  const uninstallExtension = async () => {
    const ok = await submit.run(
      () => networkApi.transparentUninstall(true),
      t("net.transparent.uninstalled")
    );
    if (ok) {
      setUninstallOpen(false);
      setUninstallAck(false);
      refresh();
    }
  };

  const exportConfig = async () => {
    try {
      const view = await networkApi.exportConfig();
      setExported({ json: view.json, note: view.secret_note });
    } catch (reason) {
      void submit.run(() => Promise.reject(reason));
    }
  };

  const listen =
    overview?.gateway.state === "running" ? overview.gateway.listen : null;
  const terminalEnv = terminalCommand(listen);
  const running = overview?.gateway.state === "running";
  const toggle = async () => {
    await submit.run(async () => {
      const result = await networkApi.setConnected(!running, false);
      warn(result.warnings);
      notifyNetworkChanged();
    });
  };
  return (
    <div className="flex flex-col gap-4">
      <UnsavedGuard dirty={draft !== null} />
      {res.error && <Notice tone="warn">{res.error}</Notice>}
      {overview && overview.blocking_issues.length > 0 && (
        <Panel title={t("net.blocking_issues")}>
          <IssueList issues={overview.blocking_issues} />
        </Panel>
      )}
      {profile.import_issues.length > 0 && (
        <Panel title={t("net.warnings")}>
          <div
            role="group"
            aria-label={t("net.warnings")}
            tabIndex={showAllWarnings ? 0 : undefined}
            className="max-h-60 overflow-y-auto"
          >
            <IssueList issues={visibleWarnings} />
          </div>
          {profile.import_issues.length > 4 && (
            <Button
              kind="ghost"
              aria-expanded={showAllWarnings}
              onClick={() => setShowAllWarnings((shown) => !shown)}
            >
              {showAllWarnings
                ? t("net.issues.hide_all")
                : t("net.issues.show_all", {
                    n: profile.import_issues.length,
                  })}
            </Button>
          )}
        </Panel>
      )}
      {section === "settings" && (
        <Panel
          title={t("net.settings.profile")}
          hint={`${t("net.overview.profile")}: ${profile.name} · ${t("net.overview.revision", { n: profile.revision })}`}
          actions={
            <>
              <Button onClick={() => setNewName("")}>
                {t("net.settings.new_profile")}
              </Button>
              <Button kind="ghost" onClick={() => setImportText("")}>
                {t("net.settings.import_profile")}
              </Button>
              <Button kind="ghost" onClick={() => void exportConfig()}>
                {t("net.settings.export_profile")}
              </Button>
            </>
          }
        >
          <div className="flex flex-col gap-1.5">
            {config.profiles.map((item) => {
              const active = item.id === config.active_profile;
              return (
                <div
                  key={item.id}
                  className="flex flex-wrap items-center gap-2 rounded-lg border border-border px-3 py-2 text-[13px]"
                >
                  <span className="font-medium">{item.name}</span>
                  {active && <Tag tone="live">{t("net.active")}</Tag>}
                  <span className="min-w-0 flex-1 truncate font-mono text-xs text-text-muted">
                    {item.id}
                  </span>
                  <span className="text-xs text-text-secondary">
                    {t("net.settings.profile_counts", {
                      nodes: item.nodes.length,
                      groups: item.groups.length,
                      rules: item.rules.length,
                    })}
                  </span>
                  {!active && (
                    <Button
                      kind="ghost"
                      busy={submit.busy}
                      onClick={() => setActive(item.id)}
                    >
                      {t("net.settings.active_profile")}
                    </Button>
                  )}
                  {config.profiles.length > 1 && (
                    <Button
                      kind="ghost"
                      disabled={active}
                      onClick={() => setPendingDelete(item)}
                    >
                      {t("net.delete")}
                    </Button>
                  )}
                </div>
              );
            })}
          </div>
        </Panel>
      )}

      {section === "startup" && (
        <Panel
          title={t("net.tab.startup")}
          actions={
            <>
              {draft && (
                <Button kind="ghost" onClick={() => setDraft(null)}>
                  {t("net.cancel")}
                </Button>
              )}
              <Button
                kind="primary"
                busy={submit.busy}
                disabled={!draft || port === null}
                onClick={() => void save()}
              >
                {t("net.settings.save_basic")}
              </Button>
            </>
          }
        >
          <div className="flex flex-col gap-2">
            <h3 className="font-semibold">{t("net.recovery.title")}</h3>
            <label className="flex items-center justify-between gap-2 py-2">
              {t("net.settings.auto_connect")}
              <Switch
                label={t("net.settings.auto_connect")}
                checked={form.auto_connect || form.local_on_launch}
                onChange={(checked) =>
                  setDraft({
                    ...form,
                    auto_connect: checked,
                    local_on_launch: false,
                  })
                }
              />
            </label>
            <label className="flex items-center justify-between gap-2 py-2">
              {t("net.recovery.select")}
              <Switch
                label={t("net.recovery.select")}
                checked={form.auto_select}
                onChange={(auto_select) => setDraft({ ...form, auto_select })}
              />
            </label>
            <label className="flex items-center justify-between gap-2 py-2">
              {t("net.recovery.policy")}
              <select
                aria-label={t("net.recovery.policy")}
                className="form-input max-w-[156px] text-right"
                value={form.fallback_direct ? "direct" : "block"}
                onChange={(e) =>
                  setDraft({
                    ...form,
                    fallback_direct: e.target.value === "direct",
                  })
                }
              >
                <option value="direct">{t("net.recovery.direct")}</option>
                <option value="block">{t("net.recovery.block")}</option>
              </select>
            </label>
            <p className="text-xs leading-5 text-text-secondary">
              {t(
                form.fallback_direct
                  ? "net.recovery.warn"
                  : "net.recovery.strict"
              )}
            </p>
            {res.data?.takeover && (
              <div className="flex flex-col gap-1 rounded-lg bg-card-secondary p-3 text-xs leading-5 text-text-secondary">
                <span>
                  {t("net.home.savedMethod")}{" "}
                  {t(`net.takeover.mode.${res.data.takeover.configured_mode}`)}
                  {" · "}
                  {t("net.home.inUse")}{" "}
                  {t(
                    res.data.takeover.active_mode === "none"
                      ? "net.disabled"
                      : `net.takeover.mode.${res.data.takeover.active_mode}`
                  )}
                </span>
                <span>
                  {t(
                    form.auto_connect &&
                      res.data.takeover.configured_mode === "local_proxy"
                      ? "net.home.localOnlyHint"
                      : form.auto_connect
                        ? "net.takeover.auto_connect_on"
                        : form.local_on_launch
                          ? "net.home.localOnlyHint"
                          : "net.takeover.auto_connect_off"
                  )}
                </span>
                <Link to="/network/takeover" className="link">
                  {t("net.tab.takeover")} →
                </Link>
              </div>
            )}
          </div>
          <h3 className="border-t border-border pt-4 font-semibold">
            {t("net.home.listener")}
          </h3>
          <LocalProxyPort
            value={form.mixed_port}
            onChange={(mixed_port) => setDraft({ ...form, mixed_port })}
          />
          <PortConflict
            port={profile.inbound.mixed_port}
            address={
              res.data.takeover.proxy_service.running && !res.error
                ? res.data.takeover.proxy_service.listen
                : null
            }
          />
          <Field label={t("net.settings.probe")}>
            {({ id }) => (
              <input
                id={id}
                className="form-input w-full max-w-[400px] font-mono text-xs"
                maxLength={512}
                aria-describedby="probe-help"
                value={form.probe_target}
                onChange={(e) =>
                  setDraft({ ...form, probe_target: e.target.value })
                }
              />
            )}
          </Field>
          <p id="probe-help" className="text-xs text-text-secondary">
            {t("net.settings.probeHelp")}
          </p>
          <Field label={t("net.settings.probe_interval")}>
            {({ id }) => (
              <input
                id={id}
                className="form-input max-w-[156px] text-right"
                inputMode="numeric"
                value={form.probe_interval}
                onChange={(e) =>
                  setDraft({ ...form, probe_interval: e.target.value })
                }
              />
            )}
          </Field>
          <div className="flex flex-col gap-1.5 rounded-lg bg-card-secondary p-3 text-xs">
            <div>
              <Tag>{t("net.disabled")}</Tag> {t("net.settings.lan")} —{" "}
              {t("net.settings.lan_disabled")}
            </div>
          </div>
          {formError && <Notice tone="bad">{formError}</Notice>}
        </Panel>
      )}

      {confirmation}
      {section === "startup" && overview && (
        <Panel
          title={t("net.settings.terminal_env")}
          actions={
            <>
              <Button
                busy={submit.busy}
                disabled={
                  !!draft ||
                  !["running", "disabled", "failed"].includes(
                    overview.gateway.state
                  )
                }
                onClick={() =>
                  running
                    ? ask({
                        title: t("net.takeover.service_stop"),
                        body: t("net.takeover.service_note_stop"),
                        confirmLabel: t("net.takeover.service_stop"),
                        run: toggle,
                      })
                    : void toggle()
                }
              >
                {t(
                  running
                    ? "net.takeover.service_stop"
                    : "net.takeover.service_start"
                )}
              </Button>
              {terminalEnv && (
                <CopyAction
                  text={terminalEnv}
                  label={t("net.settings.copy_env")}
                />
              )}
            </>
          }
        >
          {serviceWarnings.length > 0 && (
            <Notice tone="warn">
              {serviceWarnings.map(localize).join(" · ")}
            </Notice>
          )}
          {terminalEnv ? (
            <pre className="overflow-x-auto rounded-md bg-card-secondary p-2 font-mono text-[11px] leading-4">
              {terminalEnv}
            </pre>
          ) : (
            <Notice tone="neutral">
              <span>
                {t("net.proxy.local_state", {
                  state: t(`net.state.${overview.gateway.state}`),
                })}
              </span>{" "}
              <Link className="link" to="/network/proxy">
                {t("net.settings.terminal_hint")}
              </Link>
            </Notice>
          )}
        </Panel>
      )}

      {section === "diagnostics" && overview && (
        <Panel title={t("net.check.more")}>
          {startupWarnings.map((message, index) => (
            <Notice key={index} tone="warn">
              {localize(message)}
            </Notice>
          ))}
          <div className="flex flex-col gap-1 text-xs text-text-secondary">
            <span>
              {t("net.overview.system_proxy")}:{" "}
              {t(`net.sysproxy.state.${overview.system_proxy.state}`)} ·{" "}
              {localize(overview.system_proxy.detail)}
            </span>
            <span>
              {t("net.overview.dns_cache")}: {overview.dns_cache_entries}
            </span>
            <span>
              {t("net.overview.observed_conn")}: {overview.observed_connections}{" "}
              · {t("net.overview.observed_proc")}: {overview.observed_processes}
            </span>
            <Link to="/network/takeover" className="link">
              {t("net.tab.takeover")} →
            </Link>
          </div>
        </Panel>
      )}

      <Dialog
        open={newName !== null}
        title={t("net.settings.new_profile")}
        onClose={() => !submit.busy && setNewName(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setNewName(null)}>{t("net.cancel")}</Button>
            <Button
              kind="primary"
              busy={submit.busy}
              onClick={() => void createProfile()}
            >
              {t("net.save")}
            </Button>
          </>
        }
      >
        <Field label={t("net.settings.profile_name")}>
          {({ id }) => (
            <input
              id={id}
              className="form-input"
              value={newName ?? ""}
              onChange={(e) => setNewName(e.target.value)}
            />
          )}
        </Field>
      </Dialog>

      <Dialog
        open={importText !== null}
        title={t("net.settings.import_profile")}
        wide
        onClose={() => !submit.busy && setImportText(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setImportText(null)}>
              {t("net.cancel")}
            </Button>
            <Button
              kind="primary"
              busy={submit.busy}
              onClick={() => void importConfig()}
            >
              {t("net.save")}
            </Button>
          </>
        }
      >
        <p className="mb-2 text-xs text-text-secondary">
          {t("net.settings.import_https")}
        </p>
        <textarea
          aria-label={t("net.settings.import_profile")}
          className="form-input min-h-[240px] font-mono text-xs"
          value={importText ?? ""}
          onChange={(e) => setImportText(e.target.value)}
        />
      </Dialog>

      <Dialog
        open={exported !== null}
        title={t("net.settings.export_profile")}
        wide
        onClose={() => setExported(null)}
        footer={
          <>
            <CopyAction text={exported?.json ?? ""} label={t("net.copy")} />
            <Button onClick={() => setExported(null)}>{t("net.close")}</Button>
          </>
        }
      >
        <Notice tone="warn">{exported?.note}</Notice>
        <textarea
          aria-label={t("net.settings.export_profile")}
          readOnly
          className="form-input min-h-[240px] font-mono text-xs"
          value={exported?.json ?? ""}
        />
      </Dialog>

      {section === "extensions" && (
        <Panel title={t("net.transparent.advanced_title")}>
          <div className="flex flex-col gap-3">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm">
                {t("net.transparent.extension_title")}
              </span>
              <Tag tone={extension.tone}>{t(extension.labelKey)}</Tag>
              {extension.ready && (
                <span className="text-xs text-text-secondary">
                  {t("net.transparent.extension_status_normal")}
                </span>
              )}
            </div>
            <p className="text-xs text-text-secondary">
              {t("net.transparent.advanced_hint")}
            </p>
            <div className="flex flex-wrap items-center gap-2 border-t border-border pt-3">
              <Button
                kind="danger"
                disabled={!extensionPresent}
                onClick={() => {
                  setUninstallAck(false);
                  setUninstallOpen(true);
                }}
              >
                {t("net.transparent.uninstall")}
              </Button>
              {!extensionPresent && (
                <span className="text-xs text-text-secondary">
                  {t("net.transparent.uninstall_unavailable")}
                </span>
              )}
            </div>
          </div>
        </Panel>
      )}

      <Dialog
        open={uninstallOpen}
        title={t("net.transparent.uninstall_dialog_title")}
        onClose={() => !submit.busy && setUninstallOpen(false)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setUninstallOpen(false)}>
              {t("net.cancel")}
            </Button>
            <Button
              kind="danger-solid"
              busy={submit.busy}
              disabled={!uninstallAck}
              onClick={() => void uninstallExtension()}
            >
              {t("net.transparent.uninstall_action")}
            </Button>
          </>
        }
      >
        <Notice tone="warn">{t("net.transparent.uninstall_warning")}</Notice>
        <label className="flex items-start gap-2 text-sm">
          <input
            type="checkbox"
            aria-label={t("net.transparent.uninstall_confirm")}
            checked={uninstallAck}
            onChange={(event) => setUninstallAck(event.target.checked)}
          />
          <span>{t("net.transparent.uninstall_confirm")}</span>
        </label>
      </Dialog>

      <Dialog
        open={pendingDelete !== null}
        title={t("net.settings.delete_profile")}
        onClose={() => !submit.busy && setPendingDelete(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setPendingDelete(null)}>
              {t("net.cancel")}
            </Button>
            <Button
              kind="danger-solid"
              busy={submit.busy}
              onClick={() => void deleteProfile()}
            >
              {t("net.delete")}
            </Button>
          </>
        }
      >
        <p>{pendingDelete?.name}</p>
      </Dialog>
    </div>
  );
}
