import { useState } from "react";
import * as api from "@/lib/api";
import {
  Button,
  Notice,
  SettingRow,
  Tag,
  TONE_TEXT,
  type Tone,
} from "@/components/ui";
import { useFiles } from "@/lib/files";
import { useI18n } from "@/lib/i18n";
import type { CheckItem, CheckReport, ExportResult } from "@/types/diagnostics";
import { SettingGroup } from "./settings/parts";

const BUNDLE_RECORDS = 50;
const TABLE_PREFIX = "table_";

/// `report` 是后端报告里的名字，一键自检时靠它对上是哪一项。
const CHECKS = [
  { key: "health", report: "Health Check", run: api.runHealthCheck },
  { key: "database", report: "Database Check", run: api.runDatabaseCheck },
  { key: "auth", report: "Gateway Auth Check", run: api.runGatewayAuthCheck },
  { key: "provider", report: "Provider Check", run: api.runProviderCheck },
  {
    key: "route",
    report: "Route Profile Check",
    run: api.runRouteProfileCheck,
  },
  { key: "codex", report: "Codex Config Check", run: api.runCodexConfigCheck },
  {
    key: "claude",
    report: "Claude Code Config Check",
    run: api.runClaudeCodeConfigCheck,
  },
] as const;

type CheckKey = (typeof CHECKS)[number]["key"];
type Outcome = { report: CheckReport } | { error: string };

const TONES: Record<string, Tone> = {
  ok: "live",
  warning: "warn",
  failed: "bad",
};

export function Diagnostics() {
  const { t } = useI18n();
  const [outcomes, setOutcomes] = useState<Partial<Record<CheckKey, Outcome>>>(
    {}
  );
  const [running, setRunning] = useState<CheckKey | "all" | null>(null);
  const [error, setError] = useState<string | null>(null);

  const runAll = async () => {
    setRunning("all");
    setError(null);
    try {
      const { reports } = await api.runFullSelfTest();
      setOutcomes(
        Object.fromEntries(
          CHECKS.flatMap(({ key, report: name }) => {
            const report = reports.find((item) => item.name === name);
            return report ? [[key, { report }]] : [];
          })
        )
      );
    } catch (reason) {
      setError((reason as api.AppError).message);
    } finally {
      setRunning(null);
    }
  };
  const runOne = async ({ key, run }: (typeof CHECKS)[number]) => {
    setRunning(key);
    const outcome: Outcome = await run()
      .then((report) => ({ report }))
      .catch((reason: api.AppError) => ({ error: reason.message }));
    setOutcomes((current) => ({ ...current, [key]: outcome }));
    setRunning(null);
  };
  const hasResults = Object.keys(outcomes).length > 0;

  return (
    <>
      <SettingGroup title={t("diag.title")} hint={t("diag.hint")}>
        <div className="py-2">
          <Button
            kind="primary"
            busy={running === "all"}
            disabled={running !== null}
            onClick={() => void runAll()}
          >
            {t(hasResults ? "diag.run_again" : "diag.run")}
          </Button>
        </div>
        {error && <Notice tone="bad">{t("diag.error", { error })}</Notice>}
        {CHECKS.map((check) => (
          <CheckRow
            key={check.key}
            name={t(`diag.check.${check.key}`)}
            outcome={outcomes[check.key]}
            isRunning={running === "all" || running === check.key}
            isLocked={running !== null}
            onRun={() => void runOne(check)}
          />
        ))}
      </SettingGroup>
      <Bundle />
    </>
  );
}

function CheckRow({
  name,
  outcome,
  isRunning,
  isLocked,
  onRun,
}: {
  name: string;
  outcome?: Outcome;
  isRunning: boolean;
  isLocked: boolean;
  onRun: () => void;
}) {
  const { t, locale } = useI18n();
  const report = outcome && "report" in outcome ? outcome.report : null;
  const hint = (() => {
    if (isRunning) return t("diag.running");
    if (!outcome) return t("diag.not_run");
    if ("error" in outcome) {
      return (
        <span className="text-error">
          {t("diag.error", { error: outcome.error })}
        </span>
      );
    }
    const passed = outcome.report.checks.filter(
      ({ status }) => status === "ok"
    );
    const time = new Date(outcome.report.created_at).toLocaleTimeString(
      locale === "zh" ? "zh-CN" : "en",
      { timeStyle: "short" }
    );
    if (outcome.report.checks.length === 0) return t("diag.at", { time });
    return `${t("diag.result", {
      ok: passed.length,
      total: outcome.report.checks.length,
    })} · ${t("diag.at", { time })}`;
  })();
  return (
    <div className="border-t border-border first:border-t-0">
      <SettingRow title={name} hint={hint}>
        {report && !isRunning && <StatusTag status={report.status} />}
        <Button
          aria-label={t("diag.run_one", { name })}
          disabled={isLocked}
          onClick={onRun}
        >
          {t("diag.one")}
        </Button>
      </SettingRow>
      {report && !isRunning && report.checks.length > 0 && (
        <details open={report.status !== "ok"} className="pb-3">
          <summary className="cursor-pointer text-xs text-text-secondary">
            {t("diag.details")}
          </summary>
          <ul className="mt-1.5 flex flex-col gap-1.5">
            {report.checks.map((check, index) => (
              <li key={`${check.id}-${index}`} className="flex gap-2">
                <span
                  className={`w-20 flex-none text-xs leading-5 ${TONE_TEXT[TONES[check.status] ?? "neutral"]}`}
                >
                  {t(`diag.status.${check.status}`, check.status)}
                </span>
                <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                  <CheckText check={check} />
                </div>
              </li>
            ))}
          </ul>
        </details>
      )}
    </div>
  );
}

/// 后端的 `message` 是英文日志用语。界面按编号写说明，没见过的编号才用原文。
function CheckText({ check }: { check: CheckItem }) {
  const { t } = useI18n();
  const isTable = check.id.startsWith(TABLE_PREFIX);
  const id = isTable ? "table" : check.id;
  const name = t(`diag.item.${id}`, {
    name: isTable ? check.id.slice(TABLE_PREFIX.length) : "",
  });
  const isKnown = name !== `diag.item.${id}`;
  if (!isKnown) {
    return (
      <>
        {check.name}
        {" · "}
        <span className="text-text-secondary">{check.message}</span>
        {check.suggestion && <p className="text-xs">{check.suggestion}</p>}
      </>
    );
  }
  return (
    <>
      {name}
      {check.value && (
        <span className="text-text-secondary"> · {check.value}</span>
      )}
      {check.status !== "ok" && (
        <p className="text-xs">{t(`diag.fix.${id}`, check.message)}</p>
      )}
    </>
  );
}

function StatusTag({ status }: { status: string }) {
  const { t } = useI18n();
  return (
    <Tag tone={TONES[status] ?? "neutral"}>
      {t(`diag.status.${status}`, status)}
    </Tag>
  );
}

function Bundle() {
  const { t } = useI18n();
  const { reveal } = useFiles();
  const [isExporting, setExporting] = useState(false);
  const [result, setResult] = useState<ExportResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  const run = async () => {
    setExporting(true);
    setError(null);
    setResult(null);
    try {
      const exported = await api.exportDiagnosticBundle(true, BUNDLE_RECORDS);
      if (exported.success) setResult(exported);
      else setError(exported.warnings.join("; "));
    } catch (reason) {
      setError((reason as api.AppError).message);
    } finally {
      setExporting(false);
    }
  };
  const warnings = result?.warnings ?? [];
  return (
    <SettingGroup title={t("diag.bundle")}>
      <SettingRow title={t("diag.export")} hint={t("diag.bundle_hint")}>
        <Button busy={isExporting} onClick={() => void run()}>
          {t("diag.export")}
        </Button>
      </SettingRow>
      {error !== null && (
        <Notice tone="bad">{t("diag.export_failed", { error })}</Notice>
      )}
      {result && (
        <Notice
          tone={warnings.length > 0 ? "warn" : "live"}
          action={
            <Button onClick={() => void reveal(result.path)}>
              {t("diag.reveal")}
            </Button>
          }
        >
          {warnings.length > 0
            ? t("diag.exported_partial", { path: result.path })
            : t("diag.exported", {
                n: result.files.length,
                path: result.path,
              })}
          {warnings.length > 0 && (
            <ul>
              {warnings.map((warning) => (
                <li key={warning}>{warning}</li>
              ))}
            </ul>
          )}
        </Notice>
      )}
    </SettingGroup>
  );
}

/// 独立页面：从请求记录工具栏的「自检」进来。
export function DiagnosticsPage() {
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto w-full max-w-[900px] px-[34px] py-6">
        <Diagnostics />
      </div>
    </div>
  );
}
