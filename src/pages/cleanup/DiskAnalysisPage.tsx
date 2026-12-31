import { useEffect, useMemo } from "react";
import {
  ChevronRight,
  FolderSearch,
  HardDrive,
  RefreshCw,
  RotateCw,
} from "lucide-react";
import { Button, Notice, Segmented, Tag } from "@/components/ui";
import { Treemap } from "@/components/cleanup/Treemap";
import { ScanScopeSelector } from "@/components/cleanup/ScanScopeSelector";
import { CoverageCard } from "@/components/cleanup/CoverageCard";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import {
  formatBytes,
  formatDateTime,
  localizeBackendText,
} from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanupDisk } from "@/store/cleanupDisk";
import type { DiskChildView, VolumeInfo } from "@/types/cleanupR3";
import { cn } from "@/lib/utils";

function VolumeCard({ volume, label }: { volume: VolumeInfo; label?: string }) {
  const { t } = useI18n();
  const used = volume.totalBytes - volume.availableBytes;
  const pct =
    volume.totalBytes > 0 ? Math.min(100, (used / volume.totalBytes) * 100) : 0;
  return (
    <div className="rounded-lg border border-border bg-card px-3 py-2">
      <div className="flex items-center justify-between gap-2">
        <span
          className="truncate font-mono text-xs font-semibold"
          title={volume.mountPoint}
        >
          {label ?? volume.mountPoint}
        </span>
        <Tag
          tone={volume.network ? "warn" : volume.readOnly ? "wait" : "neutral"}
        >
          {volume.fsType}
        </Tag>
      </div>
      <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-hover">
        <div
          className="h-full rounded-full bg-accent"
          style={{ width: `${pct}%` }}
        />
      </div>
      <div className="mt-1 flex justify-between text-[11px] tabular-nums text-text-secondary">
        <span>
          {t("cleanup.disk.available", {
            size: formatBytes(volume.availableBytes),
          })}
        </span>
        <span>
          {t("cleanup.disk.total", { size: formatBytes(volume.totalBytes) })}
        </span>
      </div>
    </div>
  );
}

export function DiskAnalysisPage() {
  const { t, locale } = useI18n();
  const disk = useCleanupDisk((s) => s.disk);
  const loading = useCleanupDisk((s) => s.diskLoading);
  const error = useCleanupDisk((s) => s.diskError);
  const node = useCleanupDisk((s) => s.diskNode);
  const nodeLoading = useCleanupDisk((s) => s.diskNodeLoading);
  const nodeError = useCleanupDisk((s) => s.diskNodeError);
  const sort = useCleanupDisk((s) => s.diskSort);
  const viewMode = useCleanupDisk((s) => s.diskViewMode);
  const selectedPath = useCleanupDisk((s) => s.diskSelectedPath);
  const scanning = useCleanupDisk((s) => s.diskScanning);
  const loadState = useCleanupDisk((s) => s.loadDiskState);
  const startScan = useCleanupDisk((s) => s.startDiskScan);
  const cancelScan = useCleanupDisk((s) => s.cancelDiskScan);
  const loadNode = useCleanupDisk((s) => s.loadDiskNode);
  const loadMore = useCleanupDisk((s) => s.loadMoreDiskChildren);
  const setSort = useCleanupDisk((s) => s.setDiskSort);
  const setViewMode = useCleanupDisk((s) => s.setDiskViewMode);
  const setSelected = useCleanupDisk((s) => s.setDiskSelectedPath);
  const refreshNode = useCleanupDisk((s) => s.refreshDiskNode);
  const diskRefreshing = useCleanupDisk((s) => s.diskRefreshing);
  const cancelDiskRefresh = useCleanupDisk((s) => s.cancelDiskRefresh);
  const scopeRefreshing = useCleanupDisk((s) => s.scopeRefreshing);
  const scopeRefreshError = useCleanupDisk((s) => s.scopeRefreshError);
  const scopeRefreshResult = useCleanupDisk((s) => s.scopeRefreshResult);
  const incrementalRefreshScope = useCleanupDisk(
    (s) => s.incrementalRefreshScope
  );
  const cancelScopeIncrementalRefresh = useCleanupDisk(
    (s) => s.cancelScopeIncrementalRefresh
  );
  const scanScope = useCleanupDisk((s) => s.scanScope);
  const scopeLoaded = useCleanupDisk((s) => s.scopeLoaded);
  const loadScope = useCleanupDisk((s) => s.loadScope);

  useEffect(() => {
    if (!useCleanupDisk.getState().scopeLoaded) void loadScope();
    void loadState();
  }, [loadScope, loadState]);

  const scanReady =
    scopeLoaded &&
    (scanScope.kind !== "directories" || scanScope.directories.length > 0) &&
    (scanScope.kind !== "volumes" || scanScope.volumes.length > 0);

  const meta = disk?.meta ?? null;
  const job = disk?.job;
  const overview = disk?.overview;
  const children = node?.view.children ?? [];
  const currentNode = node?.view.node ?? null;
  const selectedChild = children.find((c) => c.path === selectedPath) ?? null;
  const moreAvailable =
    !!currentNode && currentNode.childCount > children.length;

  const categoryRows = useMemo(() => {
    if (!currentNode) return [];
    return [...currentNode.categories].sort(
      (a, b) => b.allocatedBytes - a.allocatedBytes
    );
  }, [currentNode]);

  const beginScan = async () => {
    await startScan(null);
  };

  const openChild = (child: DiskChildView) => {
    if (child.package) {
      toast("warning", t("cleanup.disk.packageHint"));
      return;
    }
    if (child.mountPoint) {
      toast("warning", t("cleanup.disk.mountHint"));
      return;
    }
    void loadNode(child.id);
  };

  const goBack = () => {
    if (!currentNode || currentNode.isRoot) return;
    if (currentNode.parent !== null && currentNode.parent !== undefined) {
      void loadNode(currentNode.parent);
    }
  };

  const doRefresh = async () => {
    if (!currentNode || diskRefreshing) return;
    await refreshNode(currentNode.id, sort);
  };

  const reveal = (path: string) => {
    void cleanupApi
      .revealInFinder(path)
      .catch(() => toast("error", t("cleanup.smart.revealFailed")));
  };

  const volume = overview?.volume;

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-5">
      <div className="mx-auto max-w-[1320px] pb-8 pt-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2 className="text-[17px] font-semibold">
              {t("cleanup.disk.title")}
            </h2>
            <p className="mt-0.5 text-xs text-text-secondary">
              {t("cleanup.disk.subtitle")}
            </p>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            {meta && (
              <>
                <Button
                  kind="default"
                  busy={diskRefreshing || nodeLoading}
                  disabled={scopeRefreshing}
                  onClick={() => void doRefresh()}
                >
                  <RotateCw className="size-3.5" />
                  {t("cleanup.disk.refreshCurrent")}
                </Button>
                {diskRefreshing && (
                  <Button
                    kind="default"
                    onClick={() => void cancelDiskRefresh()}
                  >
                    {t("cleanup.disk.refreshCancel")}
                  </Button>
                )}
                {meta.state === "completed" && !meta.cancelled && (
                  <Button
                    kind="default"
                    onClick={() =>
                      scopeRefreshing
                        ? void cancelScopeIncrementalRefresh()
                        : void incrementalRefreshScope()
                    }
                  >
                    {scopeRefreshing
                      ? t("cleanup.disk.incrementalCancel")
                      : t("cleanup.disk.incrementalRefresh")}
                  </Button>
                )}
                <Button
                  kind="primary"
                  busy={scanning}
                  disabled={scopeRefreshing}
                  onClick={() => void beginScan()}
                >
                  <RefreshCw className="size-3.5" />
                  {t("cleanup.disk.rescanCurrent")}
                </Button>
              </>
            )}
            {!meta && (
              <Button
                kind="primary"
                busy={scanning}
                disabled={!scanReady || scopeRefreshing}
                onClick={() => void beginScan()}
              >
                <FolderSearch className="size-3.5" />
                {t("cleanup.disk.scanButton", "开始扫描")}
              </Button>
            )}
          </div>
        </div>

        {nodeError && (
          <div className="mt-3">
            <Notice tone="bad">{localizeBackendText(nodeError, locale)}</Notice>
          </div>
        )}
        {error && (
          <div className="mt-3">
            <Notice tone="bad">{localizeBackendText(error, locale)}</Notice>
          </div>
        )}
        {scopeRefreshError && (
          <div className="mt-3">
            <Notice tone="warn">
              {localizeBackendText(scopeRefreshError, locale)}
            </Notice>
          </div>
        )}
        {scopeRefreshResult && (
          <div className="mt-3">
            <Notice tone="live">
              {t("cleanup.disk.incrementalDone", {
                added: scopeRefreshResult.stats.addedFiles,
                updated: scopeRefreshResult.stats.updatedFiles,
                removed: scopeRefreshResult.stats.removedFiles,
                version: scopeRefreshResult.stats.version,
                ms: scopeRefreshResult.stats.durationMs,
              })}
              <span className="mt-1 block text-[11px] opacity-80">
                {t("cleanup.disk.incrementalBaselineNote")}
              </span>
            </Notice>
          </div>
        )}

        <ScanScopeSelector disabled={scanning || scopeRefreshing} />

        {scanning && (
          <div className="mt-3 rounded-lg border border-border bg-card px-3 py-2.5">
            <div className="flex items-center gap-2 text-xs">
              <span className="spinner" aria-hidden="true" />
              {t("cleanup.disk.scanning", {
                n: job?.scanned ?? 0,
                dirs: job?.total ?? 0,
              })}
              <span className="ml-auto tabular-nums text-text-muted">
                {formatBytes(job?.bytes ?? 0)} ·{" "}
                {((job?.elapsedMs ?? 0) / 1000).toFixed(1)}s
              </span>
            </div>
            <div className="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-hover">
              <div className="h-full w-1/3 animate-pulse rounded-full bg-accent" />
            </div>
            <div className="mt-2 flex justify-end">
              <Button kind="default" onClick={() => void cancelScan()}>
                {t("cleanup.scan_cancel")}
              </Button>
            </div>
          </div>
        )}

        {!meta && !scanning && (
          <>
            {loading && !disk ? (
              <div className="mt-6 flex items-center gap-2 rounded-lg border border-border bg-card px-4 py-6 text-sm text-text-secondary">
                <span className="spinner" aria-hidden="true" />
                {t("cleanup.disk.loading")}
              </div>
            ) : (
              <div className="mt-3 grid grid-cols-1 gap-3 lg:grid-cols-2">
                <div className="rounded-lg border border-border bg-card px-4 py-3">
                  <h3 className="flex items-center gap-2 text-[14px] font-semibold">
                    <FolderSearch
                      className="size-4 text-text-secondary"
                      aria-hidden="true"
                    />
                    {t("cleanup.disk.pickTitle")}
                  </h3>
                  <p className="mt-1 text-xs text-text-secondary">
                    {t(
                      "cleanup.disk.pickDescWhole",
                      "选择上方的扫描范围后点击开始扫描；默认扫描整个 Mac。"
                    )}
                  </p>
                  <div className="mt-3">
                    <Button
                      kind="primary"
                      busy={scanning}
                      disabled={!scanReady}
                      onClick={() => void beginScan()}
                    >
                      <FolderSearch className="size-3.5" />
                      {t("cleanup.disk.scanButton", "开始扫描")}
                    </Button>
                  </div>
                  <p className="mt-2 text-[11px] text-text-muted">
                    {t("cleanup.disk.readonlyNotice")}
                  </p>
                </div>
                <div className="rounded-lg border border-border bg-card px-4 py-3">
                  <h3 className="flex items-center gap-2 text-[14px] font-semibold">
                    <HardDrive
                      className="size-4 text-text-secondary"
                      aria-hidden="true"
                    />
                    {t("cleanup.disk.volumesTitle")}
                  </h3>
                  <div className="mt-2 flex flex-col gap-2">
                    {volume && (
                      <VolumeCard
                        volume={volume}
                        label={t("cleanup.disk.currentVolume")}
                      />
                    )}
                  </div>
                  <p className="mt-2 text-[11px] text-text-muted">
                    {t("cleanup.disk.volumeFootnote")}
                  </p>
                </div>
              </div>
            )}
          </>
        )}

        {meta && disk && (
          <>
            <div className="mt-3 flex flex-wrap items-center gap-2 rounded-lg border border-border bg-card px-3 py-2 text-xs">
              <span
                className="min-w-0 max-w-full truncate font-mono font-semibold"
                title={meta.root}
              >
                {meta.root || t("cleanup.scope.entireMac")}
              </span>
              <Tag tone={meta.state === "completed" ? "live" : "warn"}>
                {meta.state === "failed"
                  ? t("cleanup.coverage.reason.scan_failed")
                  : meta.state === "cancelled" || meta.cancelled
                    ? t("cleanup.disk.state.cancelled")
                    : t("cleanup.disk.state.completed")}
              </Tag>
              {disk.stale && (
                <Tag tone="warn">{t("cleanup.disk.state.stale")}</Tag>
              )}
              <span className="text-text-secondary">
                {t("cleanup.disk.scannedAt", {
                  time: formatDateTime(meta.scannedAtMs, locale),
                })}
              </span>
              <span className="text-text-muted tabular-nums">
                {t("cleanup.disk.duration", {
                  s: (meta.durationMs / 1000).toFixed(1),
                })}
              </span>
            </div>

            {(meta.inaccessibleDirs > 0 ||
              meta.errors.permissionDenied > 0 ||
              meta.errors.other > 0) && (
              <div className="mt-2">
                <Notice tone="warn">
                  {t("cleanup.disk.inaccessibleNotice", {
                    n: meta.inaccessibleDirs + meta.errors.permissionDenied,
                  })}
                  {(meta.errors.samples ?? []).length > 0 && (
                    <span className="ml-1 font-mono text-[11px] opacity-80">
                      {(meta.errors.samples ?? [])[0]?.path}
                    </span>
                  )}
                </Notice>
              </div>
            )}
            {meta.readOnlyVolume && (
              <div className="mt-2">
                <Notice tone="warn">{t("cleanup.disk.readOnlyVolume")}</Notice>
              </div>
            )}
            {meta.cloneUncertain && (
              <p className="mt-2 text-[11px] text-text-muted">
                {t("cleanup.disk.cloneUncertain")}
              </p>
            )}

            <CoverageCard coverage={meta.coverage} />

            <div className="mt-3 grid grid-cols-2 gap-2 sm:grid-cols-5">
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.disk.statAllocated")}
                </div>
                <div className="text-base font-semibold tabular-nums">
                  {formatBytes(meta.totalAllocatedBytes)}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.disk.statLogical")}
                </div>
                <div className="text-base font-semibold tabular-nums">
                  {formatBytes(meta.totalLogicalBytes)}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.disk.statFiles")}
                </div>
                <div className="text-base font-semibold tabular-nums">
                  {meta.totalFiles.toLocaleString()}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.disk.statDirs")}
                </div>
                <div className="text-base font-semibold tabular-nums">
                  {meta.totalDirs.toLocaleString()}
                </div>
              </div>
              <div className="rounded-lg border border-border bg-card px-3 py-2">
                <div className="text-xs text-text-secondary">
                  {t("cleanup.disk.statInaccessible")}
                </div>
                <div className="text-base font-semibold tabular-nums">
                  {meta.inaccessibleDirs}
                </div>
              </div>
            </div>

            {currentNode && (
              <>
                <div className="mt-3 flex flex-wrap items-center gap-1.5">
                  <button
                    type="button"
                    className="rounded px-1.5 py-0.5 text-xs text-text-secondary hover:bg-hover"
                    onClick={() => void loadNode(null)}
                  >
                    {t("cleanup.disk.rootCrumb")}
                  </button>
                  {currentNode.crumbs.map((c, i) => (
                    <span key={c.id} className="flex items-center gap-1.5">
                      {i > 0 && (
                        <ChevronRight
                          className="size-3 text-text-muted"
                          aria-hidden="true"
                        />
                      )}
                      <button
                        type="button"
                        disabled={i === currentNode.crumbs.length - 1}
                        onClick={() => void loadNode(c.id)}
                        className={cn(
                          "max-w-[220px] truncate rounded px-1.5 py-0.5 text-xs",
                          i === currentNode.crumbs.length - 1
                            ? "font-semibold text-text-primary"
                            : "text-text-secondary hover:bg-hover"
                        )}
                        title={c.path}
                      >
                        {localizeBackendText(c.name, locale)}
                      </button>
                    </span>
                  ))}
                </div>

                <div className="mt-3 flex flex-wrap items-center gap-2 rounded-lg border border-border bg-card px-3 py-2">
                  <div className="min-w-0">
                    <div
                      className="truncate text-[13px] font-semibold"
                      title={currentNode.path}
                    >
                      {localizeBackendText(currentNode.name, locale)}
                    </div>
                    <div className="text-[11px] text-text-secondary tabular-nums">
                      {t("cleanup.disk.nodeSummary", {
                        size: formatBytes(currentNode.allocatedBytes),
                        files: currentNode.fileCount,
                        dirs: currentNode.dirCount,
                      })}
                      {currentNode.hardlinkedBytes > 0 &&
                        ` · ${t("cleanup.disk.hardlinkHint", {
                          size: formatBytes(currentNode.hardlinkedBytes),
                        })}`}
                    </div>
                  </div>
                  <div className="ml-auto flex flex-wrap items-center gap-2">
                    <Segmented
                      label={t("cleanup.disk.viewMode")}
                      value={viewMode}
                      options={[
                        ["treemap", t("cleanup.disk.viewTreemap")],
                        ["list", t("cleanup.disk.viewList")],
                      ]}
                      onChange={(m) => setViewMode(m)}
                    />
                    <select
                      aria-label={t("cleanup.disk.sortLabel")}
                      value={sort}
                      onChange={(e) => void setSort(e.target.value)}
                      className="h-8 rounded-md border border-border bg-bg px-2 text-xs"
                    >
                      <option value="size">{t("cleanup.disk.sortSize")}</option>
                      <option value="logical">
                        {t("cleanup.disk.sortLogical")}
                      </option>
                      <option value="name">{t("cleanup.disk.sortName")}</option>
                    </select>
                    {currentNode.path && (
                      <Button
                        kind="ghost"
                        onClick={() => reveal(currentNode.path)}
                      >
                        {t("cleanup.disk.revealCurrent")}
                      </Button>
                    )}
                    {!currentNode.isRoot && (
                      <Button kind="ghost" onClick={goBack}>
                        {t("cleanup.disk.goUp")}
                      </Button>
                    )}
                  </div>
                </div>

                {selectedChild && (
                  <div className="mt-2 flex flex-wrap items-center gap-2 rounded-lg border border-border bg-card-secondary px-3 py-1.5 text-xs">
                    <span className="font-semibold">
                      {t("cleanup.disk.selected")}
                    </span>
                    <span
                      className="truncate font-mono"
                      title={selectedChild.path}
                    >
                      {selectedChild.path}
                    </span>
                    <span className="tabular-nums text-text-secondary">
                      {formatBytes(selectedChild.allocatedBytes)} ·{" "}
                      {(selectedChild.share * 100).toFixed(1)}%
                    </span>
                    <span className="ml-auto flex gap-1.5">
                      {!selectedChild.package && !selectedChild.mountPoint && (
                        <Button
                          kind="default"
                          className="h-6 px-2 text-[11px]"
                          onClick={() => openChild(selectedChild)}
                        >
                          {t("cleanup.disk.enterFolder")}
                        </Button>
                      )}
                      <Button
                        kind="default"
                        className="h-6 px-2 text-[11px]"
                        onClick={() => reveal(selectedChild.path)}
                      >
                        {t("cleanup.disk.revealSelected")}
                      </Button>
                    </span>
                  </div>
                )}

                {categoryRows.length > 0 && (
                  <div className="mt-2 flex flex-wrap gap-1.5">
                    {categoryRows.map((c) => (
                      <Tag key={c.key} tone="neutral">
                        {t(`cleanup.disk.cat.${c.key}`, c.key)}{" "}
                        {formatBytes(c.allocatedBytes)}
                      </Tag>
                    ))}
                  </div>
                )}

                {nodeLoading && children.length === 0 && (
                  <div className="mt-4 flex items-center gap-2 rounded-lg border border-border bg-card px-4 py-6 text-sm text-text-secondary">
                    <span className="spinner" aria-hidden="true" />
                    {t("cleanup.disk.loadingNode")}
                  </div>
                )}

                {!nodeLoading && currentNode.childCount === 0 && (
                  <div className="mt-4 flex flex-col items-center gap-1.5 rounded-lg border border-border bg-card px-6 py-10 text-center">
                    <FolderSearch
                      className="size-5 text-text-muted"
                      aria-hidden="true"
                    />
                    <h3 className="text-sm font-semibold">
                      {t("cleanup.disk.emptyDirTitle")}
                    </h3>
                    <p className="text-xs text-text-secondary">
                      {currentNode.fileCount > 0
                        ? t("cleanup.disk.emptyDirFiles", {
                            n: currentNode.fileCount,
                          })
                        : t("cleanup.disk.emptyDirDesc")}
                    </p>
                  </div>
                )}

                {children.length > 0 && (
                  <>
                    {viewMode === "treemap" && (
                      <div className="mt-3">
                        <Treemap
                          node={currentNode}
                          children={children}
                          selectedPath={selectedPath}
                          onSelect={(p) => setSelected(p)}
                          onOpen={(c) => openChild(c)}
                          onBack={goBack}
                        />
                      </div>
                    )}
                    <div className="mt-3 overflow-x-auto rounded-lg border border-border bg-card">
                      <table className="w-full min-w-[640px] text-left text-[12px]">
                        <thead className="bg-card-secondary text-text-secondary">
                          <tr>
                            <th className="px-3 py-1.5 font-medium">
                              {t("cleanup.disk.colName")}
                            </th>
                            <th className="px-3 py-1.5 text-right font-medium">
                              {t("cleanup.disk.colAllocated")}
                            </th>
                            <th className="px-3 py-1.5 text-right font-medium">
                              {t("cleanup.disk.colLogical")}
                            </th>
                            <th className="px-3 py-1.5 font-medium">
                              {t("cleanup.disk.colShare")}
                            </th>
                            <th className="px-3 py-1.5 text-right font-medium">
                              {t("cleanup.disk.colFiles")}
                            </th>
                            <th className="px-3 py-1.5 font-medium">
                              {t("cleanup.disk.colActions")}
                            </th>
                          </tr>
                        </thead>
                        <tbody className="divide-y divide-border">
                          {children.map((c) => {
                            const active = c.path === selectedPath;
                            return (
                              <tr
                                key={c.id}
                                tabIndex={0}
                                aria-selected={active}
                                className={cn(
                                  "cursor-pointer outline-none focus-visible:bg-selected",
                                  active ? "bg-selected" : "hover:bg-hover"
                                )}
                                onClick={() => setSelected(c.path)}
                                onKeyDown={(e) => {
                                  if (e.key === "Enter") {
                                    setSelected(c.path);
                                    openChild(c);
                                  } else if (e.key === " ") {
                                    e.preventDefault();
                                    setSelected(c.path);
                                  }
                                }}
                                onDoubleClick={() => openChild(c)}
                              >
                                <td className="max-w-[380px] px-3 py-1.5">
                                  <div className="flex items-center gap-1.5">
                                    <span
                                      className="truncate font-medium"
                                      title={c.path}
                                    >
                                      {c.name}
                                    </span>
                                    {c.package && (
                                      <Tag tone="neutral">
                                        {t("cleanup.disk.package")}
                                      </Tag>
                                    )}
                                    {c.mountPoint && (
                                      <Tag tone="wait">
                                        {t("cleanup.disk.mountPoint")}
                                      </Tag>
                                    )}
                                    {c.inaccessibleCount > 0 && (
                                      <Tag tone="warn">
                                        {t("cleanup.disk.partial", {
                                          n: c.inaccessibleCount,
                                        })}
                                      </Tag>
                                    )}
                                  </div>
                                </td>
                                <td className="px-3 py-1.5 text-right tabular-nums">
                                  {formatBytes(c.allocatedBytes)}
                                </td>
                                <td className="px-3 py-1.5 text-right tabular-nums text-text-secondary">
                                  {formatBytes(c.logicalBytes)}
                                </td>
                                <td className="w-[130px] px-3 py-1.5">
                                  <div className="flex items-center gap-1.5">
                                    <div className="h-1.5 w-16 overflow-hidden rounded-full bg-hover">
                                      <div
                                        className="h-full rounded-full bg-accent"
                                        style={{
                                          width: `${Math.min(100, c.share * 100)}%`,
                                        }}
                                      />
                                    </div>
                                    <span className="w-10 text-right text-[11px] tabular-nums text-text-secondary">
                                      {(c.share * 100).toFixed(1)}%
                                    </span>
                                  </div>
                                </td>
                                <td className="px-3 py-1.5 text-right tabular-nums text-text-secondary">
                                  {c.fileCount}
                                </td>
                                <td className="px-3 py-1.5">
                                  <div className="flex items-center gap-1">
                                    {!c.package && !c.mountPoint && (
                                      <Button
                                        kind="ghost"
                                        className="h-6 px-1.5 text-[11px]"
                                        onClick={(e) => {
                                          e.stopPropagation();
                                          openChild(c);
                                        }}
                                      >
                                        {t("cleanup.disk.enter")}
                                      </Button>
                                    )}
                                    <Button
                                      kind="ghost"
                                      className="h-6 px-1.5 text-[11px]"
                                      onClick={(e) => {
                                        e.stopPropagation();
                                        reveal(c.path);
                                      }}
                                    >
                                      {t("cleanup.disk.reveal")}
                                    </Button>
                                  </div>
                                </td>
                              </tr>
                            );
                          })}
                        </tbody>
                      </table>
                    </div>
                    {moreAvailable && (
                      <div className="mt-2 flex items-center justify-between text-xs text-text-secondary">
                        <span>
                          {t("cleanup.disk.shownOf", {
                            shown: children.length,
                            total: currentNode.childCount,
                          })}
                        </span>
                        <Button
                          kind="default"
                          busy={nodeLoading}
                          onClick={() => void loadMore()}
                        >
                          {t("cleanup.disk.loadMore")}
                        </Button>
                      </div>
                    )}
                  </>
                )}
              </>
            )}
          </>
        )}
      </div>
    </div>
  );
}

export default DiskAnalysisPage;
