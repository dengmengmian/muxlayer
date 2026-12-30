import { useEffect, useMemo, useState } from "react";
import { RefreshCw, Search, Trash2, X } from "lucide-react";
import { Button, Notice, Tag } from "@/components/ui";
import { Checkbox } from "@/components/cleanup/Bits";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import {
  formatBytes,
  formatDateTime,
  localizeBackendText,
} from "@/lib/cleanupFormat";
import {
  appCategoryKey,
  associatedReasonKey,
  evidenceKey,
  riskTone,
} from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { LeftoverItem } from "@/types/cleanupR3";

export function LeftoversPage() {
  const { t, locale } = useI18n();
  const view = useCleanupR3((s) => s.leftovers);
  const loading = useCleanupR3((s) => s.leftoversLoading);
  const error = useCleanupR3((s) => s.leftoversError);
  const selected = useCleanupR3((s) => s.leftoversSelected);
  const apps = useCleanupR3((s) => s.apps);
  const loadApps = useCleanupR3((s) => s.loadApps);
  const loadLeftovers = useCleanupR3((s) => s.loadLeftovers);
  const toggle = useCleanupR3((s) => s.toggleLeftover);
  const selectAll = useCleanupR3((s) => s.selectAllLeftovers);
  const clear = useCleanupR3((s) => s.clearLeftovers);
  const createPlan = useCleanupR3((s) => s.createLeftoversPlan);
  const planBusy = useCleanupR3((s) => s.filePlanBusy);
  const planError = useCleanupR3((s) => s.filePlanError);
  const clearPlanError = useCleanupR3((s) => s.clearFilePlanError);
  const [query, setQuery] = useState("");
  const [showSystem, setShowSystem] = useState(false);

  const rescan = async () => {
    await loadApps(true);
    await loadLeftovers();
  };

  useEffect(() => {
    clearPlanError();
    const run = async () => {
      if (!apps?.loaded || apps.stale) {
        await loadApps(!apps?.loaded);
      }
      await loadLeftovers();
    };
    void run();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const items = useMemo(() => view?.scan.items ?? [], [view]);
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return items.filter((i) => {
      if (!showSystem && i.systemLevel) return false;
      if (!q) return true;
      return (
        i.label.toLowerCase().includes(q) ||
        i.path.toLowerCase().includes(q) ||
        i.category.toLowerCase().includes(q)
      );
    });
  }, [items, query, showSystem]);

  const selectableIds = items
    .filter((i) => i.selectable && !i.systemLevel)
    .map((i) => i.id);
  const allSelected =
    selectableIds.length > 0 && selectableIds.every((id) => selected.has(id));
  const selectedItems = items.filter((i) => selected.has(i.id));
  const selectedBytes = selectedItems.reduce((s, i) => s + i.allocatedBytes, 0);
  const stale = view?.stale ?? false;
  const systemCount = items.filter((i) => i.systemLevel).length;

  const renderItem = (item: LeftoverItem) => {
    const disabled =
      !item.selectable ||
      item.systemLevel ||
      item.protected ||
      !item.accessible;
    return (
      <li key={item.id} className="flex items-start gap-2 px-3 py-2.5">
        <div className="mt-0.5">
          <Checkbox
            checked={selected.has(item.id) && !disabled}
            disabled={disabled}
            label={item.label}
            onChange={(c) => toggle(item.id, c)}
          />
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-1.5">
            <span
              className="truncate text-[13px] font-semibold"
              title={item.label}
            >
              {item.label}
            </span>
            <Tag tone="neutral">
              {t(appCategoryKey(item.category), item.category)}
            </Tag>
            <Tag
              tone={
                item.evidence.includes("container")
                  ? "live"
                  : item.evidence.startsWith("orphan")
                    ? "warn"
                    : "live"
              }
            >
              {t(evidenceKey(item.evidence), item.evidence)}
            </Tag>
            <Tag tone={riskTone(item.risk)}>
              {t(`cleanup.r3.risk.${item.risk}`, item.risk)}
            </Tag>
            {item.protected && (
              <Tag tone="bad">{t("cleanup.apps.protectedTag")}</Tag>
            )}
            {item.systemLevel && (
              <Tag tone="wait">{t("cleanup.leftovers.systemLevel")}</Tag>
            )}
            {!item.accessible && (
              <Tag tone="warn">{t("cleanup.apps.inaccessible")}</Tag>
            )}
          </div>
          <div
            className="truncate font-mono text-[11px] text-text-muted"
            title={item.path}
          >
            {item.path}
          </div>
          <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-[11px] text-text-secondary">
            <span>
              {t(
                associatedReasonKey(item.reason),
                localizeBackendText(item.reason, locale)
              )}
            </span>
            {item.mtimeMs && (
              <span>{formatDateTime(item.mtimeMs, locale)}</span>
            )}
            {item.files > 0 && (
              <span>{t("cleanup.leftovers.files", { n: item.files })}</span>
            )}
          </div>
          {item.notes.length > 0 && (
            <div className="mt-0.5 text-[11px] text-text-muted">
              {item.notes.map((n, i) => (
                <div key={i}>· {localizeBackendText(n, locale)}</div>
              ))}
            </div>
          )}
        </div>
        <div className="flex flex-none flex-col items-end gap-1">
          <span className="text-xs font-medium tabular-nums">
            {item.sizeKnown ? formatBytes(item.allocatedBytes) : "—"}
          </span>
          <Button
            kind="ghost"
            className="h-6 px-1.5"
            title={t("cleanup.apps.reveal")}
            onClick={() =>
              void cleanupApi.revealInFinder(item.path).catch(() => {
                toast("error", t("cleanup.smart.revealFailed"));
              })
            }
          >
            {t("cleanup.apps.reveal")}
          </Button>
        </div>
      </li>
    );
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-5">
      <div className="mx-auto max-w-[1320px] pb-8 pt-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2 className="text-[17px] font-semibold">
              {t("cleanup.leftovers.title")}
            </h2>
            <p className="mt-0.5 text-xs text-text-secondary">
              {t("cleanup.leftovers.subtitle")}
            </p>
          </div>
          <Button kind="default" busy={loading} onClick={() => void rescan()}>
            <RefreshCw className="size-3.5" />
            {t("cleanup.leftovers.rescan")}
          </Button>
        </div>

        <div className="mt-3">
          <Notice tone="warn">{t("cleanup.leftovers.caveat")}</Notice>
        </div>

        {error && (
          <div className="mt-3">
            <Notice tone="bad">{localizeBackendText(error, locale)}</Notice>
          </div>
        )}
        {stale && (
          <div className="mt-3">
            <Notice
              tone="warn"
              action={
                <Button kind="default" onClick={() => void rescan()}>
                  {t("cleanup.leftovers.rescan")}
                </Button>
              }
            >
              {t("cleanup.leftovers.staleBanner")}
            </Notice>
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

        {loading && !view && (
          <div className="mt-6 flex items-center gap-2 rounded-lg border border-border bg-card px-4 py-6 text-sm text-text-secondary">
            <span className="spinner" aria-hidden="true" />
            {t("cleanup.leftovers.scanning")}
          </div>
        )}

        {view && !loading && (
          <>
            {view.scan.warnings.length > 0 && (
              <div className="mt-3 flex flex-col gap-2">
                {view.scan.warnings.map((w, i) => (
                  <Notice key={i} tone="warn">
                    {localizeBackendText(w, locale)}
                  </Notice>
                ))}
              </div>
            )}
            <div className="mt-3 flex flex-wrap items-center gap-2">
              <div className="relative flex min-w-[200px] flex-1 items-center">
                <Search
                  className="pointer-events-none absolute left-2.5 size-3.5 text-text-muted"
                  aria-hidden="true"
                />
                <input
                  type="search"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={t("cleanup.leftovers.searchPlaceholder")}
                  aria-label={t("cleanup.leftovers.searchPlaceholder")}
                  className="h-8 w-full rounded-md border border-border bg-card pl-8 pr-2 text-[13px] outline-none focus-visible:outline-2 focus-visible:outline-accent"
                />
              </div>
              {systemCount > 0 && (
                <label className="flex cursor-pointer items-center gap-1.5 text-xs text-text-secondary">
                  <input
                    type="checkbox"
                    className="size-4 accent-[var(--color-accent)]"
                    checked={showSystem}
                    onChange={(e) => setShowSystem(e.target.checked)}
                  />
                  {t("cleanup.leftovers.showSystem", { n: systemCount })}
                </label>
              )}
              <div className="ml-auto flex gap-1.5">
                <Button
                  kind="ghost"
                  disabled={selectableIds.length === 0}
                  onClick={() => (allSelected ? clear() : selectAll())}
                >
                  {allSelected
                    ? t("cleanup.leftovers.clearAll")
                    : t("cleanup.leftovers.selectAll")}
                </Button>
              </div>
            </div>

            {filtered.length === 0 ? (
              <div className="mt-4 flex flex-col items-center gap-1.5 rounded-lg border border-border bg-card px-6 py-10 text-center">
                <Trash2 className="size-5 text-text-muted" aria-hidden="true" />
                <h3 className="text-sm font-semibold">
                  {t("cleanup.leftovers.emptyTitle")}
                </h3>
                <p className="text-xs text-text-secondary">
                  {items.length === 0
                    ? t("cleanup.leftovers.emptyDesc")
                    : t("cleanup.leftovers.noMatch")}
                </p>
              </div>
            ) : (
              <ul className="mt-3 divide-y divide-border overflow-hidden rounded-lg border border-border bg-card">
                {filtered.map(renderItem)}
              </ul>
            )}

            {view.scan.truncated && (
              <p className="mt-2 text-[11px] text-warning">
                {t("cleanup.leftovers.truncated")}
              </p>
            )}

            <div className="mt-4 flex flex-wrap items-center gap-2 border-t border-border pt-3">
              <div className="text-xs text-text-secondary">
                {t("cleanup.leftovers.selectionSummary", {
                  n: selectedItems.length,
                  size: formatBytes(selectedBytes),
                })}
              </div>
              <div className="ml-auto flex items-center gap-2">
                <span className="text-[11px] text-text-muted">
                  {t("cleanup.leftovers.notFreedHint")}
                </span>
                <Button
                  kind="primary"
                  busy={planBusy}
                  disabled={selectedItems.length === 0 || stale}
                  onClick={() => void createPlan()}
                >
                  <X className="size-3.5" />
                  {t("cleanup.leftovers.createPlan", {
                    n: selectedItems.length,
                  })}
                </Button>
              </div>
            </div>
          </>
        )}
      </div>
    </div>
  );
}

export default LeftoversPage;
