import { openClipboardSettings } from "@/clipboard/api";
import { formatInvokeError } from "@/clipboard/errors";
import { toast } from "@/components/common/Toast";
import { Button, SettingRow } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { SettingGroup } from "./parts";

export function ClipboardSettings() {
  const { t } = useI18n();
  const open = async () => {
    try {
      await openClipboardSettings();
    } catch (reason) {
      toast("error", formatInvokeError(reason));
    }
  };

  return (
    <SettingGroup title={t("clipboard.history")}>
      <SettingRow title={t("clipboard.settings_hint")}>
        <Button onClick={open}>{t("clipboard.open_settings")}</Button>
      </SettingRow>
    </SettingGroup>
  );
}
