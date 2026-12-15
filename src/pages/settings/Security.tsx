import { useCallback, useEffect, useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import {
  Button,
  LoadFailed,
  Loading,
  SettingRow,
  Switch,
  UnsavedGuard,
  useConfirm,
} from "@/components/ui";
import { useFiles } from "@/lib/files";
import { useI18n } from "@/lib/i18n";
import {
  outboundProxyToastKey,
  shouldRestartGatewayForProxy,
} from "@/lib/outboundProxy";
import { useClients } from "@/store/clients";
import { useGatewayStatus } from "@/store/global";
import { useGatewayControl } from "@/store/gatewayControl";
import { activeRequestCount, useLines } from "@/store/lines";
import type { GatewayAuthSettings } from "@/lib/bindings";
import { ClientImpact, StaleClients } from "./ClientImpact";
import { SettingGroup, WithSettings } from "./parts";
import { saveSettings } from "./saveSettings";

export function Security() {
  return (
    <>
      <StaleClients kind="token" />
      <AccessToken />
      <WithSettings>
        {(settings) => <OutboundProxy settings={settings} />}
      </WithSettings>
    </>
  );
}

function AccessToken() {
  const { t } = useI18n();
  const { copy, reveal } = useFiles();
  const [auth, setAuth] = useState<GatewayAuthSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const refreshClients = useClients((s) => s.refresh);
  const [ask, dialog] = useConfirm();

  const load = useCallback(async () => {
    try {
      setAuth(await api.getGatewayAuthSettings());
      setError(null);
    } catch (reason) {
      setError((reason as api.AppError).message);
    }
  }, []);
  useEffect(() => {
    void load();
  }, [load]);

  const copyToken = async () => {
    try {
      await copy(await api.getLocalAccessToken());
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
    }
  };
  const askReset = () =>
    ask({
      title: t("security.reset_title"),
      confirmLabel: t("security.reset_run"),
      danger: true,
      body: (
        <div className="flex flex-col gap-2">
          <p>{t("security.reset_body")}</p>
          <ClientImpact />
        </div>
      ),
      run: async () => {
        setAuth(await api.regenerateLocalAccessToken());
        toast("success", t("security.reset_done"));
        await refreshClients();
      },
    });

  return (
    <SettingGroup title={t("security.token")} hint={t("security.token_hint")}>
      {error && (
        <LoadFailed
          title={t("security.token_failed")}
          message={error}
          onRetry={() => void load()}
        />
      )}
      {!auth && !error && <Loading className="px-0" />}
      {auth && !error && (
        <SettingRow
          title={t("security.token_current")}
          hint={
            <code className="[overflow-wrap:anywhere]">
              {auth.masked_token}
            </code>
          }
        >
          <Button onClick={() => void copyToken()}>{t("security.copy")}</Button>
          <Button onClick={() => void reveal(auth.token_path)}>
            {t("security.open_folder")}
          </Button>
          <Button kind="danger" onClick={askReset}>
            {t("security.reset")}
          </Button>
        </SettingRow>
      )}
      {dialog}
    </SettingGroup>
  );
}

interface ProxyPatch {
  outbound_proxy_enabled?: boolean;
  outbound_proxy_url?: string;
}

function OutboundProxy({ settings }: { settings: api.GatewaySettings }) {
  const { t } = useI18n();
  const isRunning = useGatewayStatus((s) => s.value?.running ?? false);
  const restart = useGatewayControl((s) => s.restart);
  const active = activeRequestCount(useLines((s) => s.value));
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isSaving, setSaving] = useState(false);
  const [ask, dialog] = useConfirm();
  const savedUrl = settings.outbound_proxy_url ?? "";
  const isOn = settings.outbound_proxy_enabled;

  const save = async (patch: ProxyPatch) => {
    setSaving(true);
    try {
      const saved = await saveSettings(patch);
      const hasUrl = Boolean(saved.outbound_proxy_url?.trim());
      setUrl(null);
      if (shouldRestartGatewayForProxy(isRunning, patch, hasUrl)) {
        await restart();
      }
      toast("success", t(outboundProxyToastKey(isRunning, patch, hasUrl)));
    } finally {
      setSaving(false);
    }
  };
  const change = (patch: ProxyPatch) => {
    const hasUrl = Boolean((patch.outbound_proxy_url ?? savedUrl).trim());
    const willInterrupt =
      shouldRestartGatewayForProxy(isRunning, patch, hasUrl) && active !== 0;
    if (!willInterrupt) {
      save(patch).catch((reason: api.AppError) =>
        toast("error", reason.message)
      );
      return;
    }
    ask({
      title: t("security.proxy_restart_title"),
      confirmLabel: t("gw.restart"),
      danger: true,
      body: active ? (
        <p>{t("gw.active_warning", { n: active })}</p>
      ) : (
        <p>{t("gw.active_unknown")}</p>
      ),
      run: () => save(patch),
    });
  };
  const commitUrl = () => {
    const next = (url ?? savedUrl).trim();
    const isValid = next === "" || /^https?:\/\/\S+$/.test(next);
    setError(isValid ? null : t("security.proxy_bad"));
    if (isValid && next !== savedUrl) change({ outbound_proxy_url: next });
  };

  const isDirty = isOn && url !== null && url.trim() !== savedUrl;

  return (
    <SettingGroup title={t("security.proxy")}>
      <UnsavedGuard dirty={isDirty} />
      <SettingRow
        title={t("security.proxy_on")}
        hint={t("security.proxy_hint")}
      >
        <Switch
          label={t("security.proxy_on")}
          checked={isOn}
          disabled={isSaving}
          onChange={(checked) => change({ outbound_proxy_enabled: checked })}
        />
      </SettingRow>
      {isOn && (
        <SettingRow
          title={t("security.proxy_url")}
          hint={
            error ? (
              <span role="alert" className="text-error">
                {error}
              </span>
            ) : (
              !savedUrl && (
                <span className="text-warning">
                  {t("settings.outbound_proxy_need_url")}
                </span>
              )
            )
          }
        >
          <input
            aria-label={t("security.proxy_url")}
            aria-invalid={error ? true : undefined}
            className="form-input !w-64 font-mono"
            placeholder="http://127.0.0.1:7890"
            value={url ?? savedUrl}
            disabled={isSaving}
            spellCheck={false}
            onChange={(event) => setUrl(event.target.value)}
            onKeyDown={(event) => event.key === "Enter" && commitUrl()}
          />
          <Button busy={isSaving} disabled={!isDirty} onClick={commitUrl}>
            {t("settings.save")}
          </Button>
        </SettingRow>
      )}
      {dialog}
    </SettingGroup>
  );
}
