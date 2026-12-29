import { useEffect, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Eye,
  FileSearch,
  FolderPlus,
  RefreshCw,
  ShieldOff,
  X,
} from "lucide-react";
import { Button, Notice, Tag } from "@/components/ui";
import { Checkbox } from "@/components/cleanup/Bits";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import { cleanupR3Api } from "@/lib/cleanupR3Api";
import {
  formatBytes,
  formatDateTime,
  localizeBackendText,
} from "@/lib/cleanupFormat";
import { fileTypeKey, largeTagKey } from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanupDisk } from "@/store/cleanupDisk";
import { useCleanup } from "@/store/cleanup";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { LargeFile, LargeQuery } from "@/types/cleanupR3";

export function LargeFilesPage() {
  const { t, locale } = useI18n();
  const view = useCleanupDisk((s) => s.large);
  const loading = useCleanupDisk((s) => s.largeLoading);
  const error = useCleanupDisk((s) => s.largeError);
  const scanning = useCleanupDisk((s) => s.largeScanning);
  const roots = useCleanupDisk((s) => s.largeRoots);
  const query = useCleanupDisk((s) => s.largeQuery);
  const selected = useCleanupDisk((s) => s.largeSelected);
  const selectedBytes = useCleanupDisk((s) => s.largeSelectedBytes);
  const loadView = useCleanupDisk((s) => s.loadLargeView);
  const addRoot = useCleanupDisk((s) => s.addLargeRoot);
  const removeRoot = useCleanupDisk((s) => s.removeLargeRoot);
  const startScan = useCleanupDisk((s) => s.startLargeScan);
  const cancelScan = useCleanupDisk((s) => s.cancelLargeScan);
  const setQuery = useCleanupDisk((s) => s.setLargeQuery);
  const toggle = useCleanupDisk((s) => s.toggleLarge);
  const selectAll = useCleanupDisk((s) => s.selectAllLarge);
  const clearSel = useCleanupDisk((s) => s.clearLargeSelection);
  const createPlan = useCleanupDisk((s) => s.createLargePlan);
  const addExclusion = useCleanupDisk((s) => s.addLargeExclusion);
  const disk = useCleanupDisk((s) => s.disk);
  const settings = useCleanup((s) => s.settings);
  const planBusy = useCleanupR3((s) => s.filePlanBusy);
  const planError = useCleanupR3((s) => s.filePlanError);
  const clearPlanError = useCleanupR3((s) => s.clearFilePlanError);
  const [rootInput, setRootInput] = useState("");
  const [minMb, setMinMb] = useState<string>(() =>
    String(settings?.largeFileThresholdMb ?? 500)
  );
  const thresholdTouched = useRef(false);
  useEffect(() => {
    if (!thresholdTouched.current && settings?.largeFileThresholdMb != null) {
      setMinMb(String(settings.largeFileThresholdMb));
    }
  }, [settings?.largeFileThresholdMb]);
  const [qText, setQText] = useState(query.query ?? "");
  const [timeSel, setTimeSel] = useState<string>(() => {
    if (!query.modifiedAfterMs) return "all";
    const days = (Date.now() - query.modifiedAfterMs) / 86_400_000;
    for (const d of [7, 30, 90, 365]) {
      if (Math.abs(days - d) < 0.5) return String(d);
    }
    return "all";
  });
  const [expanded, setExpanded] = useState<string | null>(null);
  const debounce = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    clearPlanError();
    void loadView(query);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(
    () => () => {
      if (debounce.current) clearTimeout(debounce.current);
    },
    []
  );

  const items = view?.query.items ?? [];
  const selectedIds = [...selected];
  const totalPages = view
    ? Math.max(1, Math.ceil(view.query.total / view.query.limit))
    : 1;
  const page = view ? Math.floor(view.query.offset / view.query.limit) + 1 : 1;
  const selectableOnPage = items
    .filter((f) => f.selectable && !f.protected)
    .map((f) => f.id);
  const allPageSelected =
    selectableOnPage.length > 0 &&
    selectableOnPage.every((id) => selected.has(id));

  const addPicked = async () => {
    try {
      const picked = await cleanupApi.pickFolder();
      if (picked) addRoot(picked);
    } catch {
      toast("error", t("cleanup.disk.pickFailed"));
    }
  };

  const addTyped = () => {
    const p = rootInput.trim();
    if (!p) return;
    if (!p.startsWith("/")) {
      toast("error", t("cleanup.large.absPathRequired"));
      return;
    }
    addRoot(p);
    setRootInput("");
  };

  const applyQuery = (patch: Partial<LargeQuery>) => {
    void setQuery({ ...patch, offset: 0 });
  };

  const onSearchChange = (value: string) => {
    setQText(value);
    if (debounce.current) clearTimeout(debounce.current);
    debounce.current = setTimeout(
      () => applyQuery({ query: value || undefined }),
      320
    );
  };

  const doScan = (overrideMin?: number | null) => {
    const mb =
      overrideMin !== undefined
        ? overrideMin
        : minMb === ""
          ? null
          : Number(minMb);
    if (mb !== null && (!Number.isFinite(mb) || mb < 1 || mb > 102400)) {
      toast("error", t("cleanup.large.invalidThreshold"));
      return;
    }
    void startScan(mb);
  };

  const reveal = (path: string) => {
    void cleanupApi
      .revealInFinder(path)
      .catch(() => toast("error", t("cleanup.smart.revealFailed")));
  };

  const renderRow = (f: LargeFile) => {
    const canCheck = f.selectable && !f.protected;
    const open = expanded === f.id;
    return (
      <li key={f.id} className="px-3 py-2">
        <div className="flex items-start gap-2">
          <div className="mt-0.5">
            <Checkbox
              checked={selected.has(f.id) && canCheck}
              disabled={!canCheck}
              label={f.name}
              onChange={(c) => toggle(f.id, c)}
            />
          </div>
          <button
            type="button"
            className="min-w-0 flex-1 text-left"
            onClick={() => setExpanded(open ? null : f.id)}
          >
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="truncate text-[13px] font-medium" title={f.name}>
                {f.name}
              </span>
              <Tag tone="neutral">{t(fileTypeKey(f.fileType), f.fileType)}</Tag>
              {f.protected && (
                <Tag tone="bad">{t("cleanup.large.protectedTag")}</Tag>
              )}
              {f.warningTags
                .map((tag) => localizeBackendText(tag, locale))
                .map((tag) => (
                  <Tag key={tag} tone="warn">
                    {t(largeTagKey(tag), tag)}
                  </Tag>
                ))}
            </div>
            <div
              className="truncate font-mono text-[11px] text-text-muted"
              title={f.path}
            >
              {f.dir}
            </div>
            {f.protected && f.protectedReasons.length > 0 && (
              <div className="mt-0.5 text-[11px] text-warning">
                {localizeBackendText(f.protectedReasons.join(" · "), locale)}
              </div>
            )}
          </button>
          <div className="flex flex-none items-center gap-2 text-right">
            <div>
              <div className="text-xs font-semibold tabular-nums">
                {formatBytes(f.sizeBytes)}
              </div>
              <div className="text-[11px] tabular-nums text-text-muted">
                {f.logicalBytes !== f.sizeBytes
                  ? t("cleanup.large.logicalShort", {
                      size: formatBytes(f.logicalBytes),
                    })
                  : formatDateTime(f.mtimeMs, locale)}
              </div>
            </div>
            <Button
              kind="ghost"
              className="h-6 px-1.5"
              onClick={() => setExpanded(open ? null : f.id)}
              aria-label={t("cleanup.smart.details")}
            >
              {open ? (
                <ChevronDown className="size-3.5" />
              ) : (
                <ChevronRight className="size-3.5" />
              )}
            </Button>
          </div>
        </div>
        {open && (
          <div className="mt-1.5 ml-6 rounded-md bg-card-secondary px-2.5 py-1.5 text-[11px] text-text-secondary">
            <div className="truncate font-mono" title={f.path}>
              {f.path}
            </div>
            <div className="mt-0.5 tabular-nums">
              {t("cleanup.large.detailMeta", {
                alloc: formatBytes(f.sizeBytes),
                logical: formatBytes(f.logicalBytes),
                time: formatDateTime(f.mtimeMs, locale),
                links: f.nlink,
              })}
            </div>
            <div className="mt-1.5 flex flex-wrap gap-1.5">
              <Button
                kind="default"
                className="h-6 px-2 text-[11px]"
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
                className="h-6 px-2 text-[11px]"
                onClick={() => reveal(f.path)}
              >
                <Eye className="size-3" />
                {t("cleanup.apps.reveal")}
              </Button>
              <Button
                kind="ghost"
                className="h-6 px-2 text-[11px]"
                onClick={() =>
                  void cleanupR3Api
                    .quicklook(f.path)
                    .catch(() =>
                      toast("error", t("cleanup.large.quicklookFailed"))
                    )
                }
              >
                {t("cleanup.large.quicklook")}
              </Button>
              <Button
                kind="ghost"
                className="h-6 px-2 text-[11px]"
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
                className="h-6 px-2 text-[11px]"
                onClick={() => {
                  void addExclusion(f.path).then((ok) => {
                    if (ok) toast("success", t("cleanup.large.excluded"));
                  });
                }}
              >
                <ShieldOff className="size-3" />
                {t("cleanup.large.exclude")}
              </Button>
            </div>
            <div className="mt-1 text-text-muted">
              {t("cleanup.large.rowSafetyHint")}
            </div>
          </div>
        )}
      </li>
    );
  };

  const prefs = view?.sizePresets ?? [];
  const presetLabels: Record<number, string> = {
    104857600: "100 MB",
    524288000: "500 MB",
    1073741824: "1 GB",
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-5">
      <div className="mx-auto max-w-[1320px] pb-8 pt-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2 className="text-[17px] font-semibold">
              {t("cleanup.large.title")}
            </h2>
            <p className="mt-0.5 text-xs text-text-secondary">
              {t("cleanup.large.subtitle")}
            </p>
          </div>
          <div className="flex items-center gap-2">
            {scanning && (
              <Button kind="default" onClick={() => void cancelScan()}>
                {t("cleanup.scan_cancel")}
              </Button>
            )}
            <Button
              kind="primary"
              busy={scanning}
              disabled={roots.length === 0}
              onClick={() => doScan()}
            >
              <RefreshCw className="size-3.5" />
              {view?.loaded
                ? t("cleanup.large.rescan")
                : t("cleanup.large.scan")}
            </Button>
          </div>
        </div>

        <div className="mt-3">
          <Notice tone="warn">{t("cleanup.large.notice")}</Notice>
        </div>
        {error && (
          <div className="mt-3">
            <Notice tone="bad">{error}</Notice>
          </div>
        )}
        {planError && (
          <div className="mt-3">
            <Notice tone="bad">
              {t(`cleanup.error.${planError.code}`, "") || planError.message}
            </Notice>
          </div>
        )}

        <div className="mt-3 rounded-lg border border-border bg-card px-3 py-2.5">
          <div className="text-[13px] font-semibold">
            {t("cleanup.large.pageTitle")}
          </div>
          <div className="mt-1.5 flex flex-wrap gap-1.5">
            {roots.length === 0 ? (
              <span className="text-xs text-text-muted">
                {t("cleanup.large.noRoots")}
              </span>
            ) : (
              roots.map((r) => (
                <span
                  key={r}
                  className="flex max-w-full items-center gap-1 rounded-md bg-selected px-2 py-0.5 font-mono text-[11px]"
                >
                  <span className="truncate" title={r}>
                    {r}
                  </span>
                  <button
                    type="button"
                    aria-label={t("cleanup.large.removeRoot", { path: r })}
                    onClick={() => removeRoot(r)}
                    className="rounded p-0.5 hover:bg-hover"
                  >
                    <X className="size-3" />
                  </button>
                </span>
              ))
            )}
          </div>
          <div className="mt-2 flex flex-wrap items-center gap-2">
            <Button kind="default" onClick={() => void addPicked()}>
              <FolderPlus className="size-3.5" />
              {t("cleanup.large.addFolder")}
            </Button>
            <div className="flex items-center gap-1">
              <input
                type="text"
                value={rootInput}
                onChange={(e) => setRootInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") addTyped();
                }}
                placeholder={t("cleanup.disk.pathPlaceholder")}
                aria-label={t("cleanup.large.addPathLabel")}
                className="h-8 w-[240px] rounded-md border border-border bg-bg px-2 font-mono text-xs"
              />
              <Button
                kind="default"
                disabled={!rootInput.trim()}
                onClick={addTyped}
              >
                {t("cleanup.large.addPath")}
              </Button>
            </div>
            {disk?.meta?.root && !roots.includes(disk.meta.root) && (
              <Button kind="ghost" onClick={() => addRoot(disk.meta!.root)}>
                {t("cleanup.large.useDiskRoot")}
              </Button>
            )}
            <label className="ml-auto flex items-center gap-1.5 text-xs text-text-secondary">
              {t("cleanup.large.threshold")}
              <select
                aria-label={t("cleanup.large.threshold")}
                value={minMb}
                onChange={(e) => {
                  thresholdTouched.current = true;
                  setMinMb(e.target.value);
                }}
                className="h-8 rounded-md border border-border bg-bg px-1.5 text-xs"
              >
                <option value="">{t("cleanup.large.thresholdSetting")}</option>
                {prefs.map((p) => (
                  <option key={p} value={String(Math.round(p / 1048576))}>
                    {presetLabels[p] ?? formatBytes(p)}
                  </option>
                ))}
                {minMb !== "" &&
                  !prefs.some(
                    (p) => String(Math.round(p / 1048576)) === minMb
                  ) && <option value={minMb}>{minMb} MB</option>}
              </select>
              <input
                type="number"
                min={1}
                max={102400}
                value={minMb}
                onChange={(e) => setMinMb(e.target.value)}
                aria-label={t("cleanup.large.thresholdCustom")}
                className="h-8 w-20 rounded-md border border-border bg-bg px-1.5 text-xs tabular-nums"
              />
              MB
            </label>
          </div>
        </div>

        {scanning && (
          <div className="mt-3 rounded-lg border border-border bg-card px-3 py-2.5">
            <div className="flex items-center gap-2 text-xs">
              <span className="spinner" aria-hidden="true" />
              {t("cleanup.large.scanning", {
                scanned: (view?.job.scanned ?? 0).toLocaleString(),
                matched: view?.job.matched ?? 0,
              })}
              <span className="ml-auto tabular-nums text-text-muted">
                {((view?.job.elapsedMs ?? 0) / 1000).toFixed(1)}s
              </span>
            </div>
            <div className="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-hover">
              <div className="h-full w-1/3 animate-pulse rounded-full bg-accent" />
            </div>
          </div>
        )}

        {view?.loaded && !scanning && (
          <>
            {view.stale && (
              <div className="mt-3">
                <Notice
                  tone="warn"
                  action={
                    <Button kind="default" onClick={() => doScan()}>
                      {t("cleanup.large.rescan")}
                    </Button>
                  }
                >
                  {t("cleanup.large.staleBanner")}
                </Notice>
              </div>
            )}
            {view.cancelled && (
              <div className="mt-3">
                <Notice tone="warn">
                  {t("cleanup.large.cancelledBanner")}
                </Notice>
              </div>
            )}
            {view.invalidRoots.length > 0 && (
              <div className="mt-3">
                <Notice tone="warn">
                  {view.invalidRoots.map((r, i) => (
                    <div key={i}>{r}</div>
                  ))}
                </Notice>
              </div>
            )}
            {view.warnings.length > 0 && (
              <div className="mt-3 flex flex-col gap-2">
                {view.warnings.map((w, i) => (
                  <Notice key={i} tone="warn">
                    {localizeBackendText(w, locale)}
                  </Notice>
                ))}
              </div>
            )}
            <div className="mt-3 grid grid-cols-2 gap-2 sm:grid-cols-4">
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.large.statFound")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {view.totalFound}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.large.statFoundHint", {
                    n: view.scannedFiles.toLocaleString(),
                  })}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.large.statFiltered")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {view.query.total}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.large.statFilteredHint", {
                    size: formatBytes(view.query.allTotalBytes),
                  })}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.large.statSelectable")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {formatBytes(view.query.selectableTotalBytes)}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.large.statSelectableHint")}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.large.statThreshold")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {formatBytes(view.minSizeBytes)}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.large.statDuration", {
                    s: (view.durationMs / 1000).toFixed(1),
                  })}
                </div>
              </div>
            </div>

            <div className="mt-3 flex flex-wrap items-center gap-2">
              <input
                type="search"
                value={qText}
                onChange={(e) => onSearchChange(e.target.value)}
                placeholder={t("cleanup.large.searchPlaceholder")}
                aria-label={t("cleanup.large.searchPlaceholder")}
                className="h-8 min-w-[180px] flex-1 rounded-md border border-border bg-card px-2 text-[13px]"
              />
              <select
                aria-label={t("cleanup.large.typeFilter")}
                value={query.typeFilter ?? "all"}
                onChange={(e) =>
                  applyQuery({
                    typeFilter:
                      e.target.value === "all" ? undefined : e.target.value,
                  })
                }
                className="h-8 rounded-md border border-border bg-card px-2 text-xs"
              >
                <option value="all">{t("cleanup.large.allTypes")}</option>
                {view.typeKeys.map((k) => (
                  <option key={k} value={k}>
                    {t(fileTypeKey(k), k)}
                  </option>
                ))}
              </select>
              <select
                aria-label={t("cleanup.large.timeFilter")}
                value={timeSel}
                onChange={(e) => {
                  const v = e.target.value;
                  setTimeSel(v);
                  if (v === "all") applyQuery({ modifiedAfterMs: undefined });
                  else {
                    const days = Number(v);
                    applyQuery({
                      modifiedAfterMs: Date.now() - days * 86_400_000,
                    });
                  }
                }}
                className="h-8 rounded-md border border-border bg-card px-2 text-xs"
              >
                <option value="all">{t("cleanup.large.timeAll")}</option>
                <option value="7">{t("cleanup.large.time7d")}</option>
                <option value="30">{t("cleanup.large.time30d")}</option>
                <option value="90">{t("cleanup.large.time90d")}</option>
                <option value="365">{t("cleanup.large.time365d")}</option>
              </select>
              <select
                aria-label={t("cleanup.large.sortLabel")}
                value={query.sort ?? "size_desc"}
                onChange={(e) => applyQuery({ sort: e.target.value })}
                className="h-8 rounded-md border border-border bg-card px-2 text-xs"
              >
                <option value="size_desc">
                  {t("cleanup.large.sortSizeDesc")}
                </option>
                <option value="size_asc">
                  {t("cleanup.large.sortSizeAsc")}
                </option>
                <option value="mtime_desc">
                  {t("cleanup.large.sortMtimeDesc")}
                </option>
                <option value="mtime_asc">
                  {t("cleanup.large.sortMtimeAsc")}
                </option>
                <option value="name">{t("cleanup.large.sortName")}</option>
              </select>
              <Button
                kind="ghost"
                disabled={selectableOnPage.length === 0}
                onClick={() => (allPageSelected ? clearSel() : selectAll())}
              >
                {allPageSelected
                  ? t("cleanup.large.clearSelection")
                  : t("cleanup.large.selectPage")}
              </Button>
            </div>

            {loading && items.length === 0 ? (
              <div className="mt-4 flex items-center gap-2 rounded-lg border border-border bg-card px-4 py-6 text-sm text-text-secondary">
                <span className="spinner" aria-hidden="true" />
                {t("cleanup.large.loading")}
              </div>
            ) : items.length === 0 ? (
              <div className="mt-4 flex flex-col items-center gap-1.5 rounded-lg border border-border bg-card px-6 py-10 text-center">
                <FileSearch
                  className="size-5 text-text-muted"
                  aria-hidden="true"
                />
                <h3 className="text-sm font-semibold">
                  {t("cleanup.large.emptyTitle")}
                </h3>
                <p className="text-xs text-text-secondary">
                  {view.totalFound === 0
                    ? t("cleanup.large.emptyDesc")
                    : t("cleanup.large.noMatch")}
                </p>
              </div>
            ) : (
              <>
                <ul className="mt-3 divide-y divide-border overflow-hidden rounded-lg border border-border bg-card">
                  {items.map(renderRow)}
                </ul>
                <div className="mt-2 flex items-center justify-between text-xs text-text-secondary">
                  <span>
                    {t("cleanup.large.pageInfo", {
                      page,
                      pages: totalPages,
                      total: view.query.total,
                    })}
                  </span>
                  <div className="flex gap-1.5">
                    <Button
                      kind="default"
                      disabled={page <= 1}
                      onClick={() =>
                        applyQuery({
                          offset: Math.max(
                            0,
                            view.query.offset - view.query.limit
                          ),
                        })
                      }
                    >
                      {t("cleanup.large.prevPage")}
                    </Button>
                    <Button
                      kind="default"
                      disabled={page >= totalPages}
                      onClick={() =>
                        applyQuery({
                          offset: view.query.offset + view.query.limit,
                        })
                      }
                    >
                      {t("cleanup.large.nextPage")}
                    </Button>
                  </div>
                </div>
              </>
            )}

            <div className="mt-4 flex flex-wrap items-center gap-2 border-t border-border pt-3">
              <div className="text-xs text-text-secondary">
                {t("cleanup.large.selectionSummary", {
                  n: selectedIds.length,
                  size: formatBytes(selectedBytes),
                })}
              </div>
              <div className="ml-auto flex items-center gap-2">
                <span className="text-[11px] text-text-muted">
                  {t("cleanup.large.notFreedHint")}
                </span>
                <Button
                  kind="primary"
                  busy={planBusy}
                  disabled={selectedIds.length === 0 || view.stale}
                  onClick={() => void createPlan()}
                >
                  {t("cleanup.large.createPlan", { n: selectedIds.length })}
                </Button>
              </div>
            </div>
          </>
        )}

        {!view?.loaded && !scanning && !loading && (
          <div className="mt-6 flex flex-col items-center gap-2 rounded-lg border border-border bg-card px-6 py-12 text-center">
            <FileSearch className="size-6 text-text-muted" aria-hidden="true" />
            <h3 className="text-sm font-semibold">
              {t("cleanup.large.emptyTitle")}
            </h3>
            <p className="max-w-[480px] text-xs text-text-secondary">
              {t("cleanup.large.introDesc")}
            </p>
            <Button
              kind="primary"
              disabled={roots.length === 0}
              onClick={() => doScan()}
            >
              {t("cleanup.large.scan")}
            </Button>
          </div>
        )}
      </div>
    </div>
  );
}

export default LargeFilesPage;
