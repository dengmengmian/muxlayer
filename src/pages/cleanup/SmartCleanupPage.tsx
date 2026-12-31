import { useEffect, useMemo, useState } from "react";
import {
  AppWindow,
  ChevronDown,
  ChevronRight,
  Download,
  FileClock,
  Globe,
  Package,
  ScrollText,
  ShieldAlert,
  Sparkles,
  Trash2,
} from "lucide-react";
import { Button, Dialog, Notice, Tag } from "@/components/ui";
import {
  CleanupPageShell,
  EmptyState,
  IconBadge,
  PageHeader,
  ScanStrip,
  ScanningView,
  SelectionBar,
  SummaryBar,
  type CleanupTone,
} from "@/components/cleanup/r8";
import { Checkbox } from "@/components/cleanup/Bits";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import { formatBytes, localizeBackendText } from "@/lib/cleanupFormat";
import { smartCategoryKey } from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { SmartItem } from "@/types/cleanupR3";

const CATEGORY_ORDER = [
  "app_cache",
  "temp",
  "logs",
  "browser_cache",
  "installers",
  "cache_generic",
  "crash_reports",
  "leftovers",
];

const CATEGORY_ICON: Record<string, typeof Sparkles> = {
  app_cache: AppWindow,
  temp: FileClock,
  logs: ScrollText,
  browser_cache: Globe,
  installers: Download,
  cache_generic: Package,
  crash_reports: ShieldAlert,
  leftovers: Trash2,
};

const CATEGORY_TONE: Record<string, CleanupTone> = {
  app_cache: "blue",
  temp: "green",
  logs: "violet",
  browser_cache: "amber",
  installers: "neutral",
  cache_generic: "neutral",
  crash_reports: "amber",
  leftovers: "amber",
};

const CATEGORY_IMPACT: Record<string, string> = {
  app_cache: "appCache",
  temp: "tempFiles",
  logs: "appLogs",
  browser_cache: "browserCache",
  installers: "installers",
  cache_generic: "genericCache",
  crash_reports: "crashReports",
  leftovers: "leftovers",
};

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
  const [expandedCategory, setExpandedCategory] = useState<string | null>(null);
  const [expandedItem, setExpandedItem] = useState<string | null>(null);
  const [trashDialog, setTrashDialog] = useState(false);
  const [trashAck, setTrashAck] = useState(false);
  const [cancelRequested, setCancelRequested] = useState(false);

  useEffect(() => {
    void loadSmartView();
  }, [loadSmartView]);

  useEffect(() => {
    if (!loading) setCancelRequested(false);
  }, [loading]);

  const scan = view?.scan ?? null;
  const scanning = loading || view?.job.state === "running";
  const stale = view?.stale ?? false;

  const categoryItems = useMemo(() => {
    const map = new Map<string, SmartItem[]>();
    for (const item of scan?.items ?? []) {
      const list = map.get(item.category) ?? [];
      list.push(item);
      map.set(item.category, list);
    }
    return map;
  }, [scan]);

  const categories = useMemo(() => {
    const cats = scan?.categories ?? [];
    return [...cats]
      .filter((c) => (categoryItems.get(c.category)?.length ?? 0) > 0)
      .sort(
        (a, b) =>
          CATEGORY_ORDER.indexOf(a.category) -
          CATEGORY_ORDER.indexOf(b.category)
      );
  }, [scan, categoryItems]);

  const selectedItems = useMemo(
    () => (scan ? scan.items.filter((i) => selected.has(i.id)) : []),
    [scan, selected]
  );
  const selectedBytes = selectedItems.reduce(
    (sum, i) => sum + i.allocatedBytes,
    0
  );

  const canCheck = (i: SmartItem) => i.selectable && !i.blocked && !i.protected;

  const startScan = () => {
    setCancelRequested(false);
    void startSmartScan();
  };

  const doCancel = () => {
    setCancelRequested(true);
    void cancelSmartScan();
  };

  const renderItem = (item: SmartItem) => {
    const check = canCheck(item);
    const open = expandedItem === item.id;
    return (
      <li key={item.id}>
        <div
          className="flex items-center gap-3 border-b border-border px-4 py-2.5 last:border-b-0 hover:bg-hover"
          onClick={() => setExpandedItem(open ? null : item.id)}
          role="button"
          tabIndex={0}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              setExpandedItem(open ? null : item.id);
            }
          }}
        >
          <Checkbox
            checked={selected.has(item.id) && check}
            disabled={!check}
            label={item.name}
            onChange={(c) => toggleSmart(item.id, c)}
          />
          <div className="min-w-0 flex-1">
            <div className="truncate text-[13px] font-medium" title={item.name}>
              {item.name}
            </div>
            <div className="mt-0.5 truncate text-[11px] text-text-secondary">
              {t(item.impact, localizeBackendText(item.impact, locale))}
            </div>
            {open ? (
              <div className="mt-1.5 rounded-md bg-card-secondary px-2.5 py-1.5 text-[11px] text-text-secondary">
                <div className="break-all font-mono text-text-muted">
                  {item.path}
                </div>
                <div className="mt-1 flex flex-wrap gap-2">
                  <span>
                    {t("cleanup.smart.detailRule", {
                      rule: t(
                        `cleanup.smart.ruleName.${item.ruleId}`,
                        item.ruleId
                      ),
                    })}
                  </span>
                  <span className="tabular-nums">
                    {formatBytes(item.allocatedBytes)} ·{" "}
                    {t("cleanup.r8.itemCount", { n: item.files })}
                  </span>
                </div>
                {item.notes.map((n, i) => (
                  <div key={i} className="mt-0.5 text-text-muted">
                    · {localizeBackendText(n, locale)}
                  </div>
                ))}
                <button
                  type="button"
                  className="mt-1 text-xs text-text-secondary underline"
                  onClick={(e) => {
                    e.stopPropagation();
                    void cleanupApi.revealInFinder(item.path).catch(() => {
                      toast("error", t("cleanup.smart.revealFailed"));
                    });
                  }}
                >
                  {t("cleanup.r8.reveal")}
                </button>
              </div>
            ) : null}
          </div>
          <div className="flex flex-none items-center gap-2">
            {item.blocked || item.protected || !item.selectable ? (
              <Tag tone="warn">{t("cleanup.r8.needsConfirm")}</Tag>
            ) : item.defaultSelected ? (
              <Tag tone="neutral">{t("cleanup.r8.recommended")}</Tag>
            ) : (
              <Tag tone="warn">{t("cleanup.r8.needsConfirm")}</Tag>
            )}
            <span className="cleanup-num text-[13px] font-semibold">
              {item.sizeKnown ? formatBytes(item.allocatedBytes) : "—"}
            </span>
            <ChevronRight
              className={`size-4 text-text-muted transition-transform ${
                open ? "rotate-90" : ""
              }`}
              aria-hidden
            />
          </div>
        </div>
      </li>
    );
  };

  const headerActions =
    scan || scanning ? (
      <Button
        kind="default"
        busy={scanning && !view?.scan}
        disabled={scanning}
        onClick={startScan}
      >
        {t("cleanup.r8.rescan")}
      </Button>
    ) : undefined;

  if (scanning && !scan) {
    return (
      <CleanupPageShell>
        <PageHeader title={t("cleanup.r8.smart.title")} />
        <ScanningView
          title={t("cleanup.r8.scanMacTitle")}
          phase={t("cleanup.r8.scanPhaseSmart")}
          cancelLabel={t("cleanup.r8.stop")}
          cancellingLabel={t("cleanup.r8.stopping")}
          cancelRequested={cancelRequested}
          onCancel={doCancel}
          footnote={t("cleanup.r8.scanFootNote")}
        />
      </CleanupPageShell>
    );
  }

  if (!scan) {
    return (
      <CleanupPageShell>
        <PageHeader
          title={t("cleanup.r8.smart.title")}
          actions={headerActions}
        />
        {error ? (
          <div className="cleanup-notice" role="alert">
            {localizeBackendText(error, locale)}
          </div>
        ) : null}
        <EmptyState
          icon={Sparkles}
          title={t("cleanup.r8.smart.title")}
          description={t("cleanup.r8.smart.emptyDesc")}
          actionLabel={t("cleanup.r8.scan")}
          onAction={startScan}
          busy={loading}
          footnote={t("cleanup.r8.scanDefaultHint")}
        />
      </CleanupPageShell>
    );
  }

  const reviewCount = scan.items.filter(
    (i) => canCheck(i) && !i.defaultSelected
  ).length;
  const hasAnyItems = scan.items.length > 0;

  const categoryRows = categories.map((cat) => {
    const items = categoryItems.get(cat.category) ?? [];
    const defaults = items.filter((i) => canCheck(i) && i.defaultSelected);
    const allSelected =
      defaults.length > 0 && defaults.every((i) => selected.has(i.id));
    const someSelected = defaults.some((i) => selected.has(i.id));
    const open = expandedCategory === cat.category;
    const Icon = CATEGORY_ICON[cat.category] ?? Sparkles;
    const impactKey = CATEGORY_IMPACT[cat.category];
    const advice = defaults.length > 0 ? "recommended" : "review";
    const size = defaults.length > 0 ? cat.defaultBytes : cat.totalBytes;
    return (
      <div key={cat.category}>
        <div
          className="cleanup-row"
          data-clickable="true"
          onClick={() => setExpandedCategory(open ? null : cat.category)}
          role="button"
          tabIndex={0}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              setExpandedCategory(open ? null : cat.category);
            }
          }}
        >
          <Checkbox
            checked={allSelected}
            indeterminate={!allSelected && someSelected}
            disabled={defaults.length === 0}
            label={t(smartCategoryKey(cat.category), cat.category)}
            onChange={(c) => selectCategory(cat.category, c)}
          />
          <IconBadge
            icon={Icon}
            tone={CATEGORY_TONE[cat.category] ?? "neutral"}
          />
          <span className="min-w-0 flex-1">
            <span className="block text-[13px] font-semibold">
              {t(smartCategoryKey(cat.category), cat.category)}
            </span>
            <span className="mt-0.5 block truncate text-xs text-text-secondary">
              {impactKey
                ? t(
                    `cleanup.smart.impact.${impactKey}`,
                    t("cleanup.smart.title")
                  )
                : t("cleanup.smart.title")}
            </span>
          </span>
          <Tag tone={advice === "recommended" ? "neutral" : "warn"}>
            {advice === "recommended"
              ? t("cleanup.r8.recommended")
              : t("cleanup.r8.needsConfirm")}
          </Tag>
          <span className="cleanup-num text-[14px] font-semibold">
            {formatBytes(size)}
          </span>
          {open ? (
            <ChevronDown className="size-4 text-text-muted" aria-hidden />
          ) : (
            <ChevronRight className="size-4 text-text-muted" aria-hidden />
          )}
        </div>
        {open ? (
          <ul className="border-t border-border bg-card-secondary/40">
            {items.map(renderItem)}
          </ul>
        ) : null}
      </div>
    );
  });

  return (
    <CleanupPageShell
      footer={
        hasAnyItems ? (
          <SelectionBar
            selectedText={t("cleanup.r8.selected", {
              n: selectedItems.length,
              size: formatBytes(selectedBytes),
            })}
            hint={t("cleanup.r8.smart.selectedHint")}
            onClear={clearSelection}
            clearLabel={t("cleanup.r8.clearSelection")}
            actionLabel={t("cleanup.r8.cleanSelected")}
            onAction={() => void createSmartPlan()}
            busy={busy}
            disabled={selectedItems.length === 0 || stale}
          />
        ) : undefined
      }
    >
      <PageHeader title={t("cleanup.r8.smart.title")} actions={headerActions} />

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

      {scanning ? (
        <ScanStrip
          text={t("cleanup.scanning")}
          cancelLabel={t("cleanup.r8.stop")}
          cancellingLabel={t("cleanup.r8.stopping")}
          cancelRequested={cancelRequested}
          onCancel={doCancel}
        />
      ) : null}

      {stale ? (
        <div className="cleanup-notice items-center" role="status">
          <span className="flex-1">{t("cleanup.smart.staleBanner")}</span>
          <Button
            kind="default"
            className="!h-7"
            onClick={startScan}
            disabled={scanning}
          >
            {t("cleanup.r8.rescan")}
          </Button>
        </div>
      ) : null}

      {scan.warnings.length > 0 ? (
        <div className="cleanup-notice" role="status">
          {localizeBackendText(scan.warnings[0], locale)}
          {scan.warnings.length > 1 ? ` (+${scan.warnings.length - 1})` : ""}
        </div>
      ) : null}

      {!hasAnyItems ? (
        <>
          <SummaryBar
            main={formatBytes(0)}
            label={t("cleanup.r8.smart.recommendedLabel")}
            icon={Sparkles}
            tone="blue"
          />
          <EmptyState
            icon={Sparkles}
            title={t("cleanup.r8.smart.allClean")}
            description={t("cleanup.r8.noActionNow")}
            actionLabel={t("cleanup.r8.rescan")}
            onAction={startScan}
            busy={scanning}
          />
        </>
      ) : (
        <>
          <SummaryBar
            main={formatBytes(scan.defaultBytes)}
            label={t("cleanup.r8.smart.recommendedLabel")}
            parts={[
              {
                value: String(scan.items.length),
                label: t("cleanup.r8.smart.itemsLabel"),
              },
              {
                value: String(reviewCount),
                label: t("cleanup.r8.needsConfirm"),
              },
            ]}
            icon={Sparkles}
            tone="blue"
          />
          <div className="mb-3 flex flex-wrap items-center gap-2">
            <button
              type="button"
              className="rounded-md px-2 py-1 text-xs text-text-secondary hover:bg-hover"
              onClick={selectRecommended}
            >
              {t("cleanup.r8.smart.selectAllDefault")}
            </button>
            <span className="text-[11px] text-text-muted">
              {t("cleanup.r8.smart.selectedHint")}
            </span>
          </div>
          <div className="cleanup-panel">{categoryRows}</div>

          <div className="cleanup-panel mt-5">
            <div className="cleanup-row">
              <IconBadge icon={Trash2} tone="neutral" />
              <span className="min-w-0 flex-1">
                <span className="block text-[13px] font-semibold">
                  {t("cleanup.smart.trashTitle")}
                </span>
                <span className="mt-0.5 block truncate text-xs text-text-secondary">
                  {scan.trash.exists
                    ? t("cleanup.smart.trashSummary", {
                        size: scan.trash.sizeKnown
                          ? formatBytes(scan.trash.allocatedBytes)
                          : t("cleanup.unknown"),
                        files: scan.trash.files,
                      })
                    : t("cleanup.smart.trashEmpty")}
                </span>
              </span>
              <Button
                kind="default"
                disabled={!scan.trash.exists || scan.trash.allocatedBytes === 0}
                onClick={() => {
                  setTrashAck(false);
                  setTrashDialog(true);
                }}
              >
                {t("cleanup.smart.trashEmptyButton")}
              </Button>
            </div>
          </div>
        </>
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
          {planError ? (
            <Notice tone="bad">
              {t(`cleanup.error.${planError.code}`, "") || planError.message}
            </Notice>
          ) : null}
          <p>
            {t("cleanup.smart.trashConfirmBody", {
              n: scan.trash.files,
              size: formatBytes(scan.trash.allocatedBytes),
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
    </CleanupPageShell>
  );
}

export default SmartCleanupPage;
