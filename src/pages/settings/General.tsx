import { useCallback, useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { disable, enable, isEnabled } from "@tauri-apps/plugin-autostart";
import { Button, Segmented, SettingRow, Switch } from "@/components/ui";
import { commands } from "@/lib/bindings";
import { toast } from "@/components/common/Toast";
import { useI18n } from "@/lib/i18n";
import { readStoredTheme, setThemePreference } from "@/lib/theme";
import { SettingGroup, WithSettings } from "./parts";
import { WakeSettings } from "./WakeSettings";

const THEMES = ["system", "light", "dark"] as const;

export function General() {
  const { t, locale, setLocale } = useI18n();
  const navigate = useNavigate();
  const [theme, setTheme] = useState(() => readStoredTheme());
  useEffect(() => {
    // 命令面板也能切换外观。
    const onChange = () => setTheme(readStoredTheme());
    window.addEventListener("agentgate-theme-changed", onChange);
    return () =>
      window.removeEventListener("agentgate-theme-changed", onChange);
  }, []);
  return (
    <>
      <SettingGroup title={t("general.look")}>
        <SettingRow title={t("general.theme")}>
          <Segmented
            label={t("general.theme")}
            value={theme}
            options={THEMES.map((key) => [key, t(`theme.${key}`)])}
            onChange={setThemePreference}
          />
        </SettingRow>
        <SettingRow title={t("general.language")}>
          <Segmented
            label={t("general.language")}
            value={locale}
            options={[
              ["zh", "中文"],
              ["en", "English"],
            ]}
            onChange={setLocale}
          />
        </SettingRow>
      </SettingGroup>
      {__CLIPBOARD_HISTORY_ENABLED__ ? <ClipboardSettingsEntry /> : null}
      <SettingGroup title={t("general.start")}>
        <LaunchAtLogin />
        <SettingRow title={t("general.setup")} hint={t("general.setup_hint")}>
          <Button onClick={() => navigate("/setup")}>
            {t("general.setup_open")}
          </Button>
        </SettingRow>
      </SettingGroup>
      <WithSettings>
        {(settings) => <WakeSettings settings={settings} />}
      </WithSettings>
    </>
  );
}

function ClipboardSettingsEntry() {
  const { t } = useI18n();
  return (
    <SettingGroup title={t("general.clipboard_history")}>
      <SettingRow
        title={t("general.clipboard_settings")}
        hint={t("general.clipboard_settings_hint")}
      >
        <Button
          onClick={() => {
            void commands.clipboardOpenSettings();
          }}
        >
          {t("general.clipboard_settings")}
        </Button>
      </SettingRow>
    </SettingGroup>
  );
}

function LaunchAtLogin() {
  const { t } = useI18n();
  const [isOn, setOn] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isSaving, setSaving] = useState(false);

  const load = useCallback(async () => {
    try {
      setOn(await isEnabled());
      setError(null);
    } catch (reason) {
      setOn(null);
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  }, []);
  useEffect(() => {
    void load();
  }, [load]);

  const change = async (next: boolean) => {
    setSaving(true);
    try {
      await (next ? enable() : disable());
    } catch (reason) {
      toast("error", reason instanceof Error ? reason.message : String(reason));
    }
    // 以系统里的实际状态为准，不按刚才的点击猜。
    await load();
    setSaving(false);
  };
  return (
    <SettingRow
      title={t("general.login")}
      hint={
        error && (
          <span className="text-error">
            {t("general.login_failed", { error })}
          </span>
        )
      }
    >
      {error ? (
        <Button onClick={() => void load()}>{t("ui.retry")}</Button>
      ) : (
        <Switch
          label={t("general.login")}
          checked={isOn ?? false}
          disabled={isOn === null || isSaving}
          onChange={(next) => void change(next)}
        />
      )}
    </SettingRow>
  );
}
