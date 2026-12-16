import { useI18n } from "@/lib/i18n";
import {
  NumberSetting,
  SettingGroup,
  SwitchSetting,
  useNumberProblem,
  useSaveSetting,
  WithSettings,
} from "./parts";
import type { GatewaySettings } from "@/lib/api";

export function Rules() {
  return (
    <WithSettings>
      {(settings) => <RulesSections settings={settings} />}
    </WithSettings>
  );
}

function RulesSections({ settings }: { settings: GatewaySettings }) {
  const { t } = useI18n();
  const save = useSaveSetting();
  const { integer } = useNumberProblem();
  return (
    <>
      <SettingGroup title={t("gwset.rewrite")} hint={t("gwset.rewrite_hint")}>
        <SwitchSetting
          settings={settings}
          field="body_filter_global"
          title={t("gwset.body_filter")}
        />
        <SwitchSetting
          settings={settings}
          field="thinking_rectifier_global"
          title={t("gwset.thinking")}
        />
        <SwitchSetting
          settings={settings}
          field="error_mapper_global"
          title={t("gwset.error_mapper")}
        />
      </SettingGroup>
      <SettingGroup title={t("gwset.compact")}>
        <SwitchSetting
          settings={settings}
          field="auto_compact_enabled"
          title={t("gwset.compact_on")}
          hint={t("gwset.compact_hint")}
        />
        {settings.auto_compact_enabled && (
          <NumberSetting
            title={t("gwset.compact_at")}
            unit="%"
            value={settings.auto_compact_usage_percent}
            problem={integer(1, 95)}
            onSave={(value) => save({ auto_compact_usage_percent: value })}
          />
        )}
        <SwitchSetting
          settings={settings}
          field="codex_compact_enabled"
          title={t("gwset.codex_compact")}
          hint={t("gwset.codex_compact_hint")}
        />
        {settings.codex_compact_enabled && (
          <NumberSetting
            title={t("gwset.codex_tokens")}
            unit="token"
            value={settings.codex_compact_summary_max_tokens}
            problem={integer(1, 1_000_000)}
            onSave={(value) =>
              save({ codex_compact_summary_max_tokens: value })
            }
          />
        )}
      </SettingGroup>
    </>
  );
}
