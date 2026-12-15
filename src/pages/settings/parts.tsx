import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { LoadFailed, Loading, SettingRow, Switch } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useGatewaySettings } from "@/store/global";
import type { UpdateGatewaySettingsInput } from "@/types/gateway";
import { saveSettings } from "./saveSettings";

export function SettingGroup({
  title,
  hint,
  children,
}: {
  title: string;
  hint?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section aria-label={title} className="mb-8">
      <h2 className="text-sm font-semibold">{title}</h2>
      {hint && <p className="mt-0.5 text-text-secondary">{hint}</p>}
      <div className="mt-1">{children}</div>
    </section>
  );
}

/// 网关设置读到了才显示内容；读不到说明原因，不拿默认值顶替。
export function WithSettings({
  children,
}: {
  children: (settings: api.GatewaySettings) => ReactNode;
}) {
  const { t } = useI18n();
  const { value, error, loading, refetch } = useGatewaySettings();
  useEffect(() => {
    void refetch();
  }, [refetch]);
  if (value) return children(value);
  if (!error) return <Loading className="px-0" />;
  return (
    <LoadFailed
      title={t("settings.load_failed")}
      message={error}
      busy={loading}
      onRetry={() => void refetch()}
    />
  );
}

/// 保存一项设置并提示结果。返回是否保存成功。
export function useSaveSetting() {
  const { t } = useI18n();
  return async (patch: UpdateGatewaySettingsInput): Promise<boolean> => {
    try {
      await saveSettings(patch);
      toast("success", t("settings.saved"));
      return true;
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
      return false;
    }
  };
}

type BooleanField = {
  [K in keyof api.GatewaySettings]: api.GatewaySettings[K] extends boolean
    ? K
    : never;
}[keyof api.GatewaySettings];

export function SwitchSetting({
  settings,
  field,
  title,
  hint,
}: {
  settings: api.GatewaySettings;
  field: BooleanField;
  title: string;
  hint?: ReactNode;
}) {
  const save = useSaveSetting();
  const [isSaving, setSaving] = useState(false);
  return (
    <SettingRow title={title} hint={hint}>
      <Switch
        label={title}
        checked={settings[field]}
        disabled={isSaving}
        onChange={async (checked) => {
          setSaving(true);
          await save({ [field]: checked });
          setSaving(false);
        }}
      />
    </SettingRow>
  );
}

/// 数字设置：离开输入框或按回车时保存，不合格就地说明、不保存。
export function NumberSetting({
  title,
  hint,
  value,
  unit,
  prefix,
  problem,
  onSave,
}: {
  title: string;
  hint?: ReactNode;
  value: number | null;
  unit?: string;
  prefix?: string;
  problem: (value: number) => string | null;
  onSave: (value: number) => Promise<boolean>;
}) {
  const noteId = useId();
  const [draft, setDraft] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // 回车保存后焦点移开会再触发一次，同一个值只保存一遍。
  const isSaving = useRef(false);
  const saved = value === null ? "" : String(value);

  const commit = async () => {
    if (isSaving.current) return;
    if (draft === null || draft.trim() === saved) {
      setDraft(null);
      setError(null);
      return;
    }
    const next = draft.trim() === "" ? NaN : Number(draft);
    const reason = problem(next);
    setError(reason);
    if (reason) return;
    isSaving.current = true;
    const isSaved = await onSave(next);
    isSaving.current = false;
    if (isSaved) setDraft(null);
  };
  return (
    <SettingRow
      title={title}
      hint={
        error ? (
          <span id={noteId} role="alert" className="text-error">
            {error}
          </span>
        ) : (
          hint
        )
      }
    >
      {prefix && <span className="text-text-secondary">{prefix}</span>}
      <input
        aria-label={title}
        aria-invalid={error ? true : undefined}
        aria-describedby={error ? noteId : undefined}
        inputMode="decimal"
        value={draft ?? saved}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={() => void commit()}
        onKeyDown={(event) => {
          if (event.key === "Enter") void commit();
        }}
        className="form-input !w-24 text-right tabular-nums"
      />
      {unit && <span className="w-10 text-text-secondary">{unit}</span>}
    </SettingRow>
  );
}

/// 数字设置常用的两种检查。
export function useNumberProblem() {
  const { t } = useI18n();
  return {
    integer: (min: number, max: number) => (value: number) =>
      Number.isInteger(value) && value >= min && value <= max
        ? null
        : t("settings.number_range", { min, max }),
    positive: (value: number) =>
      Number.isFinite(value) && value > 0
        ? null
        : t("settings.number_positive"),
  };
}
