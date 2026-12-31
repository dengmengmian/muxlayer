import { useEffect } from "react";
import { CheckCircle2, Clock, HelpCircle, XCircle } from "lucide-react";
import { Button, Inspector, InspectorSection, Tag } from "@/components/ui";
import {
  CleanupPageShell,
  DetailRow,
  EmptyState,
  IconBadge,
  PageHeader,
} from "@/components/cleanup/r8";
import {
  formatBytes,
  formatIso,
  historyDisplayStatus,
  historyItemBreakdown,
  localizeBackendText,
  outcomeLabelKey,
  outcomeTone,
} from "@/lib/cleanupFormat";
import { historyKindKey } from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import { cn } from "@/lib/utils";

export function HistoryPage() {
  const { t, locale } = useI18n();
  const history = useCleanup((s) => s.history);
  const loading = useCleanup((s) => s.historyLoading);
  const error = useCleanup((s) => s.historyError);
  const detail = useCleanup((s) => s.historyDetail);
  const detailId = useCleanup((s) => s.historyDetailId);
  const detailLoading = useCleanup((s) => s.historyDetailLoading);
  const loadHistory = useCleanup((s) => s.loadHistory);
  const loadDetail = useCleanup((s) => s.loadHistoryDetail);

  useEffect(() => {
    void loadHistory();
  }, [loadHistory]);

  const reasonText = (code: string | null, raw: string | null | undefined) => {
    if (code) {
      const r3 = t(`cleanup.r3.code.${code}`, "");
      if (r3) return r3;
      const known = t(`cleanup.reason.${code}`, "");
      if (known) return known;
    }
    if (raw) {
      const byKey = t(raw, "");
      if (byKey) return byKey;
    }
    return raw ? localizeBackendText(raw, locale) : "";
  };

  const breakdown = detail
    ? historyItemBreakdown(detail.summary, detail.items)
    : null;
  const selectedSummary = detail?.summary ?? null;
  const selectedStatus = selectedSummary
    ? historyDisplayStatus(
        selectedSummary.status,
        selectedSummary.itemsCompleted,
        selectedSummary.itemsSkipped,
        selectedSummary.itemsFailed
      )
    : null;

  const outcomeIcon = (status: string) => {
    const tone = outcomeTone(status);
    if (tone === "live") return CheckCircle2;
    if (tone === "bad") return XCircle;
    return HelpCircle;
  };

  return (
    <CleanupPageShell>
      <PageHeader
        title={t("cleanup.r8.history.title")}
        actions={
          <Button
            kind="default"
            busy={loading}
            onClick={() => void loadHistory()}
          >
            {t("cleanup.history.reload")}
          </Button>
        }
      />

      {error ? (
        <div className="cleanup-notice" role="alert">
          {localizeBackendText(error, locale)}
        </div>
      ) : null}

      {loading && history.length === 0 ? (
        <div className="cleanup-panel flex items-center gap-2 px-4 py-10 text-sm text-text-secondary">
          <span className="spinner" aria-hidden />
          {t("cleanup.scanning")}
        </div>
      ) : null}

      {!loading && history.length === 0 && !error ? (
        <EmptyState
          icon={Clock}
          title={t("cleanup.history.empty")}
          description={t("cleanup.r8.history.emptyDesc")}
        />
      ) : null}

      {history.length > 0 ? (
        <div className="cleanup-panel">
          {history.map((row) => {
            const st = historyDisplayStatus(
              row.status,
              row.itemsCompleted,
              row.itemsSkipped,
              row.itemsFailed
            );
            const active = detailId === row.id;
            const Icon =
              st.tone === "live"
                ? CheckCircle2
                : st.tone === "bad"
                  ? XCircle
                  : st.tone === "warn"
                    ? HelpCircle
                    : Clock;
            return (
              <button
                key={row.id}
                type="button"
                className={cn("cleanup-row", active && "!bg-selected")}
                data-clickable="true"
                onClick={() => void loadDetail(active ? null : row.id)}
              >
                <IconBadge
                  icon={Icon}
                  tone={
                    st.tone === "live"
                      ? "green"
                      : st.tone === "bad"
                        ? "red"
                        : st.tone === "warn"
                          ? "amber"
                          : "neutral"
                  }
                />
                <span className="min-w-0 flex-1 text-left">
                  <span className="block truncate text-[13px] font-semibold">
                    {t(historyKindKey(row.kind), row.kind)}
                  </span>
                  <span className="mt-0.5 block text-[11px] text-text-secondary">
                    {formatIso(row.startedAt, locale)} ·{" "}
                    {t("cleanup.r8.history.itemCount", {
                      n: row.itemsTotal,
                    })}
                  </span>
                </span>
                <Tag tone={st.tone}>{t(st.key, row.status)}</Tag>
                <span className="cleanup-num w-[150px]">
                  {row.freedBytes > 0 ? (
                    <span className="block text-[13px] font-semibold">
                      {t("cleanup.r8.history.freed", {
                        size: formatBytes(row.freedBytes),
                      })}
                    </span>
                  ) : null}
                  {row.quarantinedBytes > 0 ? (
                    <span className="block text-[11px] text-text-secondary">
                      {t("cleanup.r8.history.quarantinedShort", {
                        size: formatBytes(row.quarantinedBytes),
                      })}
                    </span>
                  ) : null}
                  {row.freedBytes === 0 && row.quarantinedBytes === 0 ? (
                    <span className="block text-[11px] text-text-muted">
                      {t("cleanup.r8.history.itemCount", {
                        n: row.itemsCompleted,
                      })}
                    </span>
                  ) : null}
                </span>
              </button>
            );
          })}
        </div>
      ) : null}

      {detailId ? (
        <Inspector
          title={
            detail
              ? t(historyKindKey(detail.summary.kind), detail.summary.kind)
              : t("cleanup.r8.history.details")
          }
          subtitle={detail ? formatIso(detail.summary.startedAt, locale) : ""}
          onClose={() => void loadDetail(null)}
        >
          {detailLoading && !detail ? (
            <div className="flex items-center gap-2 px-5 py-6 text-xs text-text-secondary">
              <span className="spinner" aria-hidden />
            </div>
          ) : null}
          {detail && breakdown && selectedStatus ? (
            <>
              <InspectorSection>
                <div className="flex flex-wrap items-center gap-2">
                  <Tag tone={selectedStatus.tone}>
                    {t(selectedStatus.key, detail.summary.status)}
                  </Tag>
                  <span className="text-xs text-text-secondary">
                    {t("cleanup.r8.history.itemCount", {
                      n: detail.summary.itemsTotal,
                    })}
                  </span>
                </div>
                <div className="mt-2 grid grid-cols-2 gap-3">
                  <div>
                    <div className="text-[11px] text-text-secondary">
                      {t("cleanup.r8.history.colFreed")}
                    </div>
                    <div className="text-[20px] font-semibold tabular-nums">
                      {formatBytes(detail.summary.freedBytes)}
                    </div>
                  </div>
                  <div>
                    <div className="text-[11px] text-text-secondary">
                      {t("cleanup.r8.history.colQuarantine")}
                    </div>
                    <div className="text-[20px] font-semibold tabular-nums">
                      {formatBytes(detail.summary.quarantinedBytes)}
                    </div>
                    <div className="text-[11px] text-text-muted">
                      {t("cleanup.r8.notFreedYet")}
                    </div>
                  </div>
                </div>
              </InspectorSection>

              <InspectorSection>
                <DetailRow
                  label={t("cleanup.r8.history.succeeded")}
                  value={breakdown.completed + breakdown.partial}
                />
                <DetailRow
                  label={t("cleanup.r8.history.skipped")}
                  value={
                    breakdown.skipped +
                    breakdown.cancelled +
                    breakdown.interrupted
                  }
                />
                <DetailRow
                  label={t("cleanup.r8.history.failed")}
                  value={breakdown.failed}
                />
                {detail.summary.summary ? (
                  <DetailRow
                    label={t("cleanup.r8.details")}
                    value={localizeBackendText(detail.summary.summary, locale)}
                  />
                ) : null}
              </InspectorSection>

              <InspectorSection title={t("cleanup.r8.history.recoverable")}>
                {detail.items.length === 0 ? (
                  <div className="text-xs text-text-secondary">
                    {t("cleanup.r8.noActionNow")}
                  </div>
                ) : (
                  <ul className="space-y-2">
                    {detail.items.slice(0, 200).map((item) => {
                      const Icon = outcomeIcon(item.status);
                      return (
                        <li
                          key={item.seq}
                          className="rounded-md border border-border px-2.5 py-2 text-xs"
                        >
                          <div className="flex items-start gap-2">
                            <Icon
                              className="mt-0.5 size-3.5 flex-none text-text-muted"
                              aria-hidden
                            />
                            <div className="min-w-0 flex-1">
                              <div className="flex items-center justify-between gap-2">
                                <span className="truncate font-medium">
                                  {item.projectName || t("cleanup.unknown")}
                                </span>
                                <Tag tone={outcomeTone(item.status)}>
                                  {t(outcomeLabelKey(item.status), item.status)}
                                </Tag>
                              </div>
                              <div className="mt-0.5 truncate text-[11px] text-text-secondary">
                                {item.path
                                  .split("/")
                                  .filter(Boolean)
                                  .slice(-2)
                                  .join("/")}
                              </div>
                              {(item.freedBytes > 0 ||
                                item.quarantinedBytes > 0) && (
                                <div className="mt-0.5 flex flex-wrap gap-x-3 text-[11px] text-text-secondary tabular-nums">
                                  {item.freedBytes > 0 ? (
                                    <span>
                                      {t("cleanup.r8.history.freed", {
                                        size: formatBytes(item.freedBytes),
                                      })}
                                    </span>
                                  ) : null}
                                  {item.quarantinedBytes > 0 ? (
                                    <span>
                                      {t(
                                        "cleanup.r8.history.quarantinedShort",
                                        {
                                          size: formatBytes(
                                            item.quarantinedBytes
                                          ),
                                        }
                                      )}
                                    </span>
                                  ) : null}
                                </div>
                              )}
                              {(item.reason || item.reasonCode) &&
                              outcomeTone(item.status) !== "live" ? (
                                <div className="mt-1 text-[11px] text-text-secondary">
                                  {reasonText(item.reasonCode, item.reason)}
                                </div>
                              ) : null}
                            </div>
                          </div>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </InspectorSection>

              <InspectorSection>
                <Button
                  kind="default"
                  onClick={() => {
                    void loadDetail(null);
                  }}
                >
                  {t("cleanup.close")}
                </Button>
              </InspectorSection>
            </>
          ) : null}
        </Inspector>
      ) : null}
    </CleanupPageShell>
  );
}

export default HistoryPage;
