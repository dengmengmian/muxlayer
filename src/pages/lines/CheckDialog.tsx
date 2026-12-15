import { useState } from "react";
import * as api from "@/lib/api";
import { Button, Dialog, Notice, TONE_TEXT, type Tone } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useClients } from "@/store/clients";
import type { ToolConnectionTestResult } from "@/lib/bindings";
import { useLineText } from "./useLineText";

const toneOf = (ok: boolean | null): Tone =>
  ok === null ? "neutral" : ok ? "live" : "bad";

/// 网关、每种接口各发一个真实请求、已接入工具的配置是否对得上。
export function CheckDialog({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const { protocol } = useLineText();
  const clients = useClients((s) => s.value);
  const [result, setResult] = useState<ToolConnectionTestResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const run = async () => {
    setBusy(true);
    setError(null);
    setResult(null);
    try {
      setResult(await api.testToolConnection());
    } catch (reason) {
      setError((reason as api.AppError).message);
    } finally {
      setBusy(false);
    }
  };
  const stateText = (ok: boolean | null) =>
    t(ok === null ? "check.unknown" : ok ? "check.ok" : "check.bad");
  const stale =
    result?.client_processes
      .filter((c) => !c.config_ok)
      .map(
        (c) =>
          clients?.find((x) => x.entry.id === c.client_id)?.entry
            .display_name ?? c.client_id
      ) ?? [];
  const isGood = result?.error_code === null && result.provider_ok === true;

  return (
    <Dialog
      open
      title={t("check.title")}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t("ui.close")}</Button>
          <Button kind="primary" busy={busy} onClick={() => void run()}>
            {t(result ? "check.again" : "check.run")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">{t("check.body")}</p>
      {error && <Notice tone="bad">{error}</Notice>}
      {result && (
        <>
          <Notice tone={isGood ? "live" : "bad"}>
            {t(isGood ? "check.passed" : "check.failed")}
          </Notice>
          <dl className="flex flex-col gap-2">
            <Row
              label={t("check.gateway")}
              value={stateText(result.gateway_ok)}
              tone={toneOf(result.gateway_ok)}
            />
            {result.probes.map((probe) => (
              <Row
                key={probe.protocol}
                label={protocol(probe.protocol)}
                value={stateText(probe.ok)}
                tone={toneOf(probe.ok)}
                detail={probe.error ?? probe.model}
              />
            ))}
            {result.error_code === "no_provider_configured" && (
              <Row
                label={t("shell.providers")}
                value={t("check.no_provider")}
                tone="bad"
              />
            )}
            <Row
              label={t("check.clients")}
              value={
                result.config_ok === null
                  ? stateText(null)
                  : result.config_ok
                    ? t("check.clients_ok")
                    : t("check.clients_bad", { names: stale.join("、") })
              }
              tone={
                result.config_ok === false ? "warn" : toneOf(result.config_ok)
              }
            />
          </dl>
        </>
      )}
    </Dialog>
  );
}

function Row({
  label,
  value,
  tone,
  detail,
}: {
  label: string;
  value: string;
  tone: Tone;
  detail?: string;
}) {
  return (
    <div className="grid grid-cols-[116px_minmax(0,1fr)] gap-x-3">
      <dt className="text-text-secondary">{label}</dt>
      <dd>
        <span className={TONE_TEXT[tone]}>{value}</span>
        {detail && (
          <span className="block break-words text-xs text-text-muted">
            {detail}
          </span>
        )}
      </dd>
    </div>
  );
}
