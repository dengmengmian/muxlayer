import { useEffect } from "react";
import { RefreshCw } from "lucide-react";
import {
  Button,
  Inspector,
  InspectorSection,
  Loading,
  Notice,
  Tag,
} from "@/components/ui";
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
  const reasonText = (code: string | null, raw: string | null | undefined) => {
    if (code) {
      const r3 = t(`cleanup.r3.code.${code}`, "");
      if (r3) return r3;
      return t(
        `cleanup.reason.${code}`,
        localizeBackendText(raw ?? code, locale)
      );
    }
    if (raw) {
      const byKey = t(raw, "");
      if (byKey) return byKey;
    }
    return raw ? localizeBackendText(raw, locale) : "";
  };

  useEffect(() => {
    void loadHistory();
  }, [loadHistory]);

  const breakdown = detail
    ? historyItemBreakdown(detail.summary, detail.items)
    : null;

  return (
    <div className="flex min-h-0 flex-1">
      <div className="flex min-w-0 flex-1 flex-col">
        <div className="min-h-0 flex-1 overflow-y-auto px-5">
          <div className="mx-auto max-w-[1320px] pb-6 pt-4">
            <div className="flex flex-wrap items-start justify-between gap-2">
              <div>
                <h2 className="text-[17px] font-semibold">
                  {t("cleanup.history.title")}
                </h2>
                <p className="mt-0.5 text-xs text-text-secondary">
                  {t("cleanup.history.subtitle")}
                </p>
              </div>
              <Button
                kind="default"
                busy={loading}
                onClick={() => void loadHistory()}
              >
                <RefreshCw className="size-3.5" />
                {t("cleanup.history.reload")}
              </Button>
            </div>
            {error && (
              <div className="mt-3">
                <Notice tone="bad">{localizeBackendText(error, locale)}</Notice>
              </div>
            )}
            {loading && history.length === 0 && <Loading />}
            {!loading && history.length === 0 && !error && (
              <div className="mt-8 flex flex-col items-center gap-2 rounded-lg border border-border bg-card px-6 py-10 text-center">
                <h3 className="text-sm font-semibold">
                  {t("cleanup.history.empty")}
                </h3>
                <p className="text-xs text-text-secondary">
                  {t("cleanup.history.empty_desc")}
                </p>
              </div>
            )}
            {history.length > 0 && (
              <div className="mt-3 overflow-x-auto rounded-lg border border-border bg-card">
                <table className="w-full min-w-[680px] border-collapse text-sm">
                  <thead>
                    <tr className="border-b border-border bg-card-secondary text-xs text-text-secondary">
                      <th className="px-3 py-2 text-left font-medium">
                        {t("cleanup.history.col.time")}
                      </th>
                      <th className="px-2 py-2 text-left font-medium">
                        {t("cleanup.history.col.status")}
                      </th>
                      <th className="px-2 py-2 text-right font-medium">
                        {t("cleanup.history.col.items")}
                      </th>
                      <th className="px-2 py-2 text-right font-medium">
                        {t("cleanup.history.col.freed")}
                      </th>
                      <th className="px-2 py-2 text-right font-medium">
                        {t("cleanup.r3.history.col.quarantined")}
                      </th>
                      <th className="px-2 py-2 text-right font-medium">
                        {t("cleanup.history.col.delta")}
                      </th>
                      <th className="px-3 py-2 text-left font-medium">
                        {t("cleanup.history.col.skipped")}
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {history.map((row) => {
                      const delta = row.observedVolumeDeltaBytes;
                      return (
                        <tr
                          key={row.id}
                          onClick={() => void loadDetail(row.id)}
                          className={cn(
                            "cursor-pointer border-b border-border last:border-b-0 hover:bg-hover/60",
                            detailId === row.id && "bg-selected/60"
                          )}
                        >
                          <td className="whitespace-nowrap px-3 py-2.5 text-xs">
                            <button
                              type="button"
                              className="text-left hover:underline"
                              aria-label={`${formatIso(row.startedAt, locale)} · ${t(
                                historyKindKey(row.kind),
                                t(
                                  `cleanup.history.detail.kind.${row.kind}`,
                                  row.kind
                                )
                              )} · ${t("cleanup.history.view_details")}`}
                              onClick={(event) => {
                                event.stopPropagation();
                                void loadDetail(row.id);
                              }}
                            >
                              {formatIso(row.startedAt, locale)}
                              <div className="text-text-muted">
                                {t(
                                  historyKindKey(row.kind),
                                  t(
                                    `cleanup.history.detail.kind.${row.kind}`,
                                    row.kind
                                  )
                                )}
                              </div>
                            </button>
                          </td>
                          <td className="px-2 py-2.5">
                            <span
                              title={t(
                                historyDisplayStatus(
                                  row.status,
                                  row.itemsCompleted,
                                  row.itemsSkipped,
                                  row.itemsFailed
                                ).key
                              )}
                            >
                              <Tag
                                tone={
                                  historyDisplayStatus(
                                    row.status,
                                    row.itemsCompleted,
                                    row.itemsSkipped,
                                    row.itemsFailed
                                  ).tone
                                }
                              >
                                {t(
                                  historyDisplayStatus(
                                    row.status,
                                    row.itemsCompleted,
                                    row.itemsSkipped,
                                    row.itemsFailed
                                  ).key
                                )}
                              </Tag>
                            </span>
                          </td>
                          <td className="whitespace-nowrap px-2 py-2.5 text-right text-xs tabular-nums">
                            {row.itemsTotal}
                          </td>
                          <td className="whitespace-nowrap px-2 py-2.5 text-right tabular-nums">
                            {formatBytes(row.freedBytes)}
                          </td>
                          <td className="whitespace-nowrap px-2 py-2.5 text-right tabular-nums">
                            {row.quarantinedBytes > 0
                              ? formatBytes(row.quarantinedBytes)
                              : "—"}
                          </td>
                          <td className="whitespace-nowrap px-2 py-2.5 text-right tabular-nums text-text-secondary">
                            {delta === null
                              ? "—"
                              : `${delta >= 0 ? "+" : "−"}${formatBytes(Math.abs(delta))}`}
                          </td>
                          <td className="whitespace-nowrap px-3 py-2.5 text-xs text-text-secondary">
                            {row.itemsSkipped} / {row.itemsFailed}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      </div>

      {detailId && (
        <Inspector
          title={t("cleanup.history.detail.title")}
          subtitle={
            detail ? formatIso(detail.summary.startedAt, locale) : detailId
          }
          onClose={() => void loadDetail(null)}
        >
          {detailLoading && <Loading />}
          {!detailLoading && !detail && (
            <div className="px-5 py-4">
              <Notice tone="warn">
                {t("cleanup.history.detail.config_unavailable")}
              </Notice>
            </div>
          )}
          {detail && (
            <>
              <InspectorSection title={t("cleanup.history.col.status")}>
                <div className="flex flex-wrap items-center gap-2">
                  <span
                    title={t(
                      historyDisplayStatus(
                        detail.summary.status,
                        detail.summary.itemsCompleted,
                        detail.summary.itemsSkipped,
                        detail.summary.itemsFailed
                      ).key
                    )}
                  >
                    <Tag
                      tone={
                        historyDisplayStatus(
                          detail.summary.status,
                          detail.summary.itemsCompleted,
                          detail.summary.itemsSkipped,
                          detail.summary.itemsFailed
                        ).tone
                      }
                    >
                      {t(
                        historyDisplayStatus(
                          detail.summary.status,
                          detail.summary.itemsCompleted,
                          detail.summary.itemsSkipped,
                          detail.summary.itemsFailed
                        ).key
                      )}
                    </Tag>
                  </span>
                  <span className="text-xs text-text-secondary">
                    {t(
                      historyKindKey(detail.summary.kind),
                      t(
                        `cleanup.history.detail.kind.${detail.summary.kind}`,
                        detail.summary.kind
                      )
                    )}
                  </span>
                </div>
                <dl className="grid grid-cols-[130px_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-xs">
                  <dt className="text-text-secondary">
                    {t("cleanup.history.detail.started")}
                  </dt>
                  <dd>{formatIso(detail.summary.startedAt, locale)}</dd>
                  <dt className="text-text-secondary">
                    {t("cleanup.history.detail.finished")}
                  </dt>
                  <dd>{formatIso(detail.summary.finishedAt, locale)}</dd>
                  <dt className="text-text-secondary">
                    {t("cleanup.history.detail.total_items")}
                  </dt>
                  <dd className="tabular-nums">{detail.summary.itemsTotal}</dd>
                  <dt className="text-text-secondary">
                    {t("cleanup.history.detail.completed")}
                  </dt>
                  <dd className="tabular-nums">{breakdown?.completed ?? 0}</dd>
                  {breakdown && breakdown.partial > 0 && (
                    <>
                      <dt className="text-text-secondary">
                        {t("cleanup.history.detail.partially_completed")}
                      </dt>
                      <dd className="tabular-nums">{breakdown.partial}</dd>
                    </>
                  )}
                  <dt className="text-text-secondary">
                    {t("cleanup.history.detail.skipped_items")}
                  </dt>
                  <dd className="tabular-nums">{breakdown?.skipped ?? 0}</dd>
                  {breakdown && breakdown.cancelled > 0 && (
                    <>
                      <dt className="text-text-secondary">
                        {t("cleanup.history.detail.cancelled_items")}
                      </dt>
                      <dd className="tabular-nums">{breakdown.cancelled}</dd>
                    </>
                  )}
                  <dt className="text-text-secondary">
                    {t("cleanup.history.detail.failed_items")}
                  </dt>
                  <dd className="tabular-nums">{breakdown?.failed ?? 0}</dd>
                  {breakdown && breakdown.interrupted > 0 && (
                    <>
                      <dt className="text-text-secondary">
                        {t("cleanup.history.detail.interrupted_items")}
                      </dt>
                      <dd className="tabular-nums">{breakdown.interrupted}</dd>
                    </>
                  )}
                  <dt className="text-text-secondary">
                    {t("cleanup.history.detail.freed_bytes")}
                  </dt>
                  <dd className="tabular-nums">
                    {formatBytes(detail.summary.freedBytes)}
                  </dd>
                  <dt className="text-text-secondary">
                    {t("cleanup.r3.history.col.quarantined")}
                  </dt>
                  <dd className="tabular-nums">
                    {formatBytes(detail.summary.quarantinedBytes)}
                  </dd>
                  <dt className="text-text-secondary">
                    {t("cleanup.history.detail.observed")}
                  </dt>
                  <dd className="tabular-nums">
                    {detail.summary.observedVolumeDeltaBytes === null
                      ? "—"
                      : `${detail.summary.observedVolumeDeltaBytes >= 0 ? "+" : "−"}${formatBytes(Math.abs(detail.summary.observedVolumeDeltaBytes))}`}
                  </dd>
                  {detail.summary.hardlinkSharedBytes > 0 && (
                    <>
                      <dt className="text-text-secondary">
                        {t("cleanup.history.detail.hardlink")}
                      </dt>
                      <dd className="tabular-nums">
                        {formatBytes(detail.summary.hardlinkSharedBytes)}
                      </dd>
                    </>
                  )}
                </dl>
                <p className="text-[11px] text-text-muted">
                  {t("cleanup.history.detail.note")}
                </p>
              </InspectorSection>
              <InspectorSection title={t("cleanup.history.col.items")}>
                {detail.items.length === 0 ? (
                  <span className="text-xs text-text-muted">
                    {t("cleanup.history.detail.no_items")}
                  </span>
                ) : (
                  <div className="flex flex-col gap-2">
                    {detail.items.map((item) => (
                      <div
                        key={item.seq}
                        className="rounded-md border border-border bg-card-secondary px-2.5 py-2 text-xs"
                      >
                        <div className="flex items-start gap-2">
                          <Tag tone={outcomeTone(item.status)}>
                            {t(outcomeLabelKey(item.status))}
                          </Tag>
                          <span className="min-w-0 flex-1 font-medium">
                            {item.projectName}
                            <span className="ml-1 font-normal text-text-muted">
                              {item.profileLabel}
                            </span>
                          </span>
                          <span className="flex-none text-right tabular-nums">
                            {item.freedBytes > 0 && (
                              <div>{formatBytes(item.freedBytes)}</div>
                            )}
                            {item.quarantinedBytes > 0 && (
                              <div className="text-[11px] text-warning">
                                {t("cleanup.r3.result.qShort", {
                                  size: formatBytes(item.quarantinedBytes),
                                })}
                              </div>
                            )}
                            {item.freedBytes === 0 &&
                              item.quarantinedBytes === 0 && (
                                <div>{formatBytes(0)}</div>
                              )}
                          </span>
                        </div>
                        <div className="mt-1 break-all font-mono text-[11px] text-text-muted">
                          {item.path}
                        </div>
                        {(item.reason || item.reasonCode) && (
                          <div className="mt-1 text-text-secondary">
                            {reasonText(item.reasonCode, item.reason)}
                          </div>
                        )}
                        {item.status === "pending" ||
                        item.status === "running" ? (
                          <div className="mt-1 text-warning">
                            {t("cleanup.history.detail.pending_items")}
                          </div>
                        ) : null}
                      </div>
                    ))}
                  </div>
                )}
              </InspectorSection>
            </>
          )}
        </Inspector>
      )}
    </div>
  );
}
