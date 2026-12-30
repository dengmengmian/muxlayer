import { useEffect, useMemo, useState } from "react";
import { Link } from "react-router-dom";
import { Eye, RefreshCw, ShieldCheck, Sparkles, Trash2 } from "lucide-react";
import { Button, Dialog, Notice, Tag } from "@/components/ui";
import { Checkbox, ProgressBar } from "@/components/cleanup/Bits";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import { formatBytes, localizeBackendText } from "@/lib/cleanupFormat";
import { smartCategoryKey } from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { SmartItem } from "@/types/cleanupR3";

function categoryOrder(category: string): number {
  const order = [
    "app_cache",
    "browser_cache",
    "cache_generic",
    "logs",
    "crash_reports",
    "temp",
    "installers",
    "leftovers",
  ];
  const i = order.indexOf(category);
  return i < 0 ? 99 : i;
}

export function SmartCleanupPage() {
  const { t, locale } = useI18n();
  const view = useCleanupR3((s) => s.smart);
  const loading = useCleanupR3((s) => s.smartLoading);
  const error = useCleanupR3((s) => s.smartError);
  const selected = useCleanupR3((s) => s.smartSelected);
  const loadSmartView = useCleanupR3((s) => s.loadSmartView);
  const startSmartScan = useCleanupR3((s) => s.startSmartScan);
  const cancelSmartScan = useCleanupR3((s) => s.cancelSmartScan);
  const toggleSmart = useCleanupR3((s) => s.toggleSmart);
  const selectCategory = useCleanupR3((s) => s.selectSmartCategory);
  const selectRecommended = useCleanupR3((s) => s.selectSmartRecommended);
  const clearSelection = useCleanupR3((s) => s.clearSmartSelection);
  const createSmartPlan = useCleanupR3((s) => s.createSmartPlan);
  const purgeTrash = useCleanupR3((s) => s.purgeTrash);
  const busy = useCleanupR3((s) => s.filePlanBusy);
  const planError = useCleanupR3((s) => s.filePlanError);
  const [filter, setFilter] = useState("all");
  const [riskOnly, setRiskOnly] = useState("all");
  const [expanded, setExpanded] = useState<string | null>(null);
  const [trashDialog, setTrashDialog] = useState(false);
  const [trashAck, setTrashAck] = useState(false);

  useEffect(() => {
    void loadSmartView();
  }, [loadSmartView]);

  const scan = view?.scan ?? null;
  const scanning = loading || view?.job.state === "running";
  const stale = view?.stale ?? false;

  const ruleByCategory = useMemo(() => {
    const map = new Map<string, string[]>();
    for (const r of view?.rules ?? []) {
      const arr = map.get(r.category) ?? [];
      arr.push(r.id);
      map.set(r.category, arr);
    }
    return map;
  }, [view]);

  const categories = useMemo(() => {
    if (!scan) return [];
    const cats = [...scan.categories].sort(
      (a, b) => categoryOrder(a.category) - categoryOrder(b.category)
    );
    return cats.filter((c) => filter === "all" || c.category === filter);
  }, [scan, filter]);

  if (!view) {
    return (
      <div className="flex min-h-0 flex-1 items-center justify-center px-5">
        {loading ? (
          <span className="spinner" aria-hidden="true" />
        ) : (
          <p className="text-sm text-text-secondary">
            {t("cleanup.smart.loading")}
          </p>
        )}
      </div>
    );
  }

  const selectedItems = scan
    ? scan.items.filter((i) => selected.has(i.id))
    : [];
  const selectedBytes = selectedItems.reduce((s, i) => s + i.allocatedBytes, 0);
  const itemMatches = (
    item: SmartItem,
    group: "recommended" | "review" | "blocked"
  ): boolean => {
    if (riskOnly !== "all" && item.risk !== riskOnly) return false;
    if (group === "recommended")
      return (
        item.defaultSelected &&
        item.selectable &&
        !item.blocked &&
        !item.protected
      );
    if (group === "review")
      return (
        !item.defaultSelected &&
        item.selectable &&
        !item.blocked &&
        !item.protected
      );
    return item.blocked || item.protected || !item.selectable;
  };

  const renderItem = (item: SmartItem) => {
    const checked = selected.has(item.id);
    const canCheck = item.selectable && !item.blocked && !item.protected;
    const open = expanded === item.id;
    return (
      <li key={item.id} className="px-3 py-2">
        <div className="flex items-start gap-2">
          <div className="mt-0.5">
            <Checkbox
              checked={checked && canCheck}
              disabled={!canCheck}
              label={item.name}
              onChange={(c) => toggleSmart(item.id, c)}
            />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <span
                className="truncate text-[13px] font-medium"
                title={item.name}
              >
                {item.name}
              </span>
              <Tag
                tone={
                  item.tier === "A"
                    ? "live"
                    : item.tier === "C"
                      ? "warn"
                      : "neutral"
                }
              >
                {t(`cleanup.r3.tier.${item.tier}`, item.tier)}
              </Tag>
              <Tag
                tone={
                  item.risk === "low"
                    ? "neutral"
                    : item.risk === "high"
                      ? "bad"
                      : "warn"
                }
              >
                {t(`cleanup.r3.risk.${item.risk}`, item.risk)}
              </Tag>
              {item.appBundleId && item.confidence === "certain" && (
                <Tag tone="neutral">{t("cleanup.smart.evidenceExact")}</Tag>
              )}
              {item.confidence === "likely" && (
                <Tag tone="warn">{t("cleanup.smart.evidenceLikely")}</Tag>
              )}
            </div>
            <div
              className="truncate font-mono text-[11px] text-text-muted"
              title={item.path}
            >
              {item.path}
            </div>
            <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11px] text-text-secondary">
              <span>
                {t(item.reason, localizeBackendText(item.reason, locale))}
              </span>
              {!item.accessible && (
                <span className="text-warning">
                  {t("cleanup.smart.inaccessible")}
                </span>
              )}
              {item.blocked && item.blockedReason && (
                <span className="text-warning">
                  {t(
                    `cleanup.r3.blocked.${item.blockedReason}`,
                    localizeBackendText(item.blockedReason, locale)
                  )}
                </span>
              )}
            </div>
            {open && (
              <div className="mt-1.5 rounded-md bg-card-secondary px-2.5 py-1.5 text-[11px] text-text-secondary">
                <div>
                  {t("cleanup.smart.detailRule", {
                    rule: t(
                      `cleanup.smart.ruleName.${item.ruleId}`,
                      item.ruleId
                    ),
                  })}
                </div>
                <div className="mt-0.5">
                  {t(item.impact, localizeBackendText(item.impact, locale))}
                </div>
                <div className="mt-0.5 tabular-nums">
                  {t("cleanup.smart.detailSizes", {
                    alloc: formatBytes(item.allocatedBytes),
                    logical: formatBytes(item.logicalBytes),
                    files: item.files,
                  })}
                </div>
                {item.notes.map((n, i) => (
                  <div key={i} className="mt-0.5 text-text-muted">
                    · {localizeBackendText(n, locale)}
                  </div>
                ))}
              </div>
            )}
          </div>
          <div className="flex flex-none flex-col items-end gap-1">
            <span className="text-xs font-medium tabular-nums">
              {item.sizeKnown ? formatBytes(item.allocatedBytes) : "—"}
            </span>
            <div className="flex items-center gap-0.5">
              <Button
                kind="ghost"
                className="h-6 px-1.5"
                title={t("cleanup.smart.details")}
                onClick={() => setExpanded(open ? null : item.id)}
              >
                {open ? t("cleanup.smart.hide") : t("cleanup.smart.details")}
              </Button>
              <Button
                kind="ghost"
                className="h-6 px-1.5"
                title={t("cleanup.smart.reveal")}
                onClick={() =>
                  void cleanupApi.revealInFinder(item.path).catch(() => {
                    toast("error", t("cleanup.smart.revealFailed"));
                  })
                }
              >
                <Eye className="size-3.5" />
              </Button>
            </div>
          </div>
        </div>
      </li>
    );
  };

  const renderCategory = (category: string, ruleIds: string[]) => {
    const cat = scan?.categories.find((c) => c.category === category);
    const items = (scan?.items ?? []).filter(
      (i) =>
        i.category === category && (riskOnly === "all" || i.risk === riskOnly)
    );
    const recommended = items.filter((i) => itemMatches(i, "recommended"));
    const review = items.filter((i) => itemMatches(i, "review"));
    const blocked = items.filter((i) => itemMatches(i, "blocked"));
    if (items.length === 0) return null;
    const recommendedAllSelected =
      recommended.length > 0 && recommended.every((i) => selected.has(i.id));
    const someSelected = recommended.some((i) => selected.has(i.id));
    return (
      <section
        key={category}
        className="rounded-lg border border-border bg-card"
      >
        <div className="flex flex-wrap items-center gap-2 border-b border-border px-3 py-2.5">
          <Checkbox
            checked={recommendedAllSelected}
            indeterminate={!recommendedAllSelected && someSelected}
            disabled={recommended.length === 0}
            label={t(smartCategoryKey(category), category)}
            onChange={(c) => selectCategory(category, c)}
          />
          <h3 className="text-[14px] font-semibold">
            {t(smartCategoryKey(category), category)}
          </h3>
          <span className="text-xs text-text-secondary tabular-nums">
            {t("cleanup.smart.catSummary", {
              n: cat?.itemCount ?? items.length,
              size: formatBytes(cat?.totalBytes ?? 0),
            })}
          </span>
          <span className="ml-auto flex flex-wrap gap-1">
            {ruleIds.map((rid) => (
              <Tag key={rid} tone="neutral">
                {t(`cleanup.smart.ruleName.${rid}`, rid)}
              </Tag>
            ))}
          </span>
        </div>
        {recommended.length > 0 && (
          <div>
            <div className="flex items-center gap-2 bg-card-secondary px-3 py-1 text-[11px] font-medium text-text-secondary">
              <ShieldCheck className="size-3.5" aria-hidden="true" />
              {t("cleanup.smart.groupRecommended", { n: recommended.length })}
            </div>
            <ul className="divide-y divide-border">
              {recommended.map(renderItem)}
            </ul>
          </div>
        )}
        {review.length > 0 && (
          <div>
            <div className="bg-card-secondary px-3 py-1 text-[11px] font-medium text-text-secondary">
              {t("cleanup.smart.groupReview", { n: review.length })}
            </div>
            <ul className="divide-y divide-border">{review.map(renderItem)}</ul>
          </div>
        )}
        {blocked.length > 0 && (
          <div>
            <div className="bg-card-secondary px-3 py-1 text-[11px] font-medium text-text-secondary">
              {t("cleanup.smart.groupBlocked", { n: blocked.length })}
            </div>
            <ul className="divide-y divide-border">
              {blocked.map(renderItem)}
            </ul>
          </div>
        )}
      </section>
    );
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-5">
      <div className="mx-auto max-w-[1320px] pb-8 pt-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2 className="text-[17px] font-semibold">
              {t("cleanup.smart.title")}
            </h2>
            <p className="mt-0.5 text-xs text-text-secondary">
              {t("cleanup.smart.subtitle")}
            </p>
          </div>
          <div className="flex items-center gap-2">
            {scanning && (
              <Button kind="default" onClick={() => void cancelSmartScan()}>
                {t("cleanup.scan_cancel")}
              </Button>
            )}
            <Button
              kind="primary"
              busy={scanning}
              onClick={() => void startSmartScan()}
            >
              <RefreshCw className="size-3.5" />
              {scan ? t("cleanup.smart.rescan") : t("cleanup.smart.scan")}
            </Button>
          </div>
        </div>

        {error && (
          <div className="mt-3">
            <Notice tone="bad">{localizeBackendText(error, locale)}</Notice>
          </div>
        )}
        {planError && (
          <div className="mt-3">
            <Notice tone="bad">
              {t(`cleanup.error.${planError.code}`, "") ||
                localizeBackendText(planError.message, locale)}
            </Notice>
          </div>
        )}

        {scanning && (
          <div className="mt-3 rounded-lg border border-border bg-card px-3 py-2.5">
            <div className="flex items-center gap-2 text-xs">
              <span className="spinner" aria-hidden="true" />
              {t(
                `cleanup.smart.phase.${view.job.phase}`,
                t("cleanup.scanning")
              )}
            </div>
            <div className="mt-2">
              <ProgressBar value={null} label={t("cleanup.scanning")} />
            </div>
          </div>
        )}

        {stale && scan && (
          <div className="mt-3">
            <Notice
              tone="warn"
              action={
                <Button kind="default" onClick={() => void startSmartScan()}>
                  {t("cleanup.smart.rescan")}
                </Button>
              }
            >
              {t("cleanup.smart.staleBanner")}
            </Notice>
          </div>
        )}

        {scan && !scanning && (
          <>
            {scan.warnings.length > 0 && (
              <div className="mt-3 flex flex-col gap-2">
                {scan.warnings.map((w, i) => (
                  <Notice key={i} tone="warn">
                    {localizeBackendText(w, locale)}
                  </Notice>
                ))}
              </div>
            )}

            <div className="mt-3 grid grid-cols-2 gap-2 sm:grid-cols-4">
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.smart.totalRecommended")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {formatBytes(scan.defaultBytes)}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.smart.defaultCountHint", {
                    n: scan.items.filter((i) => i.defaultSelected).length,
                  })}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.smart.totalSelectable")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {formatBytes(scan.selectableBytes)}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.smart.selectableHint")}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.smart.protectedStat")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {scan.protectedCount}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.smart.protectedHint")}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.smart.inaccessibleStat")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {scan.inaccessibleCount}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.smart.inaccessibleHint")}
                </div>
              </div>
            </div>

            <div className="mt-3 flex flex-wrap items-center gap-2 rounded-lg border border-border bg-card px-3 py-2">
              <label className="flex items-center gap-1.5 text-xs text-text-secondary">
                {t("cleanup.smart.filterCategory")}
                <select
                  className="rounded border border-border bg-bg px-1.5 py-1 text-xs"
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                >
                  <option value="all">
                    {t("cleanup.smart.allCategories")}
                  </option>
                  {scan.categories.map((c) => (
                    <option key={c.category} value={c.category}>
                      {t(smartCategoryKey(c.category), c.category)}
                    </option>
                  ))}
                </select>
              </label>
              <label className="flex items-center gap-1.5 text-xs text-text-secondary">
                {t("cleanup.smart.filterRisk")}
                <select
                  className="rounded border border-border bg-bg px-1.5 py-1 text-xs"
                  value={riskOnly}
                  onChange={(e) => setRiskOnly(e.target.value)}
                >
                  <option value="all">{t("cleanup.smart.allRisks")}</option>
                  <option value="low">{t("cleanup.r3.risk.low")}</option>
                  <option value="medium">{t("cleanup.r3.risk.medium")}</option>
                  <option value="high">{t("cleanup.r3.risk.high")}</option>
                </select>
              </label>
              <div className="ml-auto flex items-center gap-1.5">
                <Button kind="ghost" onClick={() => selectRecommended()}>
                  {t("cleanup.smart.selectRecommended")}
                </Button>
                <Button kind="ghost" onClick={() => clearSelection()}>
                  {t("cleanup.smart.clearSelection")}
                </Button>
              </div>
            </div>

            {scan.items.length === 0 ? (
              <div className="mt-4 flex flex-col items-center gap-1.5 rounded-lg border border-border bg-card px-6 py-10 text-center">
                <Sparkles
                  className="size-5 text-text-muted"
                  aria-hidden="true"
                />
                <h3 className="text-sm font-semibold">
                  {t("cleanup.smart.emptyTitle")}
                </h3>
                <p className="text-xs text-text-secondary">
                  {t("cleanup.smart.emptyDesc")}
                </p>
              </div>
            ) : (
              <div className="mt-3 flex flex-col gap-3">
                {categories.length === 0 && (
                  <p className="text-xs text-text-secondary">
                    {t("cleanup.smart.noMatch")}
                  </p>
                )}
                {categories.map((c) =>
                  renderCategory(
                    c.category,
                    ruleByCategory.get(c.category) ?? c.ruleIds
                  )
                )}
              </div>
            )}

            <div className="mt-4 flex flex-wrap items-center gap-2 rounded-lg border border-border bg-card px-3 py-2.5">
              <Trash2
                className="size-4 text-text-secondary"
                aria-hidden="true"
              />
              <div className="min-w-0 flex-1">
                <div className="text-[13px] font-semibold">
                  {t("cleanup.smart.trashTitle")}
                </div>
                <div className="text-[11px] text-text-secondary">
                  {scan.trash.exists
                    ? t("cleanup.smart.trashSummary", {
                        size: scan.trash.sizeKnown
                          ? formatBytes(scan.trash.allocatedBytes)
                          : t("cleanup.unknown"),
                        files: scan.trash.files,
                      })
                    : t("cleanup.smart.trashEmpty")}
                  {" · "}
                  {t("cleanup.smart.trashNotFreedHint")}
                </div>
              </div>
              <Button
                kind="danger"
                disabled={!scan.trash.exists || scan.trash.allocatedBytes === 0}
                onClick={() => {
                  setTrashAck(false);
                  setTrashDialog(true);
                }}
              >
                {t("cleanup.smart.trashEmptyButton")}
              </Button>
            </div>

            <div className="mt-4 flex flex-wrap items-center gap-2 border-t border-border pt-3">
              <div className="text-xs text-text-secondary">
                {t("cleanup.smart.selectionSummary", {
                  n: selectedItems.length,
                  size: formatBytes(selectedBytes),
                })}
              </div>
              <div className="ml-auto flex gap-2">
                <Button
                  kind="primary"
                  busy={busy}
                  disabled={selectedItems.length === 0 || stale}
                  onClick={() => void createSmartPlan()}
                >
                  {t("cleanup.smart.createPlan", { n: selectedItems.length })}
                </Button>
              </div>
            </div>
          </>
        )}

        {!scan && !scanning && (
          <div className="mt-6 flex flex-col items-center gap-2 rounded-lg border border-border bg-card px-6 py-12 text-center">
            <Sparkles className="size-6 text-text-muted" aria-hidden="true" />
            <h3 className="text-sm font-semibold">
              {t("cleanup.smart.emptyTitle")}
            </h3>
            <p className="max-w-[480px] text-xs text-text-secondary">
              {t("cleanup.smart.introDesc")}
            </p>
            <Button
              kind="primary"
              busy={loading}
              onClick={() => void startSmartScan()}
            >
              {t("cleanup.smart.scan")}
            </Button>
            <p className="mt-1 text-[11px] text-text-muted">
              {t("cleanup.smart.introHonest")}
            </p>
            <Link to="/cleanup/settings" className="text-xs underline">
              {t("cleanup.smart.scopeSettings")}
            </Link>
          </div>
        )}

        <Dialog
          open={trashDialog}
          title={t("cleanup.smart.trashConfirmTitle")}
          onClose={() => setTrashDialog(false)}
          locked={busy}
          footer={
            <>
              <Button
                kind="default"
                disabled={busy}
                onClick={() => setTrashDialog(false)}
              >
                {t("cleanup.close")}
              </Button>
              <Button
                kind="danger"
                busy={busy}
                disabled={!trashAck}
                onClick={async () => {
                  const result = await purgeTrash(true);
                  if (result) {
                    const fullyEmptied =
                      result.status === "completed" &&
                      !result.cancelled &&
                      result.failed === 0 &&
                      result.skipped === 0;
                    if (fullyEmptied) {
                      toast("success", t("cleanup.smart.trashPurged"));
                    } else {
                      toast(
                        "warning",
                        t("cleanup.smart.trashPartial", {
                          freed: formatBytes(result.freedBytes),
                          skipped: result.skipped,
                          failed: result.failed,
                        })
                      );
                    }
                    setTrashDialog(false);
                  }
                }}
              >
                {t("cleanup.smart.trashConfirmButton")}
              </Button>
            </>
          }
        >
          <div className="flex flex-col gap-2 text-[13px]">
            <Notice tone="bad">{t("cleanup.smart.trashIrreversible")}</Notice>
            {planError && (
              <Notice tone="bad">
                {t(`cleanup.error.${planError.code}`, "") || planError.message}
              </Notice>
            )}
            <p>
              {t("cleanup.smart.trashConfirmBody", {
                n: scan?.trash.files ?? 0,
                size: formatBytes(scan?.trash.allocatedBytes ?? 0),
              })}
            </p>
            <label className="flex cursor-pointer items-start gap-2 rounded-lg border border-error/40 bg-error/5 px-3 py-2">
              <input
                type="checkbox"
                className="mt-0.5 size-4 accent-[var(--color-error)]"
                checked={trashAck}
                onChange={(e) => setTrashAck(e.target.checked)}
              />
              <span>{t("cleanup.smart.trashAcknowledge")}</span>
            </label>
            <p className="text-[11px] text-text-muted">
              {t("cleanup.smart.trashNote")}
            </p>
          </div>
        </Dialog>
      </div>
    </div>
  );
}

export default SmartCleanupPage;
