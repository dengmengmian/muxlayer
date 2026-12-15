import { useCallback, useEffect, useState } from "react";
import * as api from "@/lib/api";
import { Dot, SettingRow, type Tone } from "@/components/ui";
import { durationMessage } from "@/lib/duration";
import { useI18n } from "@/lib/i18n";
import { usePolling } from "@/lib/usePolling";
import type { WakeStatus } from "@/lib/bindings";
import { SettingGroup, SwitchSetting, useSaveSetting } from "./parts";

const COOLDOWNS = [0, 60, 300, 900, 1800, 3600];
const POLL_INTERVAL = 5000;

export function WakeSettings({ settings }: { settings: api.GatewaySettings }) {
  const { t } = useI18n();
  const save = useSaveSetting();
  const [status, setStatus] = useState<WakeStatus | null>(null);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(() => {
    api
      .getWakeStatus()
      .then((value) => {
        setStatus(value);
        setError(null);
      })
      .catch((reason: api.AppError) => setError(reason.message));
  }, []);
  const {
    wake_enabled: isEnabled,
    wake_request_control: isRequestOnly,
    wake_cooldown_seconds: cooldown,
  } = settings;
  useEffect(refresh, [refresh, isEnabled, isRequestOnly, cooldown]);
  usePolling(refresh, POLL_INTERVAL);

  if (status && !status.supported) {
    return (
      <SettingGroup title={t("wake.title")} hint={t("wake.unsupported")}>
        {null}
      </SettingGroup>
    );
  }
  const cooldowns = COOLDOWNS.includes(cooldown)
    ? COOLDOWNS
    : [...COOLDOWNS, cooldown].sort((a, b) => a - b);
  return (
    <SettingGroup title={t("wake.title")}>
      <WakeState status={status} error={error} />
      <SwitchSetting
        settings={settings}
        field="wake_enabled"
        title={t("wake.enabled")}
        hint={t("wake.enabled_hint")}
      />
      {isEnabled && (
        <SwitchSetting
          settings={settings}
          field="wake_request_control"
          title={t("wake.request_control")}
          hint={t("wake.request_control_hint")}
        />
      )}
      {isEnabled && isRequestOnly && (
        <SettingRow title={t("wake.cooldown")}>
          <select
            aria-label={t("wake.cooldown")}
            className="form-input !w-32"
            value={cooldown}
            onChange={(event) =>
              void save({ wake_cooldown_seconds: Number(event.target.value) })
            }
          >
            {cooldowns.map((seconds) => (
              <option key={seconds} value={seconds}>
                {COOLDOWNS.includes(seconds)
                  ? t(`wake.cooldown.${seconds}`)
                  : t("wake.cooldown_custom", { n: seconds })}
              </option>
            ))}
          </select>
        </SettingRow>
      )}
      {isEnabled && (
        <SwitchSetting
          settings={settings}
          field="wake_keep_display_awake"
          title={t("wake.display")}
        />
      )}
    </SettingGroup>
  );
}

function WakeState({
  status,
  error,
}: {
  status: WakeStatus | null;
  error: string | null;
}) {
  const { t } = useI18n();
  if (!status && !error) return null;
  const [tone, text] = ((): [Tone, string] => {
    if (!status || error) {
      return ["bad", t("wake.status_failed", { error: error ?? "" })];
    }
    if (status.mode === "error") {
      return [
        "bad",
        t("wake.status.error", { error: status.last_error ?? "" }),
      ];
    }
    const isActive = status.active;
    return [
      isActive ? "live" : "neutral",
      t(`wake.status.${status.mode}`, {
        n: status.active_requests,
        time: t(...durationMessage(status.cooldown_remaining * 1000)),
      }),
    ];
  })();
  return (
    <p className="flex items-center gap-2 py-2 text-text-secondary">
      <Dot tone={tone} />
      {text}
    </p>
  );
}
