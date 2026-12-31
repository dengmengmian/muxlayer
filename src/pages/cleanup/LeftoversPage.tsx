import { useEffect, useMemo, useState } from "react";
import { ChevronDown, ChevronRight, FolderOpen, Trash2 } from "lucide-react";
import { Button } from "@/components/ui";
import {
  CleanupPageShell,
  EmptyState,
  IconBadge,
  PageHeader,
  SearchInput,
  SelectionBar,
  SummaryBar,
  Toolbar,
} from "@/components/cleanup/r8";
import { Checkbox } from "@/components/cleanup/Bits";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import {
  formatBytes,
  formatDateTime,
  localizeBackendText,
} from "@/lib/cleanupFormat";
import { appCategoryKey } from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { LeftoverItem } from "@/types/cleanupR3";
import { cn } from "@/lib/utils";

function looksLikeBundleId(text: string): boolean {
  return (
    /^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+){1,}$/.test(text) &&
    !/\s/.test(text) &&
    !/\.(plist|savedState)$/i.test(text)
  );
}

function friendlyName(item: LeftoverItem): string {
  const cleaned = item.label.replace(/\.(plist|savedState)$/i, "");
  if (!looksLikeBundleId(cleaned)) return cleaned;
  const parts = item.path.split("/").filter(Boolean);
  const base = parts[parts.length - 1] ?? cleaned;
  return base.replace(/\.(plist|savedState)$/i, "");
}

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
  const clear = useCleanupR3((s) => s.clearLeftovers);
  const createPlan = useCleanupR3((s) => s.createLeftoversPlan);
  const planBusy = useCleanupR3((s) => s.filePlanBusy);
  const planError = useCleanupR3((s) => s.filePlanError);
  const clearPlanError = useCleanupR3((s) => s.clearFilePlanError);
  const [query, setQuery] = useState("");
  const [showSystem, setShowSystem] = useState(false);
  const [expanded, setExpanded] = useState<string | null>(null);
  const [showUnchecked, setShowUnchecked] = useState(false);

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
        friendlyName(i).toLowerCase().includes(q) ||
        i.path.toLowerCase().includes(q) ||
        i.category.toLowerCase().includes(q)
      );
    });
  }, [items, query, showSystem]);

  const selectedItems = items.filter((i) => selected.has(i.id));
  const selectedBytes = selectedItems.reduce((s, i) => s + i.allocatedBytes, 0);
  const stale = view?.stale ?? false;
  const systemCount = items.filter((i) => i.systemLevel).length;
  const unchecked = items.filter(
    (i) => !i.selectable || !i.accessible || i.protected
  );
  const totalBytes = items.reduce((s, i) => s + i.allocatedBytes, 0);

  const reveal = (path: string) => {
    void cleanupApi
      .revealInFinder(path)
      .catch(() => toast("error", t("cleanup.smart.revealFailed")));
  };

  const renderItem = (item: LeftoverItem) => {
    const disabled =
      !item.selectable ||
      item.systemLevel ||
      item.protected ||
      !item.accessible;
    const open = expanded === item.id;
    const name = friendlyName(item);
    const orphan =
      item.reason === "app_not_found" || item.evidence === "exact_bundle_id";
    return (
      <li key={item.id}>
        <div
          className="flex items-center gap-3 border-b border-border px-4 py-3 last:border-b-0 hover:bg-hover"
          role="button"
          tabIndex={0}
          onClick={() => setExpanded(open ? null : item.id)}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              setExpanded(open ? null : item.id);
            }
          }}
        >
          <Checkbox
            checked={selected.has(item.id) && !disabled}
            disabled={disabled}
            label={name}
            onChange={(c) => toggle(item.id, c)}
          />
          <IconBadge icon={FolderOpen} tone={orphan ? "amber" : "blue"} />
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="truncate text-[13px] font-semibold" title={name}>
                {name}
              </span>
              {item.protected ? (
                <span className="text-[11px] text-text-muted">
                  {t("cleanup.apps.protectedTag")}
                </span>
              ) : null}
            </div>
            <div className="mt-0.5 truncate text-[11px] text-text-secondary">
              {orphan
                ? t("cleanup.r8.apps.orphanTitle")
                : t(appCategoryKey(item.category), item.category)}
            </div>
          </div>
          <span
            className={cn(
              "hidden flex-none text-[11px] md:block",
              orphan ? "text-warning" : "text-text-muted"
            )}
          >
            {orphan ? t("cleanup.r8.needsConfirm") : ""}
          </span>
          <span className="cleanup-num w-[78px] text-[13px] font-semibold">
            {item.sizeKnown ? formatBytes(item.allocatedBytes) : "—"}
          </span>
          {open ? (
            <ChevronDown
              className="size-4 flex-none text-text-muted"
              aria-hidden
            />
          ) : (
            <ChevronRight
              className="size-4 flex-none text-text-muted"
              aria-hidden
            />
          )}
        </div>
        {open ? (
          <div className="border-b border-border bg-card-secondary px-4 py-2.5 text-[11px] text-text-secondary">
            <div className="break-all font-mono text-text-muted">
              {item.path}
            </div>
            <div className="mt-1 flex flex-wrap gap-x-3 gap-y-1">
              <span>{t(appCategoryKey(item.category), item.category)}</span>
              {item.mtimeMs ? (
                <span>{formatDateTime(item.mtimeMs, locale)}</span>
              ) : null}
              {item.files > 0 ? (
                <span>{t("cleanup.leftovers.files", { n: item.files })}</span>
              ) : null}
              {!item.accessible ? (
                <span className="text-warning">
                  {t("cleanup.apps.inaccessible")}
                </span>
              ) : null}
            </div>
            {item.protected && item.protectedReason ? (
              <div className="mt-1 text-warning">
                {localizeBackendText(item.protectedReason, locale)}
              </div>
            ) : null}
            {item.notes.length > 0 ? (
              <div className="mt-1 space-y-0.5">
                {item.notes.map((n, i) => (
                  <div key={i}>· {localizeBackendText(n, locale)}</div>
                ))}
              </div>
            ) : null}
            <button
              type="button"
              className="mt-1.5 text-xs text-text-secondary underline"
              onClick={() => reveal(item.path)}
            >
              {t("cleanup.r8.reveal")}
            </button>
          </div>
        ) : null}
      </li>
    );
  };

  return (
    <CleanupPageShell
      footer={
        view && filtered.length > 0 ? (
          <SelectionBar
            selectedText={t("cleanup.r8.selected", {
              n: selectedItems.length,
              size: formatBytes(selectedBytes),
            })}
            hint={t("cleanup.r8.large.selectedHint")}
            onClear={clear}
            clearLabel={t("cleanup.r8.clearSelection")}
            actionLabel={t("cleanup.r8.cleanSelected")}
            onAction={() => void createPlan()}
            busy={planBusy}
            disabled={selectedItems.length === 0 || stale}
          />
        ) : undefined
      }
    >
      <PageHeader
        title={t("cleanup.r8.leftovers.title")}
        actions={
          <Button kind="default" busy={loading} onClick={() => void rescan()}>
            {t("cleanup.r8.rescan")}
          </Button>
        }
      />

      {error ? (
        <div className="cleanup-notice" role="alert">
          {localizeBackendText(error, locale)}
        </div>
      ) : null}
      {planError ? (
        <div className="cleanup-notice" role="alert">
          {t(`cleanup.error.${planError.code}`, "") ||
            localizeBackendText(planError.message, locale)}
        </div>
      ) : null}
      {stale ? (
        <div className="cleanup-notice items-center" role="status">
          <span className="flex-1">{t("cleanup.leftovers.staleBanner")}</span>
          <Button kind="default" className="!h-7" onClick={() => void rescan()}>
            {t("cleanup.r8.rescan")}
          </Button>
        </div>
      ) : null}

      {loading && !view ? (
        <div className="cleanup-panel flex items-center gap-2 px-4 py-10 text-sm text-text-secondary">
          <span className="spinner" aria-hidden />
          {t("cleanup.leftovers.scanning")}
        </div>
      ) : null}

      {view && !loading ? (
        <>
          <SummaryBar
            main={formatBytes(totalBytes)}
            label={t("cleanup.r8.apps.leftoversDesc")}
            parts={[
              {
                value: String(items.length),
                label: t("cleanup.r8.smart.itemsLabel"),
              },
            ]}
            icon={Trash2}
            tone="amber"
          />

          {unchecked.length > 0 ? (
            <div className="cleanup-notice items-center" role="status">
              <span className="flex-1">
                {t("cleanup.r8.apps.uncheckedError", { n: unchecked.length })}
              </span>
              <button
                type="button"
                className="text-xs font-medium underline"
                onClick={() => setShowUnchecked((v) => !v)}
              >
                {t("cleanup.r8.apps.viewDetails")}
              </button>
            </div>
          ) : null}
          {showUnchecked && unchecked.length > 0 ? (
            <div className="cleanup-panel mb-3 px-4 py-2 text-xs text-text-secondary">
              {unchecked.slice(0, 12).map((i) => (
                <div key={i.id} className="truncate py-0.5">
                  {friendlyName(i)}
                  {i.protectedReason
                    ? ` · ${localizeBackendText(i.protectedReason, locale)}`
                    : !i.accessible
                      ? ` · ${t("cleanup.apps.inaccessible")}`
                      : ""}
                </div>
              ))}
              {unchecked.length > 12 ? (
                <div className="py-0.5 text-text-muted">
                  +{unchecked.length - 12}
                </div>
              ) : null}
            </div>
          ) : null}

          <Toolbar>
            <SearchInput
              value={query}
              onChange={setQuery}
              placeholder={t("cleanup.r8.searchName")}
            />
            {systemCount > 0 ? (
              <label className="flex cursor-pointer items-center gap-1.5 text-xs text-text-secondary">
                <input
                  type="checkbox"
                  className="size-4 accent-[var(--color-accent)]"
                  checked={showSystem}
                  onChange={(e) => setShowSystem(e.target.checked)}
                />
                {t("cleanup.leftovers.showSystem", { n: systemCount })}
              </label>
            ) : null}
          </Toolbar>

          {filtered.length === 0 ? (
            <EmptyState
              icon={Trash2}
              title={t("cleanup.leftovers.emptyTitle")}
              description={
                items.length === 0
                  ? t("cleanup.leftovers.emptyDesc")
                  : t("cleanup.r8.noMatch")
              }
              actionLabel={t("cleanup.r8.rescan")}
              onAction={() => void rescan()}
              busy={loading}
            />
          ) : (
            <ul className="cleanup-panel">{filtered.map(renderItem)}</ul>
          )}
          {view.scan.truncated ? (
            <p className="mt-2 text-[11px] text-warning">
              {t("cleanup.leftovers.truncated")}
            </p>
          ) : null}
        </>
      ) : null}
    </CleanupPageShell>
  );
}

export default LeftoversPage;
