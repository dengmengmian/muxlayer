import { AlertTriangle, CheckCircle2, HelpCircle } from "lucide-react";
import { Button, Dialog, Notice } from "@/components/ui";
import { formatBytes, localizeBackendText } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useRecommendedCleanup } from "@/store/cleanupRecommended";

export function RecommendedDialog() {
  const { t, locale } = useI18n();
  const state = useRecommendedCleanup();
  if (!state.open) return null;

  const devBytes = state.devPlan?.totals.freedBytes ?? 0;
  const smartBytes = state.smartPlan?.totals.allocatedBytes ?? 0;
  const totalBytes = devBytes + smartBytes;
  const executing = state.stage === "executing";
  const done = state.stage === "done";
  const unresolved =
    done &&
    ((state.devPlan && !state.devResult) ||
      (state.smartPlan && !state.smartResult && !state.smartDeferred));
  const hasFailure =
    (state.devResult && state.devResult.status !== "completed") ||
    (state.smartResult && state.smartResult.status !== "completed") ||
    state.devError ||
    state.smartError;

  const devLabel = t("cleanup.r8.rec.direct");
  const smartLabel = t("cleanup.r8.rec.quarantine");

  const footer = executing ? (
    <Button
      kind="danger"
      disabled={state.cancelRequested}
      onClick={() => void state.cancelExecution()}
    >
      {state.cancelRequested ? t("cleanup.r8.stopping") : t("cleanup.cancel")}
    </Button>
  ) : done ? (
    <>
      {unresolved || state.smartDeferred ? (
        <Button kind="default" onClick={() => void state.retryResults()}>
          {t("cleanup.r8.rec.retry")}
        </Button>
      ) : null}
      <Button kind="primary" onClick={state.close} data-autofocus>
        {t("cleanup.r8.rec.done")}
      </Button>
    </>
  ) : (
    <>
      <Button kind="default" onClick={state.close} data-autofocus>
        {t("cleanup.cancel")}
      </Button>
      <Button
        kind={state.devPlan || state.smartPlan ? "danger" : "primary"}
        disabled={!state.devPlan && !state.smartPlan}
        onClick={() => void state.confirm()}
      >
        {t("cleanup.r8.rec.execute")}
      </Button>
    </>
  );

  return (
    <Dialog
      open={state.open}
      title={done ? t("cleanup.r8.rec.resultTitle") : t("cleanup.r8.rec.title")}
      onClose={state.close}
      footer={footer}
      locked={executing}
      focusKey={state.stage}
    >
      <div className="flex flex-col gap-3">
        {state.stage === "confirm" && (
          <>
            <p className="text-[13px] leading-relaxed text-text-secondary">
              {t("cleanup.r8.rec.body")}
            </p>
            <div className="rounded-lg border border-border">
              {state.devPlan ? (
                <div className="flex items-center justify-between gap-4 border-b border-border px-3.5 py-3">
                  <div className="min-w-0">
                    <div className="text-[13px] font-medium">{devLabel}</div>
                    <div className="mt-0.5 text-xs text-text-secondary">
                      {t("cleanup.r8.rec.onlyDirect", {
                        size: formatBytes(devBytes),
                      })}
                    </div>
                  </div>
                  <span className="cleanup-num text-[15px] font-semibold">
                    {formatBytes(devBytes)}
                  </span>
                </div>
              ) : null}
              {state.smartPlan ? (
                <div className="flex items-center justify-between gap-4 px-3.5 py-3">
                  <div className="min-w-0">
                    <div className="text-[13px] font-medium">{smartLabel}</div>
                    <div className="mt-0.5 text-xs text-text-secondary">
                      {t("cleanup.r8.notFreedYet")}
                    </div>
                  </div>
                  <span className="cleanup-num text-[15px] font-semibold">
                    {formatBytes(smartBytes)}
                  </span>
                </div>
              ) : null}
            </div>
            <div className="flex items-center justify-between rounded-lg bg-card-secondary px-3.5 py-2.5">
              <span className="text-xs text-text-secondary">
                {t("cleanup.r8.itemCount", {
                  n:
                    (state.devPlan?.totals.itemCount ?? 0) +
                    (state.smartPlan?.items.length ?? 0),
                })}
              </span>
              <span className="cleanup-num text-[15px] font-semibold">
                {formatBytes(totalBytes)}
              </span>
            </div>
            {state.devPlan ? (
              <Notice tone="warn">
                {t("cleanup.r8.rec.onlyDirect", {
                  size: formatBytes(devBytes),
                })}
              </Notice>
            ) : null}
            {state.error ? (
              <Notice tone="bad">
                {state.error.startsWith("cleanup.")
                  ? t(state.error)
                  : localizeBackendText(state.error, locale)}
              </Notice>
            ) : null}
          </>
        )}

        {executing && (
          <Notice
            tone="warn"
            action={<span className="spinner" aria-hidden="true" />}
          >
            {state.cancelRequested
              ? t("cleanup.r8.stopping")
              : t("cleanup.r3.dialog.executingHint")}
          </Notice>
        )}

        {done && (
          <>
            {state.devPlan ? (
              <div className="rounded-lg border border-border px-3.5 py-3">
                <div className="flex items-center justify-between gap-3">
                  <span className="flex items-center gap-1.5 text-[13px] font-medium">
                    {state.devResult ? (
                      <CheckCircle2
                        className="size-4 text-text-secondary"
                        aria-hidden
                      />
                    ) : (
                      <HelpCircle className="size-4 text-warning" aria-hidden />
                    )}
                    {devLabel}
                  </span>
                  {state.devResult ? (
                    <span className="cleanup-num text-[13px] font-semibold">
                      {t("cleanup.r8.history.freed", {
                        size: formatBytes(state.devResult.totals.freedBytes),
                      })}
                    </span>
                  ) : (
                    <span className="text-xs text-warning">
                      {t("cleanup.r8.rec.unknown")}
                    </span>
                  )}
                </div>
                {state.devError ? (
                  <div className="mt-1.5 text-xs text-error">
                    {localizeBackendText(state.devError, locale)}
                  </div>
                ) : null}
              </div>
            ) : null}
            {state.smartPlan ? (
              <div className="rounded-lg border border-border px-3.5 py-3">
                <div className="flex items-center justify-between gap-3">
                  <span className="flex items-center gap-1.5 text-[13px] font-medium">
                    {state.smartResult ? (
                      <CheckCircle2
                        className="size-4 text-text-secondary"
                        aria-hidden
                      />
                    ) : (
                      <HelpCircle className="size-4 text-warning" aria-hidden />
                    )}
                    {smartLabel}
                  </span>
                  {state.smartResult ? (
                    <span className="cleanup-num text-[13px] font-semibold">
                      {formatBytes(
                        state.smartResult.totals.quarantinedBytes +
                          state.smartResult.totals.freedBytes
                      )}
                    </span>
                  ) : state.smartDeferred ? (
                    <span className="text-xs text-warning">
                      {t("cleanup.r8.rec.deferred")}
                    </span>
                  ) : (
                    <span className="text-xs text-warning">
                      {t("cleanup.r8.rec.unknown")}
                    </span>
                  )}
                </div>
                {state.smartResult &&
                state.smartResult.totals.quarantinedBytes > 0 ? (
                  <div className="mt-1.5 text-xs text-text-secondary">
                    {t("cleanup.r8.notFreedYet")}
                  </div>
                ) : null}
                {state.smartError ? (
                  <div className="mt-1.5 text-xs text-error">
                    {localizeBackendText(state.smartError, locale)}
                  </div>
                ) : null}
              </div>
            ) : null}
            {hasFailure ? (
              <Notice tone="warn">
                <AlertTriangle className="mr-1 inline size-3.5 align-[-2px]" />
                {t("cleanup.r8.rec.partial")}
              </Notice>
            ) : null}
            {unresolved ? (
              <Notice tone="warn">{t("cleanup.r8.rec.unknown")}</Notice>
            ) : null}
            {state.smartDeferred && !state.smartResult ? (
              <Notice tone="warn">{t("cleanup.r8.rec.deferred")}</Notice>
            ) : null}
          </>
        )}
      </div>
    </Dialog>
  );
}
