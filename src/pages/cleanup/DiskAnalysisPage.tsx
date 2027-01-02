import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import {
  AppWindow,
  Brush,
  ChevronRight,
  Copy,
  FileSearch,
  FolderOpen,
  HardDrive,
  RefreshCw,
} from "lucide-react";
import { Button, Segmented, Tag } from "@/components/ui";
import { ProvisionalPreviewPanel } from "@/components/cleanup/ProvisionalPreview";
import { useCleanupScan } from "@/store/cleanupScan";
import { Treemap } from "@/components/cleanup/Treemap";
import {
  CleanupPageShell,
  EmptyState,
  IconBadge,
  PageHeader,
  ScanStrip,
  ScanningView,
} from "@/components/cleanup/r8";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import { formatBytes, localizeBackendText } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanupDisk } from "@/store/cleanupDisk";
import type { DiskChildView, DiskNodeView } from "@/types/cleanupR3";
import { cn } from "@/lib/utils";

const SEGMENT_COLORS = {
  dev: "#657daa",
  apps: "#9586b4",
  docs: "#cfab75",
  other: "#9ca7ac",
  free: "#e4e4e7",
};

function StorageBar({
  used,
  total,
  available,
  dev,
  apps,
  docs,
}: {
  used: number;
  total: number;
  available: number;
  dev: number;
  apps: number;
  docs: number;
}) {
  const safeUsed = Math.max(0, Math.min(used, total - available));
  const other = Math.max(0, safeUsed - dev - apps - docs);
  const parts = [
    { key: "dev", bytes: Math.min(dev, safeUsed), color: SEGMENT_COLORS.dev },
    { key: "apps", bytes: apps, color: SEGMENT_COLORS.apps },
    { key: "docs", bytes: docs, color: SEGMENT_COLORS.docs },
    { key: "other", bytes: other, color: SEGMENT_COLORS.other },
    {
      key: "free",
      bytes: Math.max(0, total - safeUsed),
      color: SEGMENT_COLORS.free,
    },
  ];
  const shown = parts.filter((p) => p.bytes > 0);
  return (
    <div className="flex h-[16px] gap-[2px] overflow-hidden rounded-[5px]">
      {shown.map((p) => (
        <i
          key={p.key}
          style={{
            width: `${total > 0 ? (p.bytes / total) * 100 : 0}%`,
            background: p.color,
          }}
          className="block h-full min-w-[2px]"
        />
      ))}
    </div>
  );
}

export function DiskAnalysisPage() {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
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
  const provisional = useCleanupScan((s) => s.provisional);
  const [cancelRequested, setCancelRequested] = useState(false);

  useEffect(() => {
    void loadState();
  }, [loadState]);
  useEffect(() => {
    if (!scanning) setCancelRequested(false);
  }, [scanning]);

  const meta = disk?.meta ?? null;
  const volume = disk?.overview?.volume ?? null;
  const currentNode = node?.view.node ?? null;
  const children = node?.view.children ?? [];
  const selectedChild = children.find((c) => c.path === selectedPath) ?? null;
  const moreAvailable =
    !!currentNode && currentNode.childCount > children.length;

  const categoryBytes = useMemo(() => {
    const map = new Map<string, number>();
    for (const c of currentNode?.categories ?? []) {
      map.set(c.key, c.allocatedBytes);
    }
    return map;
  }, [currentNode]);

  const used = volume ? volume.totalBytes - volume.availableBytes : 0;
  const total = volume?.totalBytes ?? 0;
  const available = volume?.availableBytes ?? 0;
  const devBytes = categoryBytes.get("dev_projects") ?? 0;
  const appBytes = categoryBytes.get("apps") ?? 0;
  const docBytes = [
    "documents",
    "video",
    "images",
    "audio",
    "archives",
    "installers",
  ].reduce((sum, key) => sum + (categoryBytes.get(key) ?? 0), 0);

  const doScan = () => {
    setCancelRequested(false);
    void startScan(null);
  };

  const doCancel = () => {
    setCancelRequested(true);
    void cancelScan();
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
    if (!currentNode) return;
    if (currentNode.parent === null) {
      void loadNode(null);
    } else {
      void loadNode(currentNode.parent);
    }
  };

  const reveal = (path: string) => {
    void cleanupApi
      .revealInFinder(path)
      .catch(() => toast("error", t("cleanup.smart.revealFailed")));
  };

  const headerActions =
    meta || scanning ? (
      <Button kind="default" disabled={scanning} onClick={doScan}>
        <RefreshCw className="size-3.5" aria-hidden />
        {t("cleanup.r8.rescan")}
      </Button>
    ) : undefined;

  if (scanning && !meta) {
    return (
      <CleanupPageShell>
        <PageHeader title={t("cleanup.r8.disk.title")} />
        <ScanningView
          title={t("cleanup.r8.scanMacTitle")}
          phase={t("cleanup.r8.scanPhaseDisk")}
          cancelLabel={t("cleanup.r8.stop")}
          cancellingLabel={t("cleanup.r8.stopping")}
          cancelRequested={cancelRequested}
          onCancel={doCancel}
          footnote={t("cleanup.r8.scanFootNote")}
        />
        <ProvisionalPreviewPanel preview={provisional} />
      </CleanupPageShell>
    );
  }

  if (!meta && !scanning) {
    return (
      <CleanupPageShell>
        <PageHeader
          title={t("cleanup.r8.disk.title")}
          actions={headerActions}
        />
        {error ? (
          <div className="cleanup-notice" role="alert">
            {localizeBackendText(error, locale)}
          </div>
        ) : null}
        <EmptyState
          icon={HardDrive}
          title={t("cleanup.r8.disk.title")}
          description={t("cleanup.r8.disk.emptyDesc")}
          actionLabel={t("cleanup.r8.scan")}
          onAction={doScan}
          busy={loading}
          footnote={t("cleanup.r8.disk.readonlyNote")}
        />
      </CleanupPageShell>
    );
  }

  const quickLinks = (
    <div className="mb-4 flex flex-wrap gap-2">
      {(
        [
          [
            "/cleanup/dev",
            Brush,
            "blue" as const,
            t("cleanup.r8.disk.goToDev"),
          ],
          [
            "/cleanup/apps",
            AppWindow,
            "neutral" as const,
            t("cleanup.r8.disk.goToApps"),
          ],
          [
            "/cleanup/large",
            FileSearch,
            "amber" as const,
            t("cleanup.r8.disk.goToLarge"),
          ],
          [
            "/cleanup/duplicates",
            Copy,
            "green" as const,
            t("cleanup.r8.disk.goToDupes"),
          ],
        ] as const
      ).map(([to, Icon, tone, label]) => (
        <button
          key={to}
          type="button"
          onClick={() => navigate(to)}
          className="flex items-center gap-2 rounded-lg border border-border px-3 py-1.5 text-xs text-text-secondary hover:bg-hover hover:text-text-primary"
        >
          <IconBadge icon={Icon} tone={tone} className="!size-6 !rounded-md" />
          {label}
        </button>
      ))}
    </div>
  );

  const selectedChildBar = selectedChild
    ? (() => {
        const child = selectedChild;
        return (
          <div className="mt-2 flex flex-wrap items-center gap-2 rounded-lg border border-border bg-card-secondary px-3 py-2 text-xs">
            <span className="min-w-0 flex-1 truncate font-medium">
              {localizeBackendText(child.name, locale)}
            </span>
            <span className="tabular-nums text-text-secondary">
              {formatBytes(child.allocatedBytes)} ·{" "}
              {(child.share * 100).toFixed(1)}%
            </span>
            {!child.package && !child.mountPoint ? (
              <Button
                kind="default"
                className="!h-7 !px-2.5 !text-[11px]"
                onClick={() => openChild(child)}
              >
                {t("cleanup.disk.enter")}
              </Button>
            ) : null}
            <Button
              kind="default"
              className="!h-7 !px-2.5 !text-[11px]"
              onClick={() => reveal(child.path)}
            >
              {t("cleanup.r8.reveal")}
            </Button>
          </div>
        );
      })()
    : null;

  const nodeHeader = currentNode ? (
    <div className="rounded-[11px] border border-border bg-card p-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            {currentNode.parent !== null ? (
              <button
                type="button"
                className="rounded-md p-1 text-text-secondary hover:bg-hover hover:text-text-primary"
                aria-label={t("cleanup.r8.disk.up")}
                onClick={goBack}
              >
                <ChevronRight className="size-4 rotate-180" aria-hidden />
              </button>
            ) : null}
            <h2 className="truncate text-[15px] font-semibold">
              {localizeBackendText(currentNode.name, locale)}
            </h2>
          </div>
          <div className="mt-1 text-xs text-text-secondary tabular-nums">
            {t("cleanup.r8.disk.folderCount", {
              n: currentNode.fileCount,
              d: currentNode.dirCount,
            })}{" "}
            · {formatBytes(currentNode.allocatedBytes)}
          </div>
          {currentNode.crumbs.length > 0 ? (
            <div className="mt-1.5 flex flex-wrap items-center gap-1 text-[11px] text-text-muted">
              <button
                type="button"
                className="rounded px-1 py-0.5 hover:bg-hover"
                onClick={() => void loadNode(null)}
              >
                Mac
              </button>
              {currentNode.crumbs.map((c, i) => (
                <span key={c.id} className="flex items-center gap-1">
                  <ChevronRight className="size-3" aria-hidden />
                  <button
                    type="button"
                    disabled={i === currentNode.crumbs.length - 1}
                    onClick={() => void loadNode(c.id)}
                    className={cn(
                      "max-w-[180px] truncate rounded px-1 py-0.5",
                      i === currentNode.crumbs.length - 1
                        ? "font-medium text-text-primary"
                        : "hover:bg-hover"
                    )}
                  >
                    {localizeBackendText(c.name, locale)}
                  </button>
                </span>
              ))}
            </div>
          ) : null}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Segmented
            label={t("cleanup.disk.viewMode")}
            value={viewMode}
            options={[
              ["treemap", t("cleanup.r8.disk.treemap")],
              ["list", t("cleanup.r8.disk.list")],
            ]}
            onChange={(m) => setViewMode(m)}
          />
          <select
            className="cleanup-select"
            aria-label={t("cleanup.disk.sortLabel")}
            value={sort}
            onChange={(e) => void setSort(e.target.value)}
          >
            <option value="size">{t("cleanup.disk.sortSize")}</option>
            <option value="name">{t("cleanup.disk.sortName")}</option>
          </select>
          {currentNode.parent !== null ? (
            <Button kind="default" onClick={goBack}>
              {t("cleanup.r8.disk.up")}
            </Button>
          ) : null}
        </div>
      </div>
      {selectedChildBar}
    </div>
  ) : null;

  return (
    <CleanupPageShell>
      <PageHeader
        title={t("cleanup.r8.disk.title")}
        subtitle={t("cleanup.r8.disk.categories")}
        actions={headerActions}
      />
      {error ? (
        <div className="cleanup-notice" role="alert">
          {localizeBackendText(error, locale)}
        </div>
      ) : null}
      {nodeError ? (
        <div className="cleanup-notice" role="alert">
          {localizeBackendText(nodeError, locale)}
        </div>
      ) : null}
      {scanning ? (
        <>
          <ScanStrip
            text={t("cleanup.r8.scanPhaseDisk")}
            cancelLabel={t("cleanup.r8.stop")}
            cancellingLabel={t("cleanup.r8.stopping")}
            cancelRequested={cancelRequested}
            onCancel={doCancel}
          />
          {provisional ? <ProvisionalPreviewPanel preview={provisional} /> : null}
        </>
      ) : null}
      {disk?.stale ? (
        <div className="cleanup-notice items-center" role="status">
          <span className="flex-1">{t("cleanup.disk.state.stale")}</span>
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
      {meta && meta.inaccessibleDirs > 0 ? (
        <div className="cleanup-notice" role="status">
          {t("cleanup.r8.disk.inaccessible")} ({meta.inaccessibleDirs})
        </div>
      ) : null}

      {meta && volume ? (
        <div className="cleanup-panel mb-4 px-5 py-4">
          <div className="flex flex-wrap items-baseline justify-between gap-2">
            <h2 className="text-[14px] font-semibold tabular-nums">
              {t("cleanup.r8.disk.usedOf", {
                used: formatBytes(used),
                total: formatBytes(total),
              })}
            </h2>
            <span className="text-xs text-text-secondary tabular-nums">
              {t("cleanup.r8.disk.available", { size: formatBytes(available) })}
            </span>
          </div>
          <div className="mt-3">
            <StorageBar
              used={used}
              total={total}
              available={available}
              dev={devBytes}
              apps={appBytes}
              docs={docBytes}
            />
          </div>
          <div className="mt-3 flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-text-secondary">
            {[
              ["dev", devBytes],
              ["apps", appBytes],
              ["docs", docBytes],
            ].map(([key, bytes]) => (
              <span key={key as string} className="flex items-center gap-1.5">
                <i
                  className="block size-2.5 rounded-sm"
                  style={{
                    background:
                      SEGMENT_COLORS[key as keyof typeof SEGMENT_COLORS],
                  }}
                />
                {key === "dev"
                  ? t("cleanup.r8.disk.categoryDev")
                  : key === "apps"
                    ? t("cleanup.r8.disk.categoryApps")
                    : t("cleanup.r8.disk.categoryDocs")}{" "}
                {formatBytes(bytes as number)}
              </span>
            ))}
            <span className="flex items-center gap-1.5">
              <i
                className="block size-2.5 rounded-sm"
                style={{ background: SEGMENT_COLORS.other }}
              />
              {t("cleanup.r8.disk.categoryOther")}
            </span>
            <span className="flex items-center gap-1.5">
              <i
                className="block size-2.5 rounded-sm border border-border"
                style={{ background: SEGMENT_COLORS.free }}
              />
              {t("cleanup.r8.disk.categoryFree")}
            </span>
          </div>
        </div>
      ) : null}

      {quickLinks}

      {nodeLoading && !currentNode ? (
        <div className="cleanup-panel flex items-center gap-2 px-4 py-8 text-sm text-text-secondary">
          <span className="spinner" aria-hidden />
          {t("cleanup.disk.loadingNode")}
        </div>
      ) : null}

      {currentNode ? nodeHeader : null}

      {currentNode && currentNode.childCount === 0 ? (
        <div className="cleanup-panel mt-3 px-6 py-10 text-center text-sm text-text-secondary">
          {currentNode.fileCount > 0
            ? t("cleanup.disk.emptyDirFiles", { n: currentNode.fileCount })
            : t("cleanup.disk.emptyDirDesc")}
        </div>
      ) : null}

      {children.length > 0 ? (
        <>
          {viewMode === "treemap" ? (
            <div className="mt-3">
              <Treemap
                node={currentNode as DiskNodeView}
                children={children}
                selectedPath={selectedPath}
                onSelect={(p) => setSelected(p)}
                onOpen={(c) => openChild(c)}
                onBack={goBack}
              />
            </div>
          ) : null}

          <div className="cleanup-panel mt-3 overflow-x-auto">
            <div className="flex items-center gap-3 border-b border-border bg-card-secondary px-4 py-2 text-[11px] text-text-muted">
              <span className="min-w-0 flex-1">
                {t("cleanup.disk.colName")}
              </span>
              <span className="w-[100px] text-right">
                {t("cleanup.disk.colAllocated")}
              </span>
              <span className="hidden w-[90px] text-right sm:block">
                {t("cleanup.disk.colFiles")}
              </span>
              <span className="w-[70px]" />
            </div>
            {children.map((c) => {
              const active = c.path === selectedPath;
              return (
                <div
                  key={c.id}
                  role="button"
                  tabIndex={0}
                  className={cn(
                    "flex cursor-pointer items-center gap-3 border-b border-border px-4 py-2.5 text-[13px] last:border-b-0 hover:bg-hover",
                    active && "bg-selected"
                  )}
                  onClick={() => setSelected(c.path)}
                  onDoubleClick={() => openChild(c)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      setSelected(c.path);
                      openChild(c);
                    } else if (e.key === " ") {
                      e.preventDefault();
                      setSelected(c.path);
                    }
                  }}
                >
                  <span className="flex min-w-0 flex-1 items-center gap-2">
                    <FolderOpen
                      className="size-4 flex-none text-text-muted"
                      aria-hidden
                    />
                    <span className="truncate font-medium" title={c.name}>
                      {localizeBackendText(c.name, locale)}
                    </span>
                    {c.package ? (
                      <Tag tone="neutral">{t("cleanup.disk.package")}</Tag>
                    ) : null}
                    {c.inaccessibleCount > 0 ? (
                      <Tag tone="warn">
                        {t("cleanup.disk.partial", {
                          n: c.inaccessibleCount,
                        })}
                      </Tag>
                    ) : null}
                  </span>
                  <span className="cleanup-num w-[100px] text-[13px] font-semibold">
                    {formatBytes(c.allocatedBytes)}
                  </span>
                  <span className="cleanup-num hidden w-[90px] text-xs text-text-secondary sm:block">
                    {c.fileCount.toLocaleString()}
                  </span>
                  <span className="w-[70px] text-right">
                    {!c.package && !c.mountPoint ? (
                      <Button
                        kind="ghost"
                        className="!h-6 !px-1.5 !text-[11px]"
                        onClick={(e) => {
                          e.stopPropagation();
                          openChild(c);
                        }}
                      >
                        {t("cleanup.disk.enter")}
                      </Button>
                    ) : null}
                  </span>
                  <ChevronRight
                    className="size-4 flex-none text-text-muted"
                    aria-hidden
                  />
                </div>
              );
            })}
          </div>
          {moreAvailable ? (
            <div className="mt-2 flex items-center justify-between text-xs text-text-secondary">
              <span>
                {t("cleanup.disk.shownOf", {
                  shown: children.length,
                  total: currentNode?.childCount ?? 0,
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
          ) : null}
        </>
      ) : null}

      {meta ? (
        <p className="mt-4 text-[11px] text-text-muted">
          {t("cleanup.r8.disk.readonlyNote")}
        </p>
      ) : null}
    </CleanupPageShell>
  );
}

export default DiskAnalysisPage;
