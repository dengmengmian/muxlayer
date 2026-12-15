import { useEffect } from "react";
import { useNavigate } from "react-router-dom";
import { Copy } from "lucide-react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import {
  Button,
  Dot,
  IconButton,
  Notice,
  Segmented,
  SettingRow,
} from "@/components/ui";
import { useFiles } from "@/lib/files";
import { useI18n } from "@/lib/i18n";
import { useGatewayStatus } from "@/store/global";
import { useGatewayControl } from "@/store/gatewayControl";
import { StaleClients } from "./settings/ClientImpact";
import { ListenForm } from "./settings/ListenForm";
import {
  NumberSetting,
  SettingGroup,
  SwitchSetting,
  useNumberProblem,
  useSaveSetting,
  WithSettings,
} from "./settings/parts";

const ENDPOINTS = [
  ["OpenAI Chat", "/v1/chat/completions"],
  ["OpenAI Responses", "/v1/responses"],
  ["Anthropic Messages", "/v1/messages"],
  ["Gemini", "/v1beta/models/{model}:generateContent"],
] as const;
const OVER_BUDGET = ["notify_only", "block", "force_cheapest"] as const;

export function Gateway() {
  return (
    <WithSettings>
      {(settings) => <GatewaySections settings={settings} />}
    </WithSettings>
  );
}

function GatewaySections({ settings }: { settings: api.GatewaySettings }) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const save = useSaveSetting();
  const { integer } = useNumberProblem();
  return (
    <>
      <StaleClients kind="address" />
      <Status settings={settings} />
      <ListenForm settings={settings} />
      <SettingGroup title={t("gwset.failures")}>
        <SettingRow title={t("gwset.retry")} hint={t("gwset.retry_hint")}>
          <Button onClick={() => navigate("/")}>{t("gwset.retry_open")}</Button>
        </SettingRow>
        <SwitchSetting
          settings={settings}
          field="health_probe_enabled"
          title={t("gwset.probe")}
          hint={t("gwset.probe_hint")}
        />
        <NumberSetting
          title={t("gwset.body_limit")}
          hint={t("gwset.body_limit_hint")}
          unit="MB"
          value={settings.request_body_limit_mb}
          problem={integer(1, 128)}
          onSave={(value) => save({ request_body_limit_mb: value })}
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
      <Budget settings={settings} />
    </>
  );
}

function Status({ settings }: { settings: api.GatewaySettings }) {
  const { t } = useI18n();
  const { copy } = useFiles();
  const { value: status, error, fetch } = useGatewayStatus();
  const { pending, startError, start, askStop, askRestart } =
    useGatewayControl();
  useEffect(() => {
    void fetch();
  }, [fetch]);

  const isRunning = status?.running ?? false;
  const run = (action: () => Promise<void>) =>
    action().catch((reason: api.AppError) => toast("error", reason.message));
  const [tone, text] = (() => {
    if (pending) {
      const key = pending === "stopping" ? "gw.stopping" : "gw.starting";
      return ["wait", t(key)] as const;
    }
    if (!status) {
      return error
        ? (["bad", `${t("gw.unreadable")}：${error}`] as const)
        : (["neutral", t("gw.unknown")] as const);
    }
    if (isRunning) return ["live", t("gw.running")] as const;
    return startError
      ? (["bad", `${t("gw.failed")}：${startError.message}`] as const)
      : (["neutral", t("gw.stopped")] as const);
  })();
  const isOutdated =
    isRunning &&
    (status?.port !== settings.port || status.host !== settings.host);
  const base = `http://${status?.host ?? settings.host}:${status?.port ?? settings.port}`;
  const addresses: [string, string][] = [
    [t("gw.base_url"), `${base}/v1`],
    ...ENDPOINTS.map(([name, path]): [string, string] => [name, base + path]),
    [t("gwset.address.models"), `${base}/v1/models`],
    [t("gwset.address.health"), `${base}/health`],
  ];

  return (
    <SettingGroup title={t("gwset.status")}>
      <div className="flex flex-wrap items-center gap-2 py-2">
        <Dot tone={tone} />
        <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{text}</span>
        {isRunning ? (
          <>
            <Button disabled={pending !== null} onClick={() => run(askRestart)}>
              {t("gw.restart")}
            </Button>
            <Button kind="danger" disabled={pending !== null} onClick={askStop}>
              {t("gw.stop")}
            </Button>
          </>
        ) : (
          <Button
            kind="primary"
            busy={pending !== null}
            disabled={!status}
            onClick={() => run(start)}
          >
            {t(startError ? "gw.retry" : "gw.start")}
          </Button>
        )}
      </div>
      {isOutdated && !pending && (
        <div className="mb-2">
          <Notice
            tone="warn"
            action={
              <Button onClick={() => run(askRestart)}>
                {t("gwset.restart_to_apply")}
              </Button>
            }
          >
            {t("gwset.restart_needed", {
              address: `${status?.host}:${status?.port}`,
            })}
          </Notice>
        </div>
      )}
      <SwitchSetting
        settings={settings}
        field="auto_start"
        title={t("gwset.auto_start")}
      />
      <details className="border-t border-border py-3">
        <summary className="cursor-pointer">{t("gwset.addresses")}</summary>
        <p className="mt-1 text-xs text-text-secondary">
          {t("gwset.addresses_hint")}
        </p>
        <dl className="mt-2">
          {addresses.map(([name, url]) => (
            <div key={url} className="flex items-center gap-3 py-0.5">
              <dt className="w-36 flex-none text-text-secondary">{name}</dt>
              <dd className="min-w-0 flex-1 truncate font-mono text-xs">
                {url}
              </dd>
              <IconButton
                label={t("gw.copy", { what: name })}
                icon={Copy}
                onClick={() => void copy(url)}
              />
            </div>
          ))}
        </dl>
      </details>
    </SettingGroup>
  );
}

function Budget({ settings }: { settings: api.GatewaySettings }) {
  const { t } = useI18n();
  const save = useSaveSetting();
  const { positive } = useNumberProblem();
  const hasAlertAmount = (settings.cost_alert_threshold ?? 0) > 0;
  const hasLimitAmount = (settings.cost_budget_threshold ?? 0) > 0;
  const strategy =
    OVER_BUDGET.find((key) => key === settings.cost_budget_strategy) ??
    "notify_only";
  const warning = (text: string) => (
    <span className="text-warning">{text}</span>
  );
  return (
    <SettingGroup title={t("gwset.budget")} hint={t("gwset.budget_scope")}>
      <SwitchSetting
        settings={settings}
        field="cost_alert_enabled"
        title={t("gwset.alert")}
      />
      {settings.cost_alert_enabled && (
        <NumberSetting
          title={t("gwset.alert_at")}
          hint={!hasAlertAmount && warning(t("gwset.alert_missing"))}
          prefix="$"
          value={settings.cost_alert_threshold}
          problem={positive}
          onSave={(value) => save({ cost_alert_threshold: value })}
        />
      )}
      <SwitchSetting
        settings={settings}
        field="cost_budget_enabled"
        title={t("gwset.limit")}
      />
      {settings.cost_budget_enabled && (
        <>
          <NumberSetting
            title={t("gwset.limit_at")}
            hint={!hasLimitAmount && warning(t("gwset.limit_missing"))}
            prefix="$"
            value={settings.cost_budget_threshold}
            problem={positive}
            onSave={(value) => save({ cost_budget_threshold: value })}
          />
          <SettingRow title={t("gwset.over")}>
            <Segmented
              label={t("gwset.over")}
              value={strategy}
              options={OVER_BUDGET.map((key) => [key, t(`gwset.over.${key}`)])}
              onChange={(next) => void save({ cost_budget_strategy: next })}
            />
          </SettingRow>
        </>
      )}
    </SettingGroup>
  );
}
