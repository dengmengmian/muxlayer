import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import {
  Button,
  Field,
  Segmented,
  UnsavedGuard,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useClients } from "@/store/clients";
import { useGatewayStatus } from "@/store/global";
import { useGatewayControl } from "@/store/gatewayControl";
import { activeRequestCount, useLines } from "@/store/lines";
import { ClientImpact } from "./ClientImpact";
import { SettingGroup, SwitchSetting } from "./parts";
import { saveSettings } from "./saveSettings";

const LOCAL = "127.0.0.1";
const LAN = "0.0.0.0";
type Reach = "local" | "lan" | "custom";

function reachOf(host: string): Reach {
  if (host === LOCAL || host === "localhost") return "local";
  return host === LAN ? "lan" : "custom";
}

/// 地址和端口一起改：会断开已接入的工具，所以先说清影响，确认后再保存。
export function ListenForm({ settings }: { settings: api.GatewaySettings }) {
  const { t } = useI18n();
  const [reach, setReach] = useState<Reach | null>(null);
  const [address, setAddress] = useState<string | null>(null);
  const [port, setPort] = useState<string | null>(null);
  const isRunning = useGatewayStatus((s) => s.value?.running ?? false);
  const restart = useGatewayControl((s) => s.restart);
  const refreshClients = useClients((s) => s.refresh);
  const [ask, dialog] = useConfirm();
  useEffect(() => {
    void refreshClients();
  }, [refreshClients]);

  const savedReach = reachOf(settings.host);
  const currentReach = reach ?? savedReach;
  const customAddress =
    address ?? (savedReach === "custom" ? settings.host : "");
  const host = ((): string => {
    if (currentReach === savedReach && address === null) return settings.host;
    if (currentReach === "custom") return customAddress.trim();
    return currentReach === "lan" ? LAN : LOCAL;
  })();
  const portText = port ?? String(settings.port);
  const portNumber = Number(portText);
  const isPortValid =
    Number.isInteger(portNumber) && portNumber >= 1 && portNumber <= 65535;
  const isPortChanged = portText.trim() !== String(settings.port);
  const isHostChanged = host !== settings.host;
  const isDirty = isPortChanged || isHostChanged;

  const reset = () => {
    setReach(null);
    setAddress(null);
    setPort(null);
  };
  const save = async () => {
    await saveSettings({ host, port: portNumber });
    reset();
    if (!isRunning) {
      toast("success", t("gwset.saved_stopped"));
      return;
    }
    try {
      await restart();
      toast("success", t("gwset.saved_restarted"));
    } catch (reason) {
      // 设置已经存下来了，不能说成没保存。
      const error = (reason as api.AppError).message;
      toast("error", t("gwset.saved_not_started", { error }));
    }
    await refreshClients();
  };
  const review = () =>
    ask({
      title: t("gwset.change_title"),
      confirmLabel: t(
        isRunning ? "gwset.change_run" : "gwset.change_run_stopped"
      ),
      danger: reachOf(host) !== "local" && isHostChanged,
      body: (
        <ChangeSummary
          settings={settings}
          host={host}
          port={portNumber}
          isRunning={isRunning}
        />
      ),
      run: save,
    });

  return (
    <SettingGroup title={t("gwset.listen")}>
      <UnsavedGuard dirty={isDirty} />
      <form
        className="flex max-w-[560px] flex-col gap-3 py-2"
        onSubmit={(event) => {
          event.preventDefault();
          if (isDirty && isPortValid && host) review();
        }}
      >
        <Field
          label={t("gwset.host")}
          hint={currentReach === "lan" ? t("gwset.lan_hint") : undefined}
        >
          {() => (
            <Segmented
              label={t("gwset.host")}
              value={currentReach}
              options={(["local", "lan", "custom"] as const).map((key) => [
                key,
                t(`gwset.host.${key}`),
              ])}
              onChange={(next) => {
                setReach(next);
                setAddress(null);
              }}
            />
          )}
        </Field>
        {currentReach === "custom" && (
          <Field
            label={t("gwset.host_address")}
            error={host ? null : t("gwset.host_empty")}
          >
            {({ id, describedBy }) => (
              <input
                id={id}
                aria-describedby={describedBy}
                aria-invalid={host ? undefined : true}
                className="form-input !w-48 font-mono"
                value={customAddress}
                onChange={(event) => setAddress(event.target.value)}
                spellCheck={false}
              />
            )}
          </Field>
        )}
        <Field
          label={t("gwset.port")}
          error={
            isPortValid
              ? null
              : t("settings.number_range", { min: 1, max: 65535 })
          }
        >
          {({ id, describedBy }) => (
            <input
              id={id}
              aria-describedby={describedBy}
              aria-invalid={isPortValid ? undefined : true}
              inputMode="numeric"
              className="form-input !w-24 tabular-nums"
              value={portText}
              onChange={(event) => setPort(event.target.value)}
            />
          )}
        </Field>
        {isDirty && (
          <div className="flex gap-2 pl-[128px]">
            <Button
              type="submit"
              kind="primary"
              disabled={!isPortValid || !host}
            >
              {t("gwset.review")}
            </Button>
            <Button onClick={reset}>{t("ui.cancel")}</Button>
          </div>
        )}
      </form>
      <SwitchSetting
        settings={settings}
        field="auto_start"
        title={t("gwset.auto_start")}
      />
      {dialog}
    </SettingGroup>
  );
}

function ChangeSummary({
  settings,
  host,
  port,
  isRunning,
}: {
  settings: api.GatewaySettings;
  host: string;
  port: number;
  isRunning: boolean;
}) {
  const { t } = useI18n();
  const active = activeRequestCount(useLines((s) => s.value));
  const isPortChanged = port !== settings.port;
  const isHostChanged = host !== settings.host;
  return (
    <div className="flex flex-col gap-2">
      {isPortChanged && (
        <p>{t("gwset.change_port", { from: settings.port, to: port })}</p>
      )}
      {isHostChanged && (
        <p>{t("gwset.change_host", { from: settings.host, to: host })}</p>
      )}
      {isHostChanged && reachOf(host) !== "local" && (
        <p className="text-warning">{t("gwset.change_lan")}</p>
      )}
      {/* 工具总是连本机地址，只有端口变了才会断。 */}
      {isPortChanged && <ClientImpact />}
      {isRunning && active ? (
        <p>{t("gw.active_warning", { n: active })}</p>
      ) : null}
    </div>
  );
}
