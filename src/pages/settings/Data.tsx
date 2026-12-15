import { useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Button, SettingRow, useConfirm } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useLines } from "@/store/lines";
import { ConfigBackup } from "./ConfigBackup";
import {
  NumberSetting,
  SettingGroup,
  useNumberProblem,
  useSaveSetting,
  WithSettings,
} from "./parts";
import { Pricing } from "./Pricing";

const DAYS = [7, 14, 30, 90];
const MAX_DAYS = 3650;

export function Data() {
  const { t } = useI18n();
  return (
    <>
      <WithSettings>
        {(settings) => <Records settings={settings} />}
      </WithSettings>
      <ConfigBackup />
      <Pricing />
      <SettingGroup title={t("data.folder")}>
        <SettingRow title={t("data.folder_body")}>
          <Button
            onClick={() =>
              api
                .openAppDataDir()
                .catch((error: api.AppError) => toast("error", error.message))
            }
          >
            {t("data.folder_open")}
          </Button>
        </SettingRow>
      </SettingGroup>
    </>
  );
}

function Records({ settings }: { settings: api.GatewaySettings }) {
  const { t } = useI18n();
  const save = useSaveSetting();
  const { integer } = useNumberProblem();
  const [ask, dialog] = useConfirm();
  const days = settings.log_retention_days;
  const [isCustom, setCustom] = useState(false);
  const showsCustom = isCustom || !DAYS.includes(days);

  /// 缩短会删记录，先确认；延长直接保存。
  const change = async (next: number): Promise<boolean> => {
    if (next >= days) return save({ log_retention_days: next });
    ask({
      title: t("data.shorten_title", { n: next }),
      body: t("data.shorten_body", { n: next }),
      confirmLabel: t("data.shorten_run", { n: next }),
      danger: true,
      run: async () => {
        if (await save({ log_retention_days: next })) setCustom(false);
      },
    });
    // 输入框先回到现在的值，等确认后再变。
    return true;
  };
  const askClear = () =>
    ask({
      title: t("data.clear_title"),
      body: t("data.clear_body"),
      confirmLabel: t("data.clear_run"),
      danger: true,
      run: async () => {
        await api.clearRequestLogs();
        toast("success", t("data.cleared"));
        void useLines.getState().refresh();
      },
    });

  return (
    <SettingGroup title={t("data.logs")}>
      <SettingRow title={t("data.retention")} hint={t("data.retention_hint")}>
        <select
          aria-label={t("data.retention")}
          className="form-input !w-28"
          value={showsCustom ? "custom" : days}
          onChange={(event) => {
            const isCustomPicked = event.target.value === "custom";
            setCustom(isCustomPicked);
            if (!isCustomPicked) void change(Number(event.target.value));
          }}
        >
          {DAYS.map((value) => (
            <option key={value} value={value}>
              {t("data.days_option", { n: value })}
            </option>
          ))}
          <option value="custom">{t("data.custom")}</option>
        </select>
      </SettingRow>
      {showsCustom && (
        <NumberSetting
          key={days}
          title={t("data.custom_days")}
          unit={t("data.days")}
          value={days}
          problem={integer(1, MAX_DAYS)}
          onSave={change}
        />
      )}
      <SettingRow title={t("data.clear")} hint={t("data.clear_hint")}>
        <Button kind="danger" onClick={askClear}>
          {t("data.clear_open")}
        </Button>
      </SettingRow>
      {dialog}
    </SettingGroup>
  );
}
