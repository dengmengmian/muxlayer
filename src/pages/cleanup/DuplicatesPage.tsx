import { useEffect, useRef, useState } from "react";
import {
  Copy,
  ExternalLink,
  FolderPlus,
  Link2,
  RefreshCw,
  Search,
  ShieldCheck,
  X,
} from "lucide-react";
import { Button, Notice, Tag } from "@/components/ui";
import { Checkbox } from "@/components/cleanup/Bits";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import {
  formatBytes,
  formatDateTime,
  localizeBackendText,
} from "@/lib/cleanupFormat";
import { largeTagKey } from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanupDisk } from "@/store/cleanupDisk";
import { useCleanup } from "@/store/cleanup";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { DupGroup } from "@/types/cleanupR3";
import { cn } from "@/lib/utils";

function phaseKey(phase: string): string {
  return `cleanup.dupes.phase.${phase}`;
}

export function DuplicatesPage() {
  const { t, locale } = useI18n();
  const view = useCleanupDisk((s) => s.dupes);
  const loading = useCleanupDisk((s) => s.dupesLoading);
  const error = useCleanupDisk((s) => s.dupesError);
  const scanning = useCleanupDisk((s) => s.dupesScanning);
  const roots = useCleanupDisk((s) => s.dupesRoots);
  const query = useCleanupDisk((s) => s.dupesQuery);
  const offset = useCleanupDisk((s) => s.dupesOffset);
  const keepMap = useCleanupDisk((s) => s.dupesKeep);
  const selected = useCleanupDisk((s) => s.dupesSelected);
  const loadView = useCleanupDisk((s) => s.loadDupesView);
  const addRoot = useCleanupDisk((s) => s.addDupesRoot);
  const removeRoot = useCleanupDisk((s) => s.removeDupesRoot);
  const startScan = useCleanupDisk((s) => s.startDupesScan);
  const cancelScan = useCleanupDisk((s) => s.cancelDupesScan);
  const setQuery = useCleanupDisk((s) => s.setDupesQuery);
  const setKeep = useCleanupDisk((s) => s.setDupesKeep);
  const toggleCopy = useCleanupDisk((s) => s.toggleDupesCopy);
  const selectGroup = useCleanupDisk((s) => s.selectGroupRemovable);
  const clearSel = useCleanupDisk((s) => s.clearDupesSelection);
  const createPlan = useCleanupDisk((s) => s.createDupesPlan);
  const disk = useCleanupDisk((s) => s.disk);
  const settings = useCleanup((s) => s.settings);
  const planBusy = useCleanupR3((s) => s.filePlanBusy);
  const planError = useCleanupR3((s) => s.filePlanError);
  const clearPlanError = useCleanupR3((s) => s.clearFilePlanError);
  const [rootInput, setRootInput] = useState("");
  const [minMb, setMinMb] = useState<string>(() =>
    String(settings?.duplicateMinSizeMb ?? 4)
  );
  const thresholdTouched = useRef(false);
  useEffect(() => {
    if (!thresholdTouched.current && settings?.duplicateMinSizeMb != null) {
      setMinMb(String(settings.duplicateMinSizeMb));
    }
  }, [settings?.duplicateMinSizeMb]);
  const [qText, setQText] = useState(query);
  const [shownCopies, setShownCopies] = useState<Record<string, number>>({});
  const [expanded, setExpanded] = useState<string | null>(null);
  const debounce = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    clearPlanError();
    void loadView();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(
    () => () => {
      if (debounce.current) clearTimeout(debounce.current);
    },
    []
  );

  const groups = view?.groups ?? [];
  const selectedKeys = [...selected];
  const selectedGroups = new Set(
    selectedKeys.map((k) => k.slice(0, k.indexOf(":")))
  );
  let selectedBytes = 0;
  let skippedKeep = 0;
  for (const g of groups) {
    const keep = keepMap[g.id] ?? g.copies[g.keepIndex]?.path ?? "";
    for (const c of g.copies) {
      if (selected.has(`${g.id}:${c.path}`) && c.path !== keep)
        selectedBytes += c.allocatedBytes;
      if (selected.has(`${g.id}:${keep}`)) skippedKeep += 1;
    }
  }
  const totalPages = view
    ? Math.max(1, Math.ceil(view.totalGroups / view.limit))
    : 1;
  const page = Math.floor(offset / (view?.limit ?? 20)) + 1;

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

  const doScan = () => {
    const mb = minMb === "" ? null : Number(minMb);
    if (mb !== null && (!Number.isFinite(mb) || mb < 0 || mb > 102400)) {
      toast("error", t("cleanup.dupes.invalidThreshold"));
      return;
    }
    void startScan(mb);
  };

  const onSearch = (value: string) => {
    setQText(value);
    if (debounce.current) clearTimeout(debounce.current);
    debounce.current = setTimeout(() => setQuery(value), 320);
  };

  const reveal = (path: string) => {
    void cleanupApi
      .revealInFinder(path)
      .catch(() => toast("error", t("cleanup.smart.revealFailed")));
  };

  const renderGroup = (group: DupGroup) => {
    const keepPath =
      keepMap[group.id] ??
      group.copies[group.keepIndex]?.path ??
      group.copies[0]?.path ??
      "";
    const open = expanded === group.id;
    const removable = group.copies.filter(
      (c) => c.path !== keepPath && c.selectable
    );
    const selectedInGroup = removable.filter((c) =>
      selected.has(`${group.id}:${c.path}`)
    ).length;
    return (
      <section
        key={group.id}
        className="overflow-hidden rounded-lg border border-border bg-card"
      >
        <div className="flex flex-wrap items-center gap-2 border-b border-border px-3 py-2.5">
          <Copy className="size-4 text-text-secondary" aria-hidden="true" />
          <div className="min-w-0">
            <div className="text-[13px] font-semibold">
              {t("cleanup.dupes.groupTitle", {
                n: group.copies.length,
                size: formatBytes(group.sizeBytes),
              })}
            </div>
            <div className="text-[11px] text-text-muted">
              {t("cleanup.dupes.groupMeta", {
                total: formatBytes(group.totalLogicalBytes),
                alloc: formatBytes(group.totalAllocatedBytes),
              })}
              {" · "}
              <span className="font-mono">{group.sha256.slice(0, 12)}…</span>
            </div>
          </div>
          <div className="ml-auto flex items-center gap-1.5">
            <Tag tone="warn">
              {t("cleanup.dupes.estimate", {
                size: formatBytes(group.reclaimableEstimatedBytes),
              })}
            </Tag>
            <Button
              kind="ghost"
              className="h-6 px-1.5"
              onClick={() => setExpanded(open ? null : group.id)}
              aria-label={t("cleanup.smart.details")}
            >
              {open ? t("cleanup.smart.hide") : t("cleanup.smart.details")}
            </Button>
          </div>
        </div>
        {open && (
          <div className="border-b border-border bg-card-secondary px-3 py-1.5 text-[11px] text-text-secondary">
            {t("cleanup.dupes.groupExplain")}
          </div>
        )}
        <ul className="divide-y divide-border">
          {group.copies
            .slice(
              0,
              Math.min(shownCopies[group.id] ?? 60, group.copies.length)
            )
            .map((copy) => {
              const isKeep = copy.path === keepPath;
              const key = `${group.id}:${copy.path}`;
              const checked = selected.has(key);
              return (
                <li
                  key={copy.path}
                  className="flex items-start gap-2 px-3 py-2"
                >
                  <div className="mt-0.5 flex flex-none items-center gap-1">
                    <input
                      type="radio"
                      name={`keep-${group.id}`}
                      aria-label={t("cleanup.dupes.setKeep", {
                        name: copy.name,
                      })}
                      checked={isKeep}
                      onChange={() => setKeep(group.id, copy.path)}
                      className="size-3.5 accent-[var(--color-accent)]"
                    />
                    <Checkbox
                      checked={checked && !isKeep && copy.selectable}
                      disabled={isKeep || !copy.selectable}
                      label={t("cleanup.dupes.selectRemove", {
                        name: copy.name,
                      })}
                      onChange={(c) => toggleCopy(group.id, copy.path, c)}
                    />
                  </div>
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span
                        className="truncate text-[13px] font-medium"
                        title={copy.name}
                      >
                        {copy.name}
                      </span>
                      {isKeep ? (
                        <Tag tone="live">{t("cleanup.dupes.keepTag")}</Tag>
                      ) : checked ? (
                        <Tag tone="warn">{t("cleanup.dupes.removeTag")}</Tag>
                      ) : null}
                      {copy.warningTags
                        .map((tag) => localizeBackendText(tag, locale))
                        .map((tag) => (
                          <Tag key={tag} tone="warn">
                            {t(largeTagKey(tag), tag)}
                          </Tag>
                        ))}
                    </div>
                    <div
                      className="truncate font-mono text-[11px] text-text-muted"
                      title={copy.path}
                    >
                      {copy.path}
                    </div>
                    <div className="text-[11px] text-text-secondary">
                      {formatDateTime(copy.mtimeMs, locale)} ·{" "}
                      {t("cleanup.dupes.allocShort", {
                        size: formatBytes(copy.allocatedBytes),
                      })}
                    </div>
                  </div>
                  <div className="flex flex-none items-center gap-1">
                    <span className="text-xs tabular-nums text-text-secondary">
                      {formatBytes(copy.allocatedBytes)}
                    </span>
                    <Button
                      kind="ghost"
                      className="h-6 px-1"
                      title={t("cleanup.apps.reveal")}
                      onClick={() => reveal(copy.path)}
                    >
                      <ExternalLink className="size-3" />
                    </Button>
                  </div>
                </li>
              );
            })}
          {group.copies.length >
            Math.min(shownCopies[group.id] ?? 60, group.copies.length) && (
            <li className="px-3 py-2 text-center">
              <Button
                kind="ghost"
                className="h-7 px-2 text-[11px]"
                onClick={() => {
                  const cur = shownCopies[group.id] ?? 60;
                  setShownCopies({ ...shownCopies, [group.id]: cur + 120 });
                }}
              >
                {t("cleanup.dupes.showMoreCopies", {
                  shown: Math.min(
                    (shownCopies[group.id] ?? 60) + 120,
                    group.copies.length
                  ),
                  total: group.copies.length,
                })}
              </Button>
            </li>
          )}
        </ul>
        <div className="flex flex-wrap items-center gap-2 border-t border-border px-3 py-2 text-[11px] text-text-secondary">
          <span>
            {t("cleanup.dupes.groupSelected", {
              selected: selectedInGroup,
              removable: removable.length,
            })}
          </span>
          <div className="ml-auto flex gap-1.5">
            <Button
              kind="ghost"
              className="h-6 px-1.5 text-[11px]"
              disabled={removable.length === 0}
              onClick={() => selectGroup(group.id)}
            >
              {t("cleanup.dupes.selectGroup")}
            </Button>
            <Button
              kind="ghost"
              className="h-6 px-1.5 text-[11px]"
              disabled={selectedInGroup === 0}
              onClick={() => {
                for (const c of group.copies) {
                  if (selected.has(`${group.id}:${c.path}`))
                    toggleCopy(group.id, c.path, false);
                }
              }}
            >
              {t("cleanup.dupes.clearGroup")}
            </Button>
          </div>
        </div>
      </section>
    );
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-5">
      <div className="mx-auto max-w-[1320px] pb-8 pt-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2 className="text-[17px] font-semibold">
              {t("cleanup.dupes.title")}
            </h2>
            <p className="mt-0.5 text-xs text-text-secondary">
              {t("cleanup.dupes.subtitle")}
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
              onClick={doScan}
            >
              <RefreshCw className="size-3.5" />
              {view?.loaded
                ? t("cleanup.dupes.rescan")
                : t("cleanup.dupes.scan")}
            </Button>
          </div>
        </div>

        <div className="mt-3">
          <Notice tone="warn">{t("cleanup.dupes.notice")}</Notice>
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
            {t("cleanup.dupes.pageTitle")}
          </div>
          <div className="mt-1.5 flex flex-wrap gap-1.5">
            {roots.length === 0 ? (
              <span className="text-xs text-text-muted">
                {t("cleanup.dupes.noRoots")}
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
              {t("cleanup.dupes.addFolder")}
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
              {t("cleanup.dupes.minSize")}
              <input
                type="number"
                min={0}
                max={102400}
                value={minMb}
                onChange={(e) => {
                  thresholdTouched.current = true;
                  setMinMb(e.target.value);
                }}
                aria-label={t("cleanup.dupes.minSize")}
                className="h-8 w-20 rounded-md border border-border bg-bg px-1.5 text-xs tabular-nums"
              />
              MB
            </label>
          </div>
          <p className="mt-1.5 text-[11px] text-text-muted">
            {t("cleanup.dupes.scopeNote")}
          </p>
        </div>

        {scanning && (
          <div className="mt-3 rounded-lg border border-border bg-card px-3 py-2.5">
            <div className="flex items-center gap-2 text-xs">
              <span className="spinner" aria-hidden="true" />
              {t(
                phaseKey(view?.job.phase ?? "enumerating"),
                view?.job.phase ?? "enumerating"
              )}
              <span className="ml-auto tabular-nums text-text-muted">
                {view?.job.scanned ?? 0}
                {view?.job.total ? ` / ${view.job.total}` : ""}
                {view?.job.bytes ? ` · ${formatBytes(view.job.bytes)}` : ""}
                {" · "}
                {((view?.job.elapsedMs ?? 0) / 1000).toFixed(1)}s
              </span>
            </div>
            <div className="mt-2">
              <div className="h-1.5 w-full overflow-hidden rounded-full bg-hover">
                <div
                  className={cn(
                    "h-full rounded-full bg-accent transition-[width] duration-200",
                    !view?.job.total && "w-1/3 animate-pulse"
                  )}
                  style={
                    view?.job.total
                      ? {
                          width: `${Math.min(100, (view.job.scanned / Math.max(1, view.job.total)) * 100)}%`,
                        }
                      : undefined
                  }
                />
              </div>
            </div>
            <p className="mt-1.5 text-[11px] text-text-muted">
              {t("cleanup.dupes.phaseHint")}
            </p>
          </div>
        )}

        {view?.loaded && !scanning && (
          <>
            {view.stale && (
              <div className="mt-3">
                <Notice
                  tone="warn"
                  action={
                    <Button kind="default" onClick={doScan}>
                      {t("cleanup.dupes.rescan")}
                    </Button>
                  }
                >
                  {t("cleanup.dupes.staleBanner")}
                </Notice>
              </div>
            )}
            {view.cancelled && (
              <div className="mt-3">
                <Notice tone="warn">
                  {t("cleanup.dupes.cancelledBanner")}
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
                  {t("cleanup.dupes.statGroups")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {view.totalGroups}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.dupes.statFiles", { n: view.duplicateFileCount })}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.dupes.statReclaimable")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {formatBytes(view.reclaimableEstimatedBytes)}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.dupes.statEstimateHint")}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.dupes.statScanned")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {view.candidatesScanned.toLocaleString()}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.dupes.statUnconfirmed", {
                    n: view.unconfirmedCount,
                  })}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.dupes.statHardlinks")}
                </div>
                <div className="text-lg font-semibold tabular-nums">
                  {view.totalHardlinkGroups}
                </div>
                <div className="text-[11px] text-text-muted">
                  {t("cleanup.dupes.statHardlinksHint")}
                </div>
              </div>
            </div>
            {view.errors.permissionDenied + view.errors.other > 0 && (
              <p className="mt-2 text-[11px] text-warning">
                {t("cleanup.dupes.errorsHint", {
                  denied: view.errors.permissionDenied,
                  other: view.errors.other,
                })}
              </p>
            )}

            <div className="mt-3 flex flex-wrap items-center gap-2">
              <div className="relative flex min-w-[200px] flex-1 items-center">
                <Search
                  className="pointer-events-none absolute left-2.5 size-3.5 text-text-muted"
                  aria-hidden="true"
                />
                <input
                  type="search"
                  value={qText}
                  onChange={(e) => onSearch(e.target.value)}
                  placeholder={t("cleanup.dupes.searchPlaceholder")}
                  aria-label={t("cleanup.dupes.searchPlaceholder")}
                  className="h-8 w-full rounded-md border border-border bg-card pl-8 pr-2 text-[13px]"
                />
              </div>
              <Button
                kind="ghost"
                disabled={selectedKeys.length === 0}
                onClick={() => clearSel()}
              >
                {t("cleanup.large.clearSelection")}
              </Button>
            </div>

            {loading && groups.length === 0 ? (
              <div className="mt-4 flex items-center gap-2 rounded-lg border border-border bg-card px-4 py-6 text-sm text-text-secondary">
                <span className="spinner" aria-hidden="true" />
                {t("cleanup.dupes.loading")}
              </div>
            ) : groups.length === 0 ? (
              <div className="mt-4 flex flex-col items-center gap-1.5 rounded-lg border border-border bg-card px-6 py-10 text-center">
                <Copy className="size-5 text-text-muted" aria-hidden="true" />
                <h3 className="text-sm font-semibold">
                  {view.totalGroups === 0
                    ? t("cleanup.dupes.emptyTitle")
                    : t("cleanup.dupes.noMatch")}
                </h3>
                <p className="text-xs text-text-secondary">
                  {view.totalGroups === 0
                    ? t("cleanup.dupes.emptyDesc")
                    : t("cleanup.dupes.noMatchDesc")}
                </p>
              </div>
            ) : (
              <>
                <div className="mt-3 flex flex-col gap-3">
                  {groups.map(renderGroup)}
                </div>
                <div className="mt-2 flex items-center justify-between text-xs text-text-secondary">
                  <span>
                    {t("cleanup.large.pageInfo", {
                      page,
                      pages: totalPages,
                      total: view.totalGroups,
                    })}
                  </span>
                  <div className="flex gap-1.5">
                    <Button
                      kind="default"
                      disabled={page <= 1 || loading}
                      onClick={() =>
                        void loadView(Math.max(0, offset - view.limit), query)
                      }
                    >
                      {t("cleanup.large.prevPage")}
                    </Button>
                    <Button
                      kind="default"
                      disabled={page >= totalPages || loading}
                      onClick={() => void loadView(offset + view.limit, query)}
                    >
                      {t("cleanup.large.nextPage")}
                    </Button>
                  </div>
                </div>
              </>
            )}

            {view.hardlinkGroups.length > 0 && (
              <section className="mt-4 rounded-lg border border-border bg-card px-3 py-2.5">
                <h3 className="flex items-center gap-2 text-[13px] font-semibold">
                  <Link2
                    className="size-4 text-text-secondary"
                    aria-hidden="true"
                  />
                  {t("cleanup.dupes.hardlinksTitle", {
                    n: view.totalHardlinkGroups,
                  })}
                </h3>
                <p className="mt-0.5 text-[11px] text-text-muted">
                  {view.hardlinkGroups[0].note}
                </p>
                <ul className="mt-2 space-y-1.5">
                  {view.hardlinkGroups.slice(0, 20).map((h) => (
                    <li
                      key={h.id}
                      className="rounded-md bg-card-secondary px-2.5 py-1.5 text-[11px]"
                    >
                      <div className="flex items-center gap-2 font-medium">
                        <Tag tone="neutral">
                          {t("cleanup.dupes.hardlinkPaths", {
                            n: h.paths.length,
                          })}
                        </Tag>
                        <span className="tabular-nums">
                          {t("cleanup.dupes.allocShort", {
                            size: formatBytes(h.allocatedBytes),
                          })}
                        </span>
                      </div>
                      {h.paths.map((p) => (
                        <div
                          key={p}
                          className="truncate font-mono text-text-muted"
                          title={p}
                        >
                          {p}
                        </div>
                      ))}
                    </li>
                  ))}
                </ul>
              </section>
            )}

            <div className="mt-4 flex flex-wrap items-center gap-2 border-t border-border pt-3">
              <div className="text-xs text-text-secondary">
                {t("cleanup.dupes.selectionSummary", {
                  groups: selectedGroups.size,
                  copies: selectedKeys.length,
                  size: formatBytes(selectedBytes),
                })}
                {skippedKeep > 0 && (
                  <span className="ml-1 text-warning">
                    {t("cleanup.dupes.keepAutoKept")}
                  </span>
                )}
              </div>
              <div className="ml-auto flex items-center gap-2">
                <span className="flex items-center gap-1 text-[11px] text-text-muted">
                  <ShieldCheck className="size-3.5" aria-hidden="true" />
                  {t("cleanup.dupes.keepProtectionHint")}
                </span>
                <Button
                  kind="primary"
                  busy={planBusy}
                  disabled={selectedKeys.length === 0 || view.stale}
                  onClick={() => void createPlan()}
                >
                  {t("cleanup.dupes.createPlan", { n: selectedGroups.size })}
                </Button>
              </div>
            </div>
          </>
        )}

        {!view?.loaded && !scanning && !loading && (
          <div className="mt-6 flex flex-col items-center gap-2 rounded-lg border border-border bg-card px-6 py-12 text-center">
            <Copy className="size-6 text-text-muted" aria-hidden="true" />
            <h3 className="text-sm font-semibold">
              {t("cleanup.dupes.emptyTitle")}
            </h3>
            <p className="max-w-[520px] text-xs text-text-secondary">
              {t("cleanup.dupes.introDesc")}
            </p>
            <Button
              kind="primary"
              disabled={roots.length === 0}
              onClick={doScan}
            >
              {t("cleanup.dupes.scan")}
            </Button>
          </div>
        )}
      </div>
    </div>
  );
}

export default DuplicatesPage;
