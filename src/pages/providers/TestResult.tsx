import { openUrl } from "@tauri-apps/plugin-opener";
import { X } from "lucide-react";
import { Button, IconButton, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { formatLatency } from "@/lib/utils";
import type { ProviderTestResult } from "@/lib/bindings";
import { testErrorKey } from "./model";
import type { ConnectionTest } from "./useConnectionTests";

export function TestResult({
  test,
  onClose,
}: {
  test: ConnectionTest;
  onClose: () => void;
}) {
  const { t } = useI18n();
  if (test.isRunning) {
    return <Notice>{t("prov.test.running")}</Notice>;
  }
  const close = <IconButton icon={X} label={t("ui.close")} onClick={onClose} />;
  if (!test.result) {
    return (
      <Notice tone="bad" action={close}>
        {t("prov.test.not_run", { error: test.error ?? "" })}
      </Notice>
    );
  }
  const { result } = test;
  const tone = result.success
    ? "live"
    : result.error_code === "some_keys_failed"
      ? "warn"
      : "bad";
  const url = result.diagnostic?.action_url;
  return (
    <Notice
      tone={tone}
      action={
        <>
          {url && (
            <Button onClick={() => void openUrl(url)}>
              {t("prov.test.open_site")}
            </Button>
          )}
          {close}
        </>
      }
    >
      <p>
        {result.success
          ? t("prov.test.ok", { time: formatLatency(result.latency_ms ?? 0) })
          : t(testErrorKey(result.error_code))}
      </p>
      {!result.success && <FailureDetail result={result} />}
      {result.keys.length > 1 && <KeyResults result={result} />}
      {result.config_changed_during_test && (
        <p className="text-xs">{t("prov.test.changed")}</p>
      )}
    </Notice>
  );
}

function FailureDetail({ result }: { result: ProviderTestResult }) {
  const { t } = useI18n();
  const raw = result.diagnostic?.raw || result.message;
  if (!raw) return null;
  return (
    <details className="text-xs">
      <summary>{t("prov.test.raw")}</summary>
      <pre className="max-h-40 overflow-auto whitespace-pre-wrap font-mono [overflow-wrap:anywhere]">
        {raw}
      </pre>
    </details>
  );
}

function KeyResults({ result }: { result: ProviderTestResult }) {
  const { t } = useI18n();
  return (
    <ul className="text-xs">
      {result.keys.map((key) => (
        <li key={key.index}>
          {t("prov.key_n", { n: key.index + 1 })}{" "}
          <code className="font-mono">{key.masked_key}</code>{" "}
          {key.success
            ? t("prov.test.key_ok", { time: formatLatency(key.latency_ms) })
            : t(testErrorKey(key.error_code))}
        </li>
      ))}
    </ul>
  );
}
