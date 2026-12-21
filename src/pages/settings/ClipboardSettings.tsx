import { useCallback, useEffect, useState } from "react";
import {
  fetchClipboardStatus,
  openClipboardSettings,
  setClipboardEnabled,
} from "@/clipboard/api";
import { formatInvokeError } from "@/clipboard/errors";
import { toast } from "@/components/common/Toast";
import {
  Button,
  LoadFailed,
  Loading,
  SettingRow,
  Switch,
} from "@/components/ui";
import { events } from "@/lib/bindings";
import { useI18n } from "@/lib/i18n";

export function ClipboardSettings() {
  const { t } = useI18n();
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const load = useCallback(async () => {
    try {
      const status = await fetchClipboardStatus();
      setEnabled(status.recording_enabled);
      setError("");
    } catch (reason) {
      setError(formatInvokeError(reason));
    }
  }, []);

  useEffect(() => {
    const listener = events.clipboardPreferencesChanged.listen(load);
    void load();
    return () => void listener.then((stop) => stop());
  }, [load]);

  const change = async (value: boolean) => {
    setSaving(true);
    try {
      setEnabled(await setClipboardEnabled(value));
    } catch (reason) {
      toast("error", formatInvokeError(reason));
      await load();
    } finally {
      setSaving(false);
    }
  };

  const open = async () => {
    try {
      await openClipboardSettings();
    } catch (reason) {
      toast("error", formatInvokeError(reason));
    }
  };

  return (
    <section aria-label={t("set.clipboard")}>
      {error ? (
        <LoadFailed
          title={t("settings.load_failed")}
          message={error}
          onRetry={load}
        />
      ) : enabled === null ? (
        <Loading className="px-0" />
      ) : (
        <SettingRow
          title={t("clipboard.enabled")}
          hint={t("clipboard.enabled_hint")}
        >
          <Switch
            label={t("clipboard.enabled")}
            checked={enabled}
            disabled={saving}
            onChange={change}
          />
        </SettingRow>
      )}
      <SettingRow title={t("clipboard.settings_hint")}>
        <Button onClick={open}>{t("clipboard.open_settings")}</Button>
      </SettingRow>
    </section>
  );
}
