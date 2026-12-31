import { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Copy,
  FolderOpen,
  ShieldCheck,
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
} from "@/components/cleanup/r8";
import { Checkbox } from "@/components/cleanup/Bits";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import {
  formatBytes,
  formatDateTime,
  localizeBackendText,
} from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanupDisk } from "@/store/cleanupDisk";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { DupGroup } from "@/types/cleanupR3";
import { cn } from "@/lib/utils";

export function DuplicatesPage() {
  const { t, locale } = useI18n();
  const view = useCleanupDisk((s) => s.dupes);
  const loading = useCleanupDisk((s) => s.dupesLoading);
  const error = useCleanupDisk((s) => s.dupesError);
  const scanning = useCleanupDisk((s) => s.dupesScanning);
  const query = useCleanupDisk((s) => s.dupesQuery);
  const offset = useCleanupDisk((s) => s.dupesOffset);
  const keepMap = useCleanupDisk((s) => s.dupesKeep);
  const selected = useCleanupDisk((s) => s.dupesSelected);
  const selectedSizes = useCleanupDisk((s) => s.dupesSelectedSizes);
  const loadView = useCleanupDisk((s) => s.loadDupesView);
  const startScan = useCleanupDisk((s) => s.startDupesScan);
  const cancelScan = useCleanupDisk((s) => s.cancelDupesScan);
  const setQuery = useCleanupDisk((s) => s.setDupesQuery);
  const setKeep = useCleanupDisk((s) => s.setDupesKeep);
  const toggleCopy = useCleanupDisk((s) => s.toggleDupesCopy);
  const selectGroup = useCleanupDisk((s) => s.selectGroupRemovable);
  const clearSel = useCleanupDisk((s) => s.clearDupesSelection);
  const createPlan = useCleanupDisk((s) => s.createDupesPlan);
  const planBusy = useCleanupR3((s) => s.filePlanBusy);
  const planError = useCleanupR3((s) => s.filePlanError);
  const clearPlanError = useCleanupR3((s) => s.clearFilePlanError);
  const [qText, setQText] = useState(query);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [shownCopies, setShownCopies] = useState<Record<string, number>>({});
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

  const loaded = view?.loaded === true;
  const groups = useMemo(() => view?.groups ?? [], [view]);
  const totalGroups = view?.totalGroups ?? 0;
  const limit = view?.limit ?? 20;
  const totalPages = Math.max(1, Math.ceil(totalGroups / limit));
  const page = Math.floor(offset / limit) + 1;

  const selectedBytes = useMemo(() => {
    let total = 0;
    for (const key of selected) {
      const size = selectedSizes.get(key);
      if (typeof size === "number") {
        total += size;
      } else {
        const idx = key.indexOf(":");
        const gid = key.slice(0, idx);
        const path = key.slice(idx + 1);
        const group = groups.find((g) => g.id === gid);
        const copy = group?.copies.find((c) => c.path === path);
        total += copy?.allocatedBytes ?? 0;
      }
    }
    return total;
  }, [selected, selectedSizes, groups]);

  const visibleKeys = useMemo(() => {
    const keys = new Set<string>();
    for (const g of groups) {
      for (const c of g.copies) keys.add(`${g.id}:${c.path}`);
    }
    return keys;
  }, [groups]);
  const hiddenSelected = useMemo(() => {
    let count = 0;
    for (const key of selected) if (!visibleKeys.has(key)) count += 1;
    return count;
  }, [selected, visibleKeys]);

  const doScan = () => {
    setCancelRequested(false);
    void startScan(null);
  };

  const doCancel = () => {
    setCancelRequested(true);
    void cancelScan();
  };

  const onSearch = (value: string) => {
    setQText(value);
    if (debounce.current) clearTimeout(debounce.current);
    debounce.current = setTimeout(() => void setQuery(value), 160);
  };

  const reveal = (path: string) => {
    void cleanupApi
      .revealInFinder(path)
      .catch(() => toast("error", t("cleanup.smart.revealFailed")));
  };

  const selectedInGroup = (group: DupGroup, keepPath: string) =>
    group.copies.filter(
      (c) =>
        c.path !== keepPath &&
        c.selectable &&
        selected.has(`${group.id}:${c.path}`)
    ).length;

  const renderGroup = (group: DupGroup) => {
    const keepPath =
      keepMap[group.id] ??
      group.copies[group.keepIndex]?.path ??
      group.copies[0]?.path ??
      "";
    const open = expanded[group.id] ?? false;
    const removable = group.copies.filter(
      (c) => c.path !== keepPath && c.selectable
    );
    const selectedCount = selectedInGroup(group, keepPath);
    const displayName = group.copies[0]?.name ?? "";
    const showCount = Math.min(
      shownCopies[group.id] ?? 12,
      group.copies.length
    );
    return (
      <section key={group.id} className="cleanup-panel mb-3">
        <button
          type="button"
          className="cleanup-row !w-full"
          data-clickable="true"
          aria-expanded={open}
          onClick={() => setExpanded({ ...expanded, [group.id]: !open })}
        >
          <IconBadge icon={Copy} tone="green" />
          <span className="min-w-0 flex-1 text-left">
            <span className="block truncate text-[13px] font-semibold">
              {displayName}
            </span>
            <span className="mt-0.5 block text-xs text-text-secondary">
              {t("cleanup.r8.dupes.groupLine", {
                n: group.copies.length,
                size: formatBytes(group.reclaimableEstimatedBytes),
              })}
            </span>
          </span>
          {selectedCount > 0 ? (
            <span className="flex-none text-[11px] text-warning">
              {selectedCount} / {removable.length}
            </span>
          ) : null}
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
        </button>

        {open ? (
          <>
            <ul className="border-t border-border">
              {group.copies.slice(0, showCount).map((copy) => {
                const isKeep = copy.path === keepPath;
                const key = `${group.id}:${copy.path}`;
                const checked = selected.has(key);
                return (
                  <li
                    key={copy.path}
                    className={cn(
                      "flex items-center gap-3 border-b border-border px-4 py-2.5 last:border-b-0",
                      checked && "bg-selected/60"
                    )}
                  >
                    <input
                      type="radio"
                      name={`keep-${group.id}`}
                      aria-label={t("cleanup.r8.dupes.keepThis")}
                      title={t("cleanup.r8.dupes.keepThis")}
                      checked={isKeep}
                      onChange={() => setKeep(group.id, copy.path)}
                      className="size-3.5 flex-none accent-[var(--color-accent)]"
                    />
                    <Checkbox
                      checked={checked && !isKeep && copy.selectable}
                      disabled={isKeep || !copy.selectable}
                      label={t("cleanup.r8.dupes.removeThis")}
                      onChange={(c) => toggleCopy(group.id, copy.path, c)}
                    />
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span
                          className="truncate text-[13px] font-medium"
                          title={copy.path}
                        >
                          {copy.name}
                        </span>
                        {isKeep ? (
                          <span className="flex-none rounded bg-success-soft px-1.5 text-[11px] leading-[18px] text-success">
                            {t("cleanup.r8.dupes.keepTag")}
                          </span>
                        ) : checked ? (
                          <span className="flex-none rounded bg-warning-soft px-1.5 text-[11px] leading-[18px] text-warning">
                            {t("cleanup.r8.dupes.removeTag")}
                          </span>
                        ) : null}
                        {!copy.selectable ? (
                          <span className="flex-none text-[11px] text-text-muted">
                            {t("cleanup.r8.large.protected")}
                          </span>
                        ) : null}
                      </div>
                      <div
                        className="mt-0.5 truncate text-[11px] text-text-secondary"
                        title={copy.path}
                      >
                        {copy.dir}
                      </div>
                      {copy.hardlinkPaths && copy.hardlinkPaths.length > 0 ? (
                        <div
                          className="mt-0.5 truncate text-[11px] text-text-secondary"
                          title={copy.hardlinkPaths.join("\n")}
                        >
                          {t("cleanup.r8.dupes.hardlinkAliases", {
                            n: copy.hardlinkPaths.length,
                          })}
                        </div>
                      ) : null}
                      {copy.warningTags.length > 0 ? (
                        <div className="mt-0.5 text-[11px] text-warning">
                          {copy.warningTags
                            .map((tag) => localizeBackendText(tag, locale))
                            .join(" · ")}
                        </div>
                      ) : null}
                    </div>
                    <div className="cleanup-num hidden text-[11px] text-text-secondary md:block">
                      {formatDateTime(copy.mtimeMs, locale)}
                    </div>
                    <div className="cleanup-num w-[74px] text-[13px] font-semibold">
                      {formatBytes(copy.allocatedBytes)}
                    </div>
                    <button
                      type="button"
                      className="rounded-md p-1 text-text-muted hover:bg-hover hover:text-text-primary"
                      title={t("cleanup.r8.reveal")}
                      aria-label={t("cleanup.r8.reveal")}
                      onClick={() => reveal(copy.path)}
                    >
                      <FolderOpen className="size-3.5" />
                    </button>
                  </li>
                );
              })}
              {group.copies.length > showCount ? (
                <li className="border-b border-border px-4 py-2 text-center">
                  <button
                    type="button"
                    className="text-xs text-text-secondary underline"
                    onClick={() =>
                      setShownCopies({
                        ...shownCopies,
                        [group.id]: showCount + 40,
                      })
                    }
                  >
                    {t("cleanup.dupes.showMoreCopies", {
                      shown: Math.min(showCount + 40, group.copies.length),
                      total: group.copies.length,
                    })}
                  </button>
                </li>
              ) : null}
            </ul>
            <div className="flex flex-wrap items-center gap-2 border-t border-border px-4 py-2 text-[11px] text-text-secondary">
              <ShieldCheck className="size-3.5 flex-none" aria-hidden />
              <span>{t("cleanup.r8.dupes.keepRequired")}</span>
              <div className="ml-auto flex gap-1.5">
                <button
                  type="button"
                  className="rounded-md px-2 py-1 text-xs text-text-secondary hover:bg-hover disabled:opacity-40"
                  disabled={removable.length === 0}
                  onClick={() => selectGroup(group.id)}
                >
                  {t("cleanup.r8.dupes.selectExtras")}
                </button>
                <button
                  type="button"
                  className="rounded-md px-2 py-1 text-xs text-text-secondary hover:bg-hover disabled:opacity-40"
                  disabled={selectedCount === 0}
                  onClick={() => {
                    for (const c of group.copies) {
                      if (selected.has(`${group.id}:${c.path}`)) {
                        toggleCopy(group.id, c.path, false);
                      }
                    }
                  }}
                >
                  {t("cleanup.r8.clearSelection")}
                </button>
              </div>
            </div>
          </>
        ) : null}
      </section>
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
        <PageHeader title={t("cleanup.r8.dupes.title")} />
        <ScanningView
          title={t("cleanup.r8.scanMacTitle")}
          phase={t("cleanup.r8.scanPhaseDupes")}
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
          title={t("cleanup.r8.dupes.title")}
          actions={headerActions}
        />
        {error ? (
          <div className="cleanup-notice" role="alert">
            {localizeBackendText(error, locale)}
          </div>
        ) : null}
        <EmptyState
          icon={Copy}
          title={t("cleanup.r8.dupes.title")}
          description={t("cleanup.r8.dupes.emptyDesc")}
          actionLabel={t("cleanup.r8.scan")}
          onAction={doScan}
          busy={loading}
          footnote={t("cleanup.r8.scanDefaultHint")}
        />
      </CleanupPageShell>
    );
  }

  const selectedHint =
    hiddenSelected > 0
      ? `${t("cleanup.r8.hiddenSelected", { n: hiddenSelected })} · ${t(
          "cleanup.r8.dupes.selectedHint"
        )}`
      : t("cleanup.r8.dupes.selectedHint");

  return (
    <CleanupPageShell
      footer={
        loaded && totalGroups > 0 ? (
          <SelectionBar
            selectedText={t("cleanup.r8.selected", {
              n: selected.size,
              size: formatBytes(selectedBytes),
            })}
            hint={selectedHint}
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
      <PageHeader title={t("cleanup.r8.dupes.title")} actions={headerActions} />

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
          text={t("cleanup.r8.scanPhaseDupes")}
          cancelLabel={t("cleanup.r8.stop")}
          cancellingLabel={t("cleanup.r8.stopping")}
          cancelRequested={cancelRequested}
          onCancel={doCancel}
        />
      ) : null}

      {view?.stale ? (
        <div className="cleanup-notice items-center" role="status">
          <span className="flex-1">{t("cleanup.dupes.staleBanner")}</span>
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
          {t("cleanup.dupes.cancelledBanner")}
        </div>
      ) : null}
      {(view?.warnings.length ?? 0) > 0 ||
      (view?.invalidRoots.length ?? 0) > 0 ? (
        <div className="cleanup-notice" role="status">
          {localizeBackendText(
            view?.warnings[0] ?? view?.invalidRoots[0] ?? "",
            locale
          )}
        </div>
      ) : null}

      {view && loaded ? (
        <>
          <SummaryBar
            main={formatBytes(view.reclaimableEstimatedBytes)}
            label={t("cleanup.r8.dupes.reclaimLabel")}
            parts={[
              {
                value: String(view.totalGroups),
                label: t("cleanup.r8.dupes.groupsLabel"),
              },
            ]}
            icon={Copy}
            tone="green"
          />

          <Toolbar>
            <SearchInput
              value={qText}
              onChange={onSearch}
              placeholder={t("cleanup.r8.searchName")}
            />
            <span className="text-[11px] text-text-muted">
              {t("cleanup.r8.dupes.keepRequired")}
            </span>
          </Toolbar>

          {loading && groups.length === 0 ? (
            <div className="cleanup-panel flex items-center gap-2 px-4 py-8 text-sm text-text-secondary">
              <span className="spinner" aria-hidden />
              {t("cleanup.dupes.loading")}
            </div>
          ) : groups.length === 0 ? (
            <EmptyState
              icon={Copy}
              title={
                totalGroups === 0
                  ? t("cleanup.r8.dupes.noGroups")
                  : t("cleanup.r8.noMatch")
              }
              description={
                totalGroups === 0
                  ? t("cleanup.r8.dupes.emptyDesc")
                  : t("cleanup.dupes.noMatchDesc")
              }
              actionLabel={t("cleanup.r8.rescan")}
              onAction={doScan}
              busy={scanning}
            />
          ) : (
            <>
              <div>{groups.map(renderGroup)}</div>
              <div className="mt-3 flex items-center justify-between gap-3 text-xs text-text-secondary">
                <span>
                  {t("cleanup.r8.large.pageInfo", {
                    page,
                    pages: totalPages,
                    total: totalGroups,
                  })}
                </span>
                <div className="flex gap-1.5">
                  <Button
                    kind="default"
                    disabled={page <= 1 || loading}
                    onClick={() =>
                      void loadView(Math.max(0, offset - limit), query)
                    }
                  >
                    {t("cleanup.r8.large.prev")}
                  </Button>
                  <Button
                    kind="default"
                    disabled={page >= totalPages || loading}
                    onClick={() => void loadView(offset + limit, query)}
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

export default DuplicatesPage;
