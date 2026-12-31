import { useEffect, useState } from "react";
import { AlertTriangle, CheckCircle2, HelpCircle, XCircle } from "lucide-react";
import { Button, Dialog, Notice, Tag } from "@/components/ui";
import { formatBytes, localizeBackendText } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { outcomeLabelKey, outcomeTone, useCleanupR3 } from "@/store/cleanupR3";
import { useCleanupScan } from "@/store/cleanupScan";
import type { FilePlanView } from "@/types/cleanupR3";
import { cn } from "@/lib/utils";

const MAX_DIALOG_ROWS = 100;
const MAX_OUTCOME_ROWS = 120;

const SOURCE_KEYS: Record<string, string> = {
  smart: "cleanup.r3.source.smart",
  app_uninstall: "cleanup.r3.source.appUninstall",
  app_related_files: "cleanup.r3.source.appRelated",
  leftovers: "cleanup.r3.source.leftovers",
  large_files: "cleanup.r3.source.largeFiles",
  duplicates: "cleanup.r3.source.duplicates",
  quarantine_purge: "cleanup.r3.source.quarantinePurge",
  trash_purge: "cleanup.r3.source.trashPurge",
};

function reasonText(
  t: (key: string, fallback?: string) => string,
  locale: string,
  reason: string | null,
  code: string | null
): string {
  if (code) {
    const byCode = t(`cleanup.r3.code.${code}`, "");
    if (byCode) return byCode;
  }
  if (!reason) return "";
  const byKey = t(reason, "");
  if (byKey) return byKey;
  return localizeBackendText(reason, locale);
}

export function FilePlanDialog() {
  const { t, locale } = useI18n();
  const open = useCleanupR3((s) => s.filePlanOpen);
  const plan = useCleanupR3((s) => s.filePlan);
  const busy = useCleanupR3((s) => s.filePlanBusy);
  const error = useCleanupR3((s) => s.filePlanError);
  const executing = useCleanupR3((s) => s.filePlanExecuting);
  const result = useCleanupR3((s) => s.filePlanResult);
  const cancelRequested = useCleanupR3((s) => s.filePlanCancelRequested);
  const confirm = useCleanupR3((s) => s.confirmFilePlan);
  const close = useCleanupR3((s) => s.closeFilePlan);
  const cancelExecution = useCleanupR3((s) => s.cancelFilePlanExecution);
  const retryResult = useCleanupR3((s) => s.retryFilePlanResult);
  const unknown = useCleanupR3((s) => s.filePlanUnknown);
  const [acknowledged, setAcknowledged] = useState(false);

  useEffect(() => {
    setAcknowledged(false);
  }, [plan?.id]);

  if (!open || !plan) return null;
  const hasIrreversible = plan.items.some((i) => i.mode === "purge");
  const quarantineBytes = plan.items
    .filter((i) => i.mode === "quarantine")
    .reduce((s, i) => s + i.allocatedBytes, 0);
  const purgeBytes = plan.items
    .filter((i) => i.mode === "purge")
    .reduce((s, i) => s + i.allocatedBytes, 0);
  const sourceLabel = SOURCE_KEYS[plan.source]
    ? t(SOURCE_KEYS[plan.source])
    : plan.source;

  const quarantineItems = plan.items.filter((i) => i.mode === "quarantine");
  const purgeItems = plan.items.filter((i) => i.mode === "purge");

  const footer = result ? (
    <Button kind="primary" onClick={close} data-autofocus>
      {t("cleanup.r3.dialog.done")}
    </Button>
  ) : unknown ? (
    <>
      <Button kind="default" onClick={close}>
        {t("cleanup.close")}
      </Button>
      <Button
        kind="default"
        onClick={() => {
          close();
          window.history.pushState(null, "", "/cleanup/history");
          window.dispatchEvent(new PopStateEvent("popstate"));
        }}
      >
        {t("cleanup.r8.history.details")}
      </Button>
      <Button kind="primary" onClick={() => void retryResult()}>
        {t("cleanup.r8.rec.retry")}
      </Button>
    </>
  ) : executing ? (
    <>
      <Button
        kind="danger"
        busy={cancelRequested}
        disabled={cancelRequested}
        data-autofocus
        onClick={() => void cancelExecution()}
      >
        {t("cleanup.r3.dialog.cancelExecution")}
      </Button>
      <Button kind="default" disabled>
        {t("cleanup.r3.dialog.executing")}
      </Button>
    </>
  ) : (
    <>
      <Button kind="default" onClick={close} disabled={busy} data-autofocus>
        {t("cleanup.close")}
      </Button>
      <Button
        kind={hasIrreversible ? "danger" : "primary"}
        busy={busy}
        disabled={hasIrreversible && !acknowledged}
        onClick={() => void confirm()}
      >
        {hasIrreversible
          ? t("cleanup.r3.dialog.confirmPurge")
          : t("cleanup.r3.dialog.confirmQuarantine")}
      </Button>
    </>
  );

  return (
    <Dialog
      open={open}
      title={localizeBackendText(plan.title, locale)}
      onClose={close}
      footer={footer}
      wide
      locked={executing}
      focusKey={result ? "result" : executing ? "executing" : "confirm"}
    >
      <div className="flex flex-col gap-3">
        <div className="flex flex-wrap items-center gap-2 text-xs text-text-secondary">
          <Tag tone={hasIrreversible ? "bad" : "warn"}>{sourceLabel}</Tag>
          <span>{t("cleanup.r3.dialog.items", { n: plan.items.length })}</span>
        </div>

        {plan.notes.length > 0 && (
          <Notice tone={hasIrreversible ? "bad" : "neutral"}>
            <ul className="list-disc space-y-0.5 pl-4">
              {plan.notes.map((n, i) => (
                <li key={i}>{localizeBackendText(n, locale)}</li>
              ))}
            </ul>
          </Notice>
        )}

        {error && result === null && (
          <Notice tone="bad">
            {t(`cleanup.error.${error.code}`, "") ||
              localizeBackendText(error.message, locale)}
            {error.message && t(`cleanup.error.${error.code}`, "") ? (
              <div className="mt-0.5 text-xs opacity-80">
                {localizeBackendText(error.message, locale)}
              </div>
            ) : null}
          </Notice>
        )}

        {!result && (
          <>
            <div className="grid grid-cols-2 gap-2 sm:grid-cols-3">
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.r3.dialog.selectedItems")}
                </div>
                <div className="text-base font-semibold tabular-nums">
                  {plan.totals.items}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.r3.dialog.toQuarantine")}
                </div>
                <div className="text-base font-semibold tabular-nums">
                  {formatBytes(quarantineBytes)}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.r3.dialog.notFreedYet")}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.r3.dialog.permanentDelete")}
                </div>
                <div className="text-base font-semibold tabular-nums">
                  {formatBytes(purgeBytes)}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.r3.dialog.freedAfterPurge")}
                </div>
              </div>
            </div>

            {quarantineItems.length > 0 && (
              <div>
                <div className="mb-1 flex items-center gap-1.5 text-[13px] font-semibold">
                  <AlertTriangle
                    className="size-3.5 text-warning"
                    aria-hidden="true"
                  />
                  {t("cleanup.r3.dialog.quarantineGroup", {
                    n: quarantineItems.length,
                  })}
                </div>
                <ul className="max-h-[220px] divide-y divide-border overflow-y-auto rounded-lg border border-border bg-card">
                  {quarantineItems.slice(0, MAX_DIALOG_ROWS).map((item) => (
                    <li
                      key={item.id}
                      className="flex items-start gap-2 px-3 py-1.5"
                    >
                      <div className="min-w-0 flex-1">
                        <div
                          className="truncate text-[13px] font-medium"
                          title={item.title}
                        >
                          {item.title}
                          {item.groupId ? (
                            <span className="ml-1.5 text-[11px] text-text-muted">
                              {t("cleanup.r3.dialog.groupHint")}
                            </span>
                          ) : null}
                        </div>
                        <div
                          className="truncate font-mono text-[11px] text-text-muted"
                          title={item.path}
                        >
                          {item.path}
                        </div>
                      </div>
                      <div className="flex flex-none items-center gap-1.5">
                        {item.tier === "A" ? (
                          <Tag tone="live">{t("cleanup.r3.tier.A")}</Tag>
                        ) : item.risk === "high" ? (
                          <Tag tone="warn">{t("cleanup.r3.risk.high")}</Tag>
                        ) : null}
                        <span className="text-xs tabular-nums text-text-secondary">
                          {formatBytes(item.allocatedBytes)}
                        </span>
                      </div>
                    </li>
                  ))}
                  {quarantineItems.length > MAX_DIALOG_ROWS && (
                    <li className="px-3 py-1.5 text-[11px] text-text-muted">
                      {t("cleanup.r3.dialog.moreItems", {
                        n: quarantineItems.length - MAX_DIALOG_ROWS,
                      })}
                    </li>
                  )}
                </ul>
                <p className="mt-1 text-[11px] text-text-muted">
                  {t("cleanup.r3.dialog.quarantineExplain")}
                </p>
              </div>
            )}

            {purgeItems.length > 0 && (
              <div>
                <div className="mb-1 flex items-center gap-1.5 text-[13px] font-semibold text-error">
                  <AlertTriangle className="size-3.5" aria-hidden="true" />
                  {t("cleanup.r3.dialog.purgeGroup", { n: purgeItems.length })}
                </div>
                <ul className="max-h-[180px] divide-y divide-border overflow-y-auto rounded-lg border border-border bg-card">
                  {purgeItems.slice(0, MAX_DIALOG_ROWS).map((item) => (
                    <li
                      key={item.id}
                      className="flex items-start gap-2 px-3 py-1.5"
                    >
                      <div className="min-w-0 flex-1">
                        <div
                          className="truncate text-[13px] font-medium"
                          title={item.title}
                        >
                          {item.title}
                        </div>
                        <div
                          className="truncate font-mono text-[11px] text-text-muted"
                          title={item.path}
                        >
                          {item.path}
                        </div>
                      </div>
                      <span className="text-xs tabular-nums text-text-secondary">
                        {formatBytes(item.allocatedBytes)}
                      </span>
                    </li>
                  ))}
                  {purgeItems.length > MAX_DIALOG_ROWS && (
                    <li className="px-3 py-1.5 text-[11px] text-text-muted">
                      {t("cleanup.r3.dialog.moreItems", {
                        n: purgeItems.length - MAX_DIALOG_ROWS,
                      })}
                    </li>
                  )}
                </ul>
                <label className="mt-2 flex cursor-pointer items-start gap-2 rounded-lg border border-error/40 bg-error/5 px-3 py-2 text-[13px]">
                  <input
                    type="checkbox"
                    className="mt-0.5 size-4 accent-[var(--color-error)]"
                    checked={acknowledged}
                    onChange={(e) => setAcknowledged(e.target.checked)}
                  />
                  <span>{t("cleanup.r3.dialog.purgeAcknowledge")}</span>
                </label>
              </div>
            )}
          </>
        )}

        {unknown && !result && (
          <Notice
            tone="warn"
            action={
              <Button
                kind="default"
                onClick={() => {
                  close();
                  void useCleanupScan.getState().startFullScan();
                }}
              >
                {t("cleanup.r8.rescan")}
              </Button>
            }
          >
            <div className="flex items-start gap-2">
              <HelpCircle className="mt-0.5 size-4 flex-none" aria-hidden />
              <div>
                <div className="font-medium">
                  {t("cleanup.r3.dialog.resultUnknown", "暂时无法确认清理结果")}
                </div>
                <div className="mt-0.5 text-xs">
                  {t(
                    "cleanup.r3.dialog.resultUnknownHint",
                    "操作可能已经执行。请重新获取结果或查看清理历史，不要重复执行。"
                  )}
                </div>
                {error?.message ? (
                  <div className="mt-1 text-xs opacity-80">
                    {localizeBackendText(error.message, locale)}
                  </div>
                ) : null}
              </div>
            </div>
          </Notice>
        )}

        {executing && !result && (
          <Notice
            tone="warn"
            action={<span className="spinner" aria-hidden="true" />}
          >
            {cancelRequested
              ? t("cleanup.r3.dialog.cancelRequested")
              : t("cleanup.r3.dialog.executingHint")}
          </Notice>
        )}

        {result &&
          (() => {
            const nothingDone =
              result.totals.completed + result.totals.partiallyCompleted ===
                0 &&
              result.totals.failed === 0 &&
              (result.totals.skipped > 0 || result.totals.blocked > 0);
            return (
              <div className="flex flex-col gap-2">
                <div
                  className={cn(
                    "flex items-center gap-2 rounded-lg px-3 py-2 text-[13px] font-medium",
                    result.status === "completed" &&
                      "bg-success-soft text-success",
                    (result.status === "partially_completed" ||
                      result.status === "cancelled") &&
                      "bg-warning-soft text-warning",
                    result.status === "failed" && "bg-error-soft text-error"
                  )}
                >
                  {result.status === "completed" ? (
                    <CheckCircle2 className="size-4" aria-hidden="true" />
                  ) : (
                    <XCircle className="size-4" aria-hidden="true" />
                  )}
                  {nothingDone
                    ? t("cleanup.outcome.skipped")
                    : t(
                        `cleanup.r3.planStatus.${result.status}`,
                        result.status
                      )}
                  <span className="ml-auto font-normal text-text-secondary tabular-nums">
                    {t("cleanup.r3.result.completedCount", {
                      done:
                        result.totals.completed +
                        result.totals.partiallyCompleted,
                      total: result.totals.items,
                    })}
                  </span>
                </div>
                {result.errorMessage && (
                  <Notice tone="bad">
                    {localizeBackendText(result.errorMessage, locale)}
                  </Notice>
                )}
                <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
                  <div className="rounded-lg border border-border bg-card px-3 py-2">
                    <div className="text-xs text-text-secondary">
                      {t("cleanup.r3.result.quarantined")}
                    </div>
                    <div className="text-base font-semibold tabular-nums">
                      {formatBytes(result.totals.quarantinedBytes)}
                    </div>
                    <div className="text-[11px] text-text-muted">
                      {t("cleanup.r3.dialog.notFreedYet")}
                    </div>
                  </div>
                  <div className="rounded-lg border border-border bg-card px-3 py-2">
                    <div className="text-xs text-text-secondary">
                      {t("cleanup.r3.result.freed")}
                    </div>
                    <div className="text-base font-semibold tabular-nums">
                      {formatBytes(result.totals.freedBytes)}
                    </div>
                    <div className="text-[11px] text-text-muted">
                      {t("cleanup.r3.result.freedHint")}
                    </div>
                  </div>
                  <div className="rounded-lg border border-border bg-card px-3 py-2">
                    <div className="text-xs text-text-secondary">
                      {t("cleanup.r3.result.skippedFailed")}
                    </div>
                    <div className="text-base font-semibold tabular-nums">
                      {result.totals.skipped + result.totals.blocked} /{" "}
                      {result.totals.failed}
                    </div>
                    <div className="text-[11px] text-text-muted">
                      {t("cleanup.r3.result.skippedFailedHint")}
                    </div>
                  </div>
                  <div className="rounded-lg border border-border bg-card px-3 py-2">
                    <div className="text-xs text-text-secondary">
                      {t("cleanup.r3.result.volumeDelta")}
                    </div>
                    <div className="text-base font-semibold tabular-nums">
                      {result.observedVolumeDeltaBytes === null
                        ? "—"
                        : `${result.observedVolumeDeltaBytes >= 0 ? "+" : ""}${formatBytes(
                            Math.abs(result.observedVolumeDeltaBytes)
                          )}`}
                    </div>
                    <div className="text-[11px] text-text-muted">
                      {t("cleanup.r3.result.volumeDeltaHint")}
                    </div>
                  </div>
                </div>
                {result.historyError && (
                  <Notice tone="bad">
                    {localizeBackendText(result.historyError, locale)}
                  </Notice>
                )}
                <ul className="max-h-[260px] divide-y divide-border overflow-y-auto rounded-lg border border-border bg-card">
                  {result.outcomes.slice(0, MAX_OUTCOME_ROWS).map((o) => (
                    <li
                      key={o.seq}
                      className="flex items-start gap-2 px-3 py-2"
                    >
                      <Tag tone={outcomeTone(o.status)}>
                        {t(outcomeLabelKey(o.status), o.status)}
                      </Tag>
                      <div className="min-w-0 flex-1">
                        <div
                          className="truncate text-[13px] font-medium"
                          title={o.title}
                        >
                          {o.title}
                        </div>
                        <div
                          className="truncate font-mono text-[11px] text-text-muted"
                          title={o.path}
                        >
                          {o.path}
                        </div>
                        {(o.reasonCode || o.reason) && (
                          <div className="mt-0.5 text-[11px] text-text-secondary">
                            {reasonText(t, locale, o.reason, o.reasonCode)}
                          </div>
                        )}
                      </div>
                      <div className="flex-none text-right text-xs tabular-nums text-text-secondary">
                        {o.quarantinedBytes > 0 && (
                          <div>
                            {t("cleanup.r3.result.qShort", {
                              size: formatBytes(o.quarantinedBytes),
                            })}
                          </div>
                        )}
                        {o.freedBytes > 0 && (
                          <div className="text-success">
                            {t("cleanup.r3.result.fShort", {
                              size: formatBytes(o.freedBytes),
                            })}
                          </div>
                        )}
                      </div>
                    </li>
                  ))}
                  {result.outcomes.length > MAX_OUTCOME_ROWS && (
                    <li className="px-3 py-2 text-[11px] text-text-muted">
                      {t("cleanup.r3.dialog.moreOutcomes", {
                        n: result.outcomes.length - MAX_OUTCOME_ROWS,
                      })}
                    </li>
                  )}
                </ul>
                {result.totals.quarantinedBytes > 0 && (
                  <p className="text-[11px] text-text-muted">
                    {t("cleanup.r3.result.quarantineNext")}
                  </p>
                )}
              </div>
            );
          })()}
      </div>
    </Dialog>
  );
}

export function planSourceLabel(
  t: (key: string) => string,
  source: string
): string {
  const key = SOURCE_KEYS[source];
  return key ? t(key) : source;
}

export function PlanMiniSummary({ plan }: { plan: FilePlanView }) {
  const { t } = useI18n();
  return (
    <span className="text-xs tabular-nums text-text-secondary">
      {t("cleanup.r3.dialog.items", { n: plan.items.length })} ·{" "}
      {formatBytes(plan.totals.allocatedBytes)}
    </span>
  );
}
