import { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Download,
  FileArchive,
  FileImage,
  FileSearch,
  FileText,
  Film,
  Music,
  Package,
  ShieldOff,
} from "lucide-react";
import { Button } from "@/components/ui";
import {
  CleanupPageShell,
  EmptyState,
  IconBadge,
  PageHeader,
  ScanStrip,
  ScanningView,
  SearchInput,
  SelectionBar,
  SummaryBar,
  Toolbar,
  type CleanupTone,
} from "@/components/cleanup/r8";
import { Checkbox } from "@/components/cleanup/Bits";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import { cleanupR3Api } from "@/lib/cleanupR3Api";
import {
  formatBytes,
  formatDateTime,
  localizeBackendText,
} from "@/lib/cleanupFormat";
import { fileTypeKey } from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanupDisk } from "@/store/cleanupDisk";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { LargeFile, LargeQuery } from "@/types/cleanupR3";

const TYPE_ICON: Record<string, { icon: typeof FileText; tone: CleanupTone }> =
  {
    video: { icon: Film, tone: "violet" },
    images: { icon: FileImage, tone: "green" },
    audio: { icon: Music, tone: "violet" },
    archives: { icon: FileArchive, tone: "amber" },
    installers: { icon: Download, tone: "blue" },
    documents: { icon: FileText, tone: "blue" },
    disk_images: { icon: Package, tone: "amber" },
    databases: { icon: Package, tone: "amber" },
    dev: { icon: FileSearch, tone: "neutral" },
  };

const SIZE_PRESETS_MB = [100, 500, 1024, 5120];

export function LargeFilesPage() {
  const { t, locale } = useI18n();
  const view = useCleanupDisk((s) => s.large);
  const loading = useCleanupDisk((s) => s.largeLoading);
  const error = useCleanupDisk((s) => s.largeError);
  const scanning = useCleanupDisk((s) => s.largeScanning);
  const query = useCleanupDisk((s) => s.largeQuery);
  const selected = useCleanupDisk((s) => s.largeSelected);
  const selectedBytes = useCleanupDisk((s) => s.largeSelectedBytes);
  const loadView = useCleanupDisk((s) => s.loadLargeView);
  const startScan = useCleanupDisk((s) => s.startLargeScan);
  const cancelScan = useCleanupDisk((s) => s.cancelLargeScan);
  const setQuery = useCleanupDisk((s) => s.setLargeQuery);
  const toggle = useCleanupDisk((s) => s.toggleLarge);
  const setPageSelection = useCleanupDisk((s) => s.setLargeSelection);
  const clearSel = useCleanupDisk((s) => s.clearLargeSelection);
  const createPlan = useCleanupDisk((s) => s.createLargePlan);
  const addExclusion = useCleanupDisk((s) => s.addLargeExclusion);
  const planBusy = useCleanupR3((s) => s.filePlanBusy);
  const planError = useCleanupR3((s) => s.filePlanError);
  const clearPlanError = useCleanupR3((s) => s.clearFilePlanError);
  const [qText, setQText] = useState(query.query ?? "");
  const [expanded, setExpanded] = useState<string | null>(null);
  const [cancelRequested, setCancelRequested] = useState(false);
  const debounce = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    clearPlanError();
    void loadView();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    if (!scanning) setCancelRequested(false);
  }, [scanning]);
  useEffect(
    () => () => {
      if (debounce.current) clearTimeout(debounce.current);
    },
    []
  );

  const items = useMemo(() => view?.query.items ?? [], [view]);
  const loaded = view?.loaded === true;
  const total = view?.query.total ?? 0;
  const limit = view?.query.limit ?? 200;
  const offset = view?.query.offset ?? 0;
  const totalPages = Math.max(1, Math.ceil(total / limit));
  const page = Math.floor(offset / limit) + 1;

  const pageSelectable = useMemo(
    () => items.filter((f) => f.selectable && !f.protected).map((f) => f.id),
    [items]
  );
  const pageSelectedCount = pageSelectable.filter((id) =>
    selected.has(id)
  ).length;
  const allPageSelected =
    pageSelectable.length > 0 && pageSelectedCount === pageSelectable.length;
  const selectedVisible = items.filter((f) => selected.has(f.id)).length;
  const hiddenSelected = Math.max(0, selected.size - selectedVisible);

  const applyFilter = (patch: Partial<LargeQuery>) => {
    void setQuery({ ...patch, offset: 0 });
  };

  const goToOffset = (nextOffset: number) => {
    // Pagination must keep the caller's offset (BUG-01: it used to be reset).
    void setQuery({ offset: Math.max(0, nextOffset) });
  };

  const onSearchChange = (value: string) => {
    setQText(value);
    if (debounce.current) clearTimeout(debounce.current);
    debounce.current = setTimeout(
      () => applyFilter({ query: value || undefined }),
      160
    );
  };

  const doScan = () => {
    setCancelRequested(false);
    void startScan(null);
  };

  const doCancel = () => {
    setCancelRequested(true);
    void cancelScan();
  };

  const reveal = (path: string) => {
    void cleanupApi
      .revealInFinder(path)
      .catch(() => toast("error", t("cleanup.smart.revealFailed")));
  };

  const thresholdValue = useMemo(() => {
    if (query.minSizeBytes === undefined) return "default";
    const mb = Math.round(query.minSizeBytes / (1024 * 1024));
    return String(mb);
  }, [query.minSizeBytes]);

  const renderRow = (f: LargeFile) => {
    const canCheck = f.selectable && !f.protected;
    const open = expanded === f.id;
    const meta = TYPE_ICON[f.fileType] ?? {
      icon: FileText,
      tone: "neutral" as CleanupTone,
    };
    return (
      <li key={f.id}>
        <div className="flex items-center gap-3 border-b border-border px-4 py-3 last:border-b-0 hover:bg-hover">
          <Checkbox
            checked={selected.has(f.id) && canCheck}
            disabled={!canCheck || view?.stale}
            label={f.name}
            onChange={(c) => toggle(f.id, c)}
          />
          <IconBadge
            icon={meta.icon}
            tone={meta.tone}
            className="!size-8 !rounded-lg"
          />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5">
              <span
                className="truncate text-[13px] font-semibold"
                title={f.name}
              >
                {f.name}
              </span>
              {f.protected ? (
                <span className="flex-none text-[11px] text-warning">
                  {t("cleanup.r8.large.protected")}
                </span>
              ) : null}
            </div>
            <div className="mt-0.5 truncate text-[11px] text-text-secondary">
              {f.dir}
            </div>
          </div>
          <div className="cleanup-num hidden w-[100px] text-xs text-text-secondary sm:block">
            {formatDateTime(f.mtimeMs, locale)}
          </div>
          <div className="cleanup-num w-[84px] text-[13px] font-semibold">
            {formatBytes(f.sizeBytes)}
          </div>
          <button
            type="button"
            className="flex size-7 flex-none items-center justify-center rounded-md text-text-muted hover:bg-hover hover:text-text-primary"
            aria-label={t("cleanup.r8.details")}
            aria-expanded={open}
            onClick={() => setExpanded(open ? null : f.id)}
          >
            {open ? (
              <ChevronDown className="size-4" />
            ) : (
              <ChevronRight className="size-4" />
            )}
          </button>
        </div>
        {open ? (
          <div className="border-b border-border bg-card-secondary px-4 py-2.5 text-[11px] text-text-secondary">
            <div className="break-all font-mono text-text-muted">{f.path}</div>
            <div className="mt-1 flex flex-wrap gap-x-3 gap-y-1">
              <span>
                {t("cleanup.large.detailMeta", {
                  alloc: formatBytes(f.sizeBytes),
                  logical: formatBytes(f.logicalBytes),
                  time: formatDateTime(f.mtimeMs, locale),
                  links: f.nlink,
                })}
              </span>
            </div>
            {f.protected && f.protectedReasons.length > 0 ? (
              <div className="mt-1 text-warning">
                {localizeBackendText(f.protectedReasons.join(" · "), locale)}
              </div>
            ) : null}
            {f.warningTags.length > 0 ? (
              <div className="mt-1 text-warning">
                {f.warningTags
                  .map((tag) => localizeBackendText(tag, locale))
                  .join(" · ")}
              </div>
            ) : null}
            <div className="mt-2 flex flex-wrap gap-1.5">
              <Button
                kind="default"
                className="!h-7 !px-2.5 !text-[11px]"
                onClick={() => reveal(f.path)}
              >
                {t("cleanup.r8.reveal")}
              </Button>
              <Button
                kind="default"
                className="!h-7 !px-2.5 !text-[11px]"
                onClick={() =>
                  void cleanupR3Api
                    .openPath(f.path)
                    .catch(() => toast("error", t("cleanup.large.openFailed")))
                }
              >
                {t("cleanup.large.open")}
              </Button>
              <Button
                kind="default"
                className="!h-7 !px-2.5 !text-[11px]"
                onClick={() => {
                  void navigator.clipboard
                    .writeText(f.path)
                    .then(() => toast("success", t("common.copied")))
                    .catch(() => toast("error", t("cleanup.large.openFailed")));
                }}
              >
                {t("cleanup.large.copyPath")}
              </Button>
              <Button
                kind="ghost"
                className="!h-7 !px-2.5 !text-[11px]"
                onClick={() => {
                  void addExclusion(f.path).then((ok) => {
                    if (ok) toast("success", t("cleanup.r8.large.excluded"));
                  });
                }}
              >
                <ShieldOff className="size-3" aria-hidden />
                {t("cleanup.r8.large.exclude")}
              </Button>
            </div>
          </div>
        ) : null}
      </li>
    );
  };

  const headerActions =
    loaded || scanning ? (
      <Button kind="default" disabled={scanning} onClick={doScan}>
        {t("cleanup.r8.rescan")}
      </Button>
    ) : undefined;

  if (scanning && !loaded) {
    return (
      <CleanupPageShell>
        <PageHeader title={t("cleanup.r8.large.title")} />
        <ScanningView
          title={t("cleanup.r8.scanMacTitle")}
          phase={t("cleanup.r8.scanPhaseLarge")}
          detail={t("cleanup.large.scanning", {
            scanned: (view?.job.scanned ?? 0).toLocaleString(),
            matched: view?.job.matched ?? 0,
          })}
          cancelLabel={t("cleanup.r8.stop")}
          cancellingLabel={t("cleanup.r8.stopping")}
          cancelRequested={cancelRequested}
          onCancel={doCancel}
          footnote={t("cleanup.r8.scanFootNote")}
        />
      </CleanupPageShell>
    );
  }

  if (!loaded && !scanning) {
    return (
      <CleanupPageShell>
        <PageHeader
          title={t("cleanup.r8.large.title")}
          actions={headerActions}
        />
        {error ? (
          <div className="cleanup-notice" role="alert">
            {localizeBackendText(error, locale)}
          </div>
        ) : null}
        <EmptyState
          icon={FileSearch}
          title={t("cleanup.r8.large.title")}
          description={t("cleanup.r8.large.emptyDesc")}
          actionLabel={t("cleanup.r8.scan")}
          onAction={doScan}
          busy={loading}
          footnote={t("cleanup.r8.scanDefaultHint")}
        />
      </CleanupPageShell>
    );
  }

  const notFreed = t("cleanup.r8.large.selectedHint");

  return (
    <CleanupPageShell
      footer={
        loaded ? (
          <SelectionBar
            selectedText={t("cleanup.r8.selected", {
              n: selected.size,
              size: formatBytes(selectedBytes),
            })}
            hint={
              hiddenSelected > 0
                ? `${t("cleanup.r8.hiddenSelected", {
                    n: hiddenSelected,
                  })} · ${notFreed}`
                : notFreed
            }
            onClear={clearSel}
            clearLabel={t("cleanup.r8.clearSelection")}
            actionLabel={t("cleanup.r8.cleanSelected")}
            onAction={() => void createPlan()}
            busy={planBusy}
            disabled={selected.size === 0 || view?.stale === true}
          />
        ) : undefined
      }
    >
      <PageHeader title={t("cleanup.r8.large.title")} actions={headerActions} />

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
          text={t("cleanup.r8.scanPhaseLarge")}
          detail={t("cleanup.large.scanning", {
            scanned: (view?.job.scanned ?? 0).toLocaleString(),
            matched: view?.job.matched ?? 0,
          })}
          cancelLabel={t("cleanup.r8.stop")}
          cancellingLabel={t("cleanup.r8.stopping")}
          cancelRequested={cancelRequested}
          onCancel={doCancel}
        />
      ) : null}

      {view?.stale ? (
        <div className="cleanup-notice items-center" role="status">
          <span className="flex-1">{t("cleanup.large.staleBanner")}</span>
          <Button
            kind="default"
            className="!h-7"
            disabled={scanning}
            onClick={doScan}
          >
            {t("cleanup.r8.rescan")}
          </Button>
        </div>
      ) : null}
      {view?.cancelled ? (
        <div className="cleanup-notice" role="status">
          {t("cleanup.large.cancelledBanner")}
        </div>
      ) : null}
      {(view?.warnings.length ?? 0) > 0 ||
      (view?.invalidRoots.length ?? 0) > 0 ? (
        <div className="cleanup-notice" role="status">
          {localizeBackendText(
            view?.warnings[0] ?? view?.invalidRoots[0] ?? "",
            locale
          )}
          {(view?.warnings.length ?? 0) > 1
            ? ` (+${(view?.warnings.length ?? 0) - 1})`
            : ""}
        </div>
      ) : null}

      {view && loaded ? (
        <>
          <SummaryBar
            main={formatBytes(view.query.allTotalBytes)}
            label={t("cleanup.r8.large.summaryLabel")}
            parts={[
              {
                value: String(view.totalFound),
                label: t("cleanup.r8.smart.itemsLabel"),
              },
              {
                value: String(view.query.total),
                label: t("cleanup.r8.dev.colCleanable"),
              },
            ]}
            icon={FileSearch}
            tone="amber"
          />

          <Toolbar>
            <SearchInput
              value={qText}
              onChange={onSearchChange}
              placeholder={t("cleanup.r8.searchName")}
            />
            <select
              className="cleanup-select"
              aria-label={t("cleanup.r8.large.thresholdAll")}
              value={thresholdValue}
              onChange={(e) => {
                const v = e.target.value;
                applyFilter({
                  minSizeBytes:
                    v === "default" ? undefined : Number(v) * 1024 * 1024,
                });
              }}
            >
              <option value="default">
                {t("cleanup.r8.large.defaultThreshold", {
                  size: formatBytes(view.minSizeBytes),
                })}
              </option>
              {SIZE_PRESETS_MB.map((mb) => (
                <option key={mb} value={String(mb)}>
                  {t("cleanup.r8.large.thresholdAbove", {
                    size: formatBytes(mb * 1024 * 1024),
                  })}
                </option>
              ))}
            </select>
            <select
              className="cleanup-select"
              aria-label={t("cleanup.large.typeFilter")}
              value={query.typeFilter ?? "all"}
              onChange={(e) =>
                applyFilter({
                  typeFilter:
                    e.target.value === "all" ? undefined : e.target.value,
                })
              }
            >
              <option value="all">{t("cleanup.large.allTypes")}</option>
              {view.typeKeys.map((k) => (
                <option key={k} value={k}>
                  {t(fileTypeKey(k), k)}
                </option>
              ))}
            </select>
            <select
              className="cleanup-select"
              aria-label={t("cleanup.r8.sortSize")}
              value={query.sort ?? "size_desc"}
              onChange={(e) => applyFilter({ sort: e.target.value })}
            >
              <option value="size_desc">
                {t("cleanup.r8.large.sortSizeDesc")}
              </option>
              <option value="size_asc">
                {t("cleanup.r8.large.sortSizeAsc")}
              </option>
              <option value="mtime_desc">
                {t("cleanup.r8.large.sortRecent")}
              </option>
              <option value="name">{t("cleanup.r8.large.sortName")}</option>
            </select>
            <Button
              kind="ghost"
              disabled={pageSelectable.length === 0}
              onClick={() => setPageSelection(pageSelectable, !allPageSelected)}
            >
              {allPageSelected
                ? t("cleanup.r8.clearSelection")
                : t("cleanup.r8.large.selectPage")}
            </Button>
          </Toolbar>

          {loading && items.length === 0 ? (
            <div className="cleanup-panel flex items-center gap-2 px-4 py-8 text-sm text-text-secondary">
              <span className="spinner" aria-hidden />
              {t("cleanup.large.loading")}
            </div>
          ) : items.length === 0 ? (
            <div className="cleanup-panel px-6 py-12 text-center">
              <div className="text-sm font-medium">
                {view.totalFound === 0
                  ? t("cleanup.large.emptyTitle")
                  : t("cleanup.r8.large.noResults")}
              </div>
            </div>
          ) : (
            <>
              <div className="cleanup-panel">
                <div className="flex items-center gap-3 border-b border-border bg-card-secondary px-4 py-2 text-[11px] text-text-muted">
                  <span className="w-[15px]" />
                  <span className="w-[35px]" />
                  <span className="min-w-0 flex-1">
                    {t("cleanup.r8.large.colFile")}
                  </span>
                  <span className="hidden w-[100px] text-right sm:block">
                    {t("cleanup.r8.large.colModified")}
                  </span>
                  <span className="w-[84px] text-right">
                    {t("cleanup.r8.large.colSize")}
                  </span>
                  <span className="w-7" />
                </div>
                <ul>{items.map(renderRow)}</ul>
              </div>

              <div className="mt-3 flex items-center justify-between gap-3 text-xs text-text-secondary">
                <span>
                  {t("cleanup.r8.large.pageInfo", {
                    page,
                    pages: totalPages,
                    total,
                  })}
                </span>
                <div className="flex gap-1.5">
                  <Button
                    kind="default"
                    disabled={page <= 1 || loading}
                    onClick={() => goToOffset(offset - limit)}
                  >
                    {t("cleanup.r8.large.prev")}
                  </Button>
                  <Button
                    kind="default"
                    disabled={page >= totalPages || loading}
                    onClick={() => goToOffset(offset + limit)}
                  >
                    {t("cleanup.r8.large.next")}
                  </Button>
                </div>
              </div>
            </>
          )}
        </>
      ) : null}
    </CleanupPageShell>
  );
}

export default LargeFilesPage;
