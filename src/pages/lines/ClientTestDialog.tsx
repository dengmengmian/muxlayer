import { useState } from "react";
import { Check, Minus, X } from "lucide-react";
import * as api from "@/lib/api";
import { Button, Dialog, Notice, type Tone } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useClients, type Client } from "@/store/clients";
import type {
  BillableConsent,
  ClientTestReport,
  TestStepResult,
  TestVerdict,
} from "@/lib/bindings";

const VERDICT_TONE: Record<TestVerdict, Tone> = {
  passed: "live",
  failed: "bad",
  incomplete: "neutral",
};

/// 用客户端磁盘上的真实配置走一遍网关。会花钱的那步要用户点「全部测试」才做。
export function ClientTestDialog({
  client,
  onClose,
}: {
  client: Client;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const refresh = useClients((s) => s.refresh);
  const [running, setRunning] = useState<BillableConsent | null>(null);
  const [report, setReport] = useState<ClientTestReport | null>(null);
  const [error, setError] = useState<string | null>(null);

  const run = async (consent: BillableConsent) => {
    if (running) return;
    setRunning(consent);
    setReport(null);
    setError(null);
    try {
      setReport(await api.runClientConnectionTest(client.entry.id, consent));
      await refresh();
    } catch (reason) {
      setError((reason as api.AppError).message);
    } finally {
      setRunning(null);
    }
  };

  return (
    <Dialog
      open
      title={t("client.test_title", { name: client.entry.display_name })}
      onClose={onClose}
      footer={
        <>
          <Button
            busy={running === "skip"}
            disabled={running !== null}
            onClick={() => void run("skip")}
          >
            {t("client.test_free")}
          </Button>
          <Button
            kind="primary"
            busy={running === "confirmed"}
            disabled={running !== null}
            onClick={() => void run("confirmed")}
          >
            {t("client.test_all")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">{t("client.test_body")}</p>
      {report && (
        <>
          <Notice tone={VERDICT_TONE[report.verdict]}>
            {t(`client.test_${report.verdict}`)}
          </Notice>
          <ol className="flex flex-col gap-2">
            {report.steps.map((step) => (
              <Step key={step.step} result={step} />
            ))}
          </ol>
        </>
      )}
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
    </Dialog>
  );
}

const STEP_LOOK = {
  passed: [Check, "text-success"],
  failed: [X, "text-error"],
  skipped: [Minus, "text-text-muted"],
} as const;

function Step({ result }: { result: TestStepResult }) {
  const { t } = useI18n();
  const { outcome } = result;
  const [Icon, color] = STEP_LOOK[outcome.state];
  return (
    <li className="flex items-start gap-2">
      <Icon
        aria-hidden="true"
        className={`mt-0.5 h-4 w-4 flex-none ${color}`}
      />
      <div className="min-w-0 flex-1">
        <div>{t(`client.step.${result.step}`)}</div>
        {outcome.state === "skipped" && (
          <div className="text-xs text-text-muted">
            {t("client.step.skipped")}
          </div>
        )}
        {outcome.state === "failed" && (
          <div className="break-words text-xs text-error">
            {t(`client.reason.${outcome.reason}`, {
              status: outcome.http_status ?? "",
            })}
            {outcome.detail && (
              <span className="block text-text-secondary">
                {outcome.detail}
              </span>
            )}
          </div>
        )}
      </div>
      {result.latency_ms !== null && (
        <span className="text-xs tabular-nums text-text-muted">
          {result.latency_ms} ms
        </span>
      )}
    </li>
  );
}
