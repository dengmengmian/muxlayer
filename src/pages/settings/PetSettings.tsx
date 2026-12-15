import { useCallback, useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import {
  Button,
  Dot,
  LoadFailed,
  Loading,
  SettingRow,
  Switch,
  type Tone,
} from "@/components/ui";
import { events, type PetProactiveStatus } from "@/lib/bindings";
import { durationMessage } from "@/lib/duration";
import { useI18n } from "@/lib/i18n";
import { usePolling } from "@/lib/usePolling";
import { cn } from "@/lib/utils";
import { PET_COMPONENTS } from "@/pet/petComponents";
import type { PetSettings as Settings, PetType } from "@/types/pet";
import { SettingGroup } from "./parts";

const KINDS = Object.keys(PET_COMPONENTS) as PetType[];
const STATUS_INTERVAL = 5000;

export function PetSettings() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [settings, setSettings] = useState<Settings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isSaving, setSaving] = useState(false);

  const load = useCallback(async () => {
    try {
      setSettings(await api.getPetSettings());
      setError(null);
    } catch (reason) {
      setError((reason as api.AppError).message);
    }
  }, []);
  useEffect(() => {
    void load();
    // 桌宠右键菜单也能改这些。
    const listener = events.petSettingsChanged.listen(({ payload }) =>
      setSettings(payload as Settings)
    );
    return () => void listener.then((stop) => stop());
  }, [load]);

  const change = async (save: () => Promise<Settings>) => {
    setSaving(true);
    try {
      setSettings(await save());
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
    } finally {
      setSaving(false);
    }
  };
  if (error) {
    return (
      <LoadFailed
        title={t("pet.load_failed")}
        message={error}
        onRetry={() => void load()}
      />
    );
  }
  if (!settings) return <Loading className="px-0" />;

  return (
    <>
      <SettingGroup title={t("pet.show")}>
        <SettingRow title={t("pet.visible")}>
          <Switch
            label={t("pet.visible")}
            checked={settings.visible}
            disabled={isSaving}
            onChange={(visible) =>
              void change(() => api.setPetVisible(visible))
            }
          />
        </SettingRow>
        <ClickThrough />
      </SettingGroup>
      <SettingGroup title={t("pet.proactive")}>
        <SettingRow
          title={t("pet.proactive_on")}
          hint={t("pet.proactive_hint")}
        >
          <Switch
            label={t("pet.proactive_on")}
            checked={settings.proactive_enabled}
            disabled={isSaving}
            onChange={(proactive_enabled) =>
              void change(() => api.updatePetSettings({ proactive_enabled }))
            }
          />
        </SettingRow>
        <ProactiveState
          key={`${settings.proactive_enabled}-${settings.visible}`}
        />
      </SettingGroup>
      <SettingGroup title={t("pet.chat")}>
        <SettingRow title={t("pet.chat_row")} hint={t("pet.chat_hint")}>
          <Button onClick={() => navigate("/settings/pet/chat")}>
            {t("pet.chat_open")}
          </Button>
        </SettingRow>
      </SettingGroup>
      <SettingGroup title={t("pet.kind")}>
        <div className="grid grid-cols-[repeat(auto-fill,minmax(112px,1fr))] gap-2 pt-2">
          {KINDS.map((kind) => (
            <KindButton
              key={kind}
              kind={kind}
              isSelected={settings.pet_type === kind}
              isDisabled={isSaving}
              onSelect={() =>
                void change(() => api.updatePetSettings({ pet_type: kind }))
              }
            />
          ))}
        </div>
      </SettingGroup>
      <details className="mb-6 text-text-secondary">
        <summary className="cursor-pointer">{t("pet.windows")}</summary>
        <p className="mt-1">{t("pet.windows_body")}</p>
      </details>
    </>
  );
}

function ClickThrough() {
  const { t } = useI18n();
  const [isOn, setOn] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    api
      .getPetClickThrough()
      .then(setOn)
      .catch((reason: api.AppError) => setError(reason.message));
    const listener = events.petClickThroughChanged.listen(({ payload }) => {
      setOn(payload);
      setError(null);
    });
    return () => void listener.then((stop) => stop());
  }, []);
  const change = async (next: boolean) => {
    try {
      await api.setPetClickThrough(next);
      setOn(next);
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
    }
  };
  return (
    <SettingRow
      title={t("pet.click_through")}
      hint={
        error ? (
          <span className="text-error">
            {t("pet.click_through_failed", { error })}
          </span>
        ) : (
          t("pet.click_through_hint")
        )
      }
    >
      <Switch
        label={t("pet.click_through")}
        checked={isOn ?? false}
        disabled={isOn === null}
        onChange={(next) => void change(next)}
      />
    </SettingRow>
  );
}

const STATE_TONES: Record<PetProactiveStatus["state"], Tone> = {
  ready: "live",
  disabled: "neutral",
  hidden: "neutral",
  busy: "wait",
  rate_limited: "neutral",
  backing_off: "warn",
  circuit_open: "bad",
};

/// 主动说话现在能不能用；连续失败被暂停时要说清楚，不能让用户以为它坏了。
function ProactiveState() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [status, setStatus] = useState<PetProactiveStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const refresh = useCallback(() => {
    api
      .getPetProactiveStatus()
      .then((value) => {
        setStatus(value);
        setError(null);
      })
      .catch((reason: api.AppError) => setError(reason.message));
  }, []);
  useEffect(refresh, [refresh]);
  usePolling(refresh, STATUS_INTERVAL);

  if (error) {
    return (
      <p role="alert" className="py-2 text-error">
        {t("pet.state_failed", { error })}
      </p>
    );
  }
  if (!status) return null;
  const hasFailed =
    status.state === "circuit_open" || status.state === "backing_off";
  const retry =
    status.retry_after_secs !== null &&
    t("pet.retry_in", {
      time: t(...durationMessage(status.retry_after_secs * 1000)),
    });
  return (
    <SettingRow title={t("pet.state")}>
      <Dot tone={STATE_TONES[status.state]} />
      <span role="status">
        {[
          t(`pet.state.${status.state}`, { n: status.consecutive_failures }),
          retry,
        ]
          .filter(Boolean)
          .join(" · ")}
      </span>
      {hasFailed && (
        <Button onClick={() => navigate("/requests?source=gateway")}>
          {t("pet.check_provider")}
        </Button>
      )}
    </SettingRow>
  );
}

function KindButton({
  kind,
  isSelected,
  isDisabled,
  onSelect,
}: {
  kind: PetType;
  isSelected: boolean;
  isDisabled: boolean;
  onSelect: () => void;
}) {
  const { t } = useI18n();
  const Preview = PET_COMPONENTS[kind];
  return (
    <button
      type="button"
      aria-pressed={isSelected}
      disabled={isDisabled}
      onClick={() => !isSelected && onSelect()}
      className={cn(
        "flex flex-col items-center gap-1 rounded-md border p-2",
        isSelected
          ? "border-accent bg-selected font-semibold"
          : "border-border hover:bg-hover"
      )}
    >
      <span
        aria-hidden="true"
        className="flex h-14 items-end justify-center overflow-hidden [&>svg]:h-full [&>svg]:w-auto"
      >
        <Preview state="idle" />
      </span>
      {t(`pet.kind.${kind}`)}
    </button>
  );
}
