import { useState } from "react";
import * as api from "@/lib/api";
import { Button, Dialog, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { formatLatency } from "@/lib/utils";
import type { ProviderSpeedReport } from "@/lib/bindings";

const milliseconds = (value: number | null) =>
  value === null ? "—" : formatLatency(value);

/// 成功的在前、快的在前；失败的排最后。
function ordered(reports: ProviderSpeedReport[]): ProviderSpeedReport[] {
  return [...reports].sort(
    (a, b) => Number(b.success) - Number(a.success) || a.total_ms - b.total_ms
  );
}

export function SpeedtestDialog({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const [reports, setReports] = useState<ProviderSpeedReport[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isRunning, setRunning] = useState(false);
  const run = async () => {
    setRunning(true);
    setError(null);
    try {
      setReports(ordered(await api.providerSpeedtestAll()));
    } catch (reason) {
      setError((reason as api.AppError).message);
    } finally {
      setRunning(false);
    }
  };
  return (
    <Dialog
      open
      wide
      title={t("prov.speedtest")}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t("ui.close")}</Button>
          <Button kind="primary" busy={isRunning} onClick={() => void run()}>
            {t(reports ? "prov.speedtest_again" : "prov.speedtest_run")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">{t("prov.speedtest_note")}</p>
      {error && <Notice tone="bad">{error}</Notice>}
      {reports?.length === 0 && <p>{t("prov.speedtest_none")}</p>}
      {reports && reports.length > 0 && (
        <table className="w-full text-left tabular-nums">
          <thead className="text-xs text-text-muted">
            <tr>
              <th className="py-1 font-normal">{t("shell.providers")}</th>
              <th className="py-1 text-right font-normal">
                {t("prov.speedtest_connect")}
              </th>
              <th className="py-1 text-right font-normal">
                {t("prov.speedtest_first")}
              </th>
              <th className="py-1 text-right font-normal">
                {t("prov.speedtest_total")}
              </th>
            </tr>
          </thead>
          <tbody>
            {reports.map((report) => (
              <tr
                key={report.provider_id}
                className="border-t border-border align-top"
              >
                <td className="py-1.5">
                  {report.provider_name}
                  {!report.success && (
                    <p className="text-xs text-error [overflow-wrap:anywhere]">
                      {t("prov.speedtest_failed", {
                        why: report.error ?? `HTTP ${report.status_code}`,
                      })}
                    </p>
                  )}
                </td>
                <td className="py-1.5 text-right">
                  {milliseconds(report.connect_ms)}
                </td>
                <td className="py-1.5 text-right">
                  {milliseconds(report.ttfb_ms)}
                </td>
                <td className="py-1.5 text-right">
                  {report.success ? milliseconds(report.total_ms) : "—"}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </Dialog>
  );
}
