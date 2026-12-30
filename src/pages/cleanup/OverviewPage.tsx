import { useEffect } from "react";
import { useNavigate } from "react-router-dom";
import {
  AppWindow,
  Brush,
  Clock,
  Copy,
  FileSearch,
  FolderSearch,
  HardDrive,
  RefreshCw,
  Rocket,
  ShieldAlert,
  Sparkles,
  Trash2,
} from "lucide-react";
import { Button, Notice, Tag } from "@/components/ui";
import {
  formatBytes,
  formatIso,
  historyDisplayStatus,
  localizeBackendText,
} from "@/lib/cleanupFormat";
import { historyKindKey } from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { ModuleStatus } from "@/types/cleanupR3";

function moduleStateText(
  t: (k: string, vars?: Record<string, string | number>) => string,
  status: ModuleStatus,
  locale: string
): string {
  if (!status.loaded) return t("cleanup.overview.moduleNotScanned");
  if (status.state === "running") return t("cleanup.overview.moduleRunning");
  if (status.stale) return t("cleanup.overview.moduleStale");
  if (status.lastScanAtMs && status.lastScanAtMs > 0) {
    return t("cleanup.last_scan", {
      time: formatIso(new Date(status.lastScanAtMs).toISOString(), locale),
    });
  }
  return t("cleanup.overview.moduleReady");
}

export function OverviewPage() {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const overview = useCleanupR3((s) => s.overview);
  const loading = useCleanupR3((s) => s.overviewLoading);
  const error = useCleanupR3((s) => s.overviewError);
  const load = useCleanupR3((s) => s.loadOverview);
  const devStatus = useCleanup((s) => s.status);
  const historyLoading = useCleanup((s) => s.historyLoading);

  useEffect(() => {
    void load();
  }, [load]);

  const v = overview?.volume;
  const usedPct =
    v && v.totalBytes > 0
      ? Math.min(100, Math.max(0, (v.usedBytes / v.totalBytes) * 100))
      : null;

  const cardClass =
    "flex min-w-0 flex-col gap-2 rounded-lg border border-border bg-card px-4 py-3 text-left transition-colors hover:bg-hover";

  const smartStatus: ModuleStatus = overview?.smart ?? {
    loaded: false,
    stale: false,
    lastScanAtMs: null,
    state: "idle",
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-5">
      <div className="mx-auto max-w-[1320px] pb-8 pt-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2 className="text-[17px] font-semibold">
              {t("cleanup.overview.title")}
            </h2>
            <p className="mt-0.5 text-xs text-text-secondary">
              {t("cleanup.overview.subtitle")}
            </p>
          </div>
          <Button kind="default" busy={loading} onClick={() => void load()}>
            <RefreshCw className="size-3.5" />
            {t("cleanup.refresh")}
          </Button>
        </div>

        {error && (
          <div className="mt-3">
            <Notice tone="bad">{localizeBackendText(error, locale)}</Notice>
          </div>
        )}

        {loading && !overview && (
          <div className="mt-6 grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
            {[0, 1, 2, 3].map((i) => (
              <div
                key={i}
                className="h-24 animate-pulse rounded-lg border border-border bg-card"
              />
            ))}
          </div>
        )}

        {overview && (
          <>
            {overview.warnings.length > 0 && (
              <div className="mt-3 flex flex-col gap-2">
                {overview.warnings.map((w, i) => (
                  <Notice key={i} tone="warn">
                    {localizeBackendText(w, locale)}
                  </Notice>
                ))}
              </div>
            )}

            <div className="mt-4 grid grid-cols-1 gap-3 lg:grid-cols-[1.4fr_1fr]">
              <div className="rounded-lg border border-border bg-card px-4 py-3">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <HardDrive
                      className="size-4 text-text-secondary"
                      aria-hidden="true"
                    />
                    <h3 className="text-[14px] font-semibold">
                      {t("cleanup.overview.disk")}
                    </h3>
                  </div>
                  {v && (
                    <Tag tone={v.readOnly ? "warn" : "neutral"}>
                      {v.fsType} ·{" "}
                      {v.network
                        ? t("cleanup.disk.network")
                        : t("cleanup.disk.local")}
                    </Tag>
                  )}
                </div>
                {v ? (
                  <>
                    <div className="mt-3 flex items-baseline gap-2">
                      <span className="text-2xl font-semibold tabular-nums">
                        {formatBytes(v.availableBytes)}
                      </span>
                      <span className="text-xs text-text-secondary">
                        {t("cleanup.overview.availableOf", {
                          total: formatBytes(v.totalBytes),
                        })}
                      </span>
                    </div>
                    <div
                      role="progressbar"
                      aria-label={t("cleanup.overview.diskUsed")}
                      aria-valuemin={0}
                      aria-valuemax={100}
                      aria-valuenow={Math.round(usedPct ?? 0)}
                      className="mt-2.5 h-2 w-full overflow-hidden rounded-full bg-hover"
                    >
                      <div
                        className="h-full rounded-full bg-accent"
                        style={{ width: `${usedPct ?? 0}%` }}
                      />
                    </div>
                    <div className="mt-1.5 flex justify-between text-xs text-text-secondary">
                      <span>
                        {t("cleanup.overview.used", {
                          size: formatBytes(v.usedBytes),
                        })}
                      </span>
                      <span>
                        {t("cleanup.disk.mount", { path: v.mountPoint })}
                      </span>
                    </div>
                    <p className="mt-2 text-[11px] text-text-muted">
                      {t("cleanup.overview.apfsNote")}
                    </p>
                  </>
                ) : (
                  <p className="mt-2 text-xs text-text-secondary">
                    {t("cleanup.overview.diskUnavailable")}
                  </p>
                )}
              </div>

              <div className="grid grid-cols-2 gap-3">
                <div className="rounded-lg border border-border bg-card px-4 py-3">
                  <div className="text-xs text-text-secondary">
                    {t("cleanup.overview.recommended")}
                  </div>
                  <div className="mt-1 text-xl font-semibold tabular-nums">
                    {smartStatus.loaded
                      ? formatBytes(overview.smartDefaultBytes)
                      : "—"}
                  </div>
                  <div className="text-[11px] text-text-muted">
                    {smartStatus.loaded
                      ? t("cleanup.overview.recommendedHint", {
                          n: overview.smartDefaultCount,
                        })
                      : t("cleanup.overview.notScannedYet")}
                  </div>
                </div>
                <div className="rounded-lg border border-border bg-card px-4 py-3">
                  <div className="text-xs text-text-secondary">
                    {t("cleanup.overview.quarantine")}
                  </div>
                  <div className="mt-1 text-xl font-semibold tabular-nums">
                    {formatBytes(overview.quarantineBytes)}
                  </div>
                  <div className="text-[11px] text-text-muted">
                    {t("cleanup.overview.quarantineHint", {
                      n: overview.quarantineCount,
                    })}
                  </div>
                </div>
                <div className="rounded-lg border border-border bg-card px-4 py-3">
                  <div className="text-xs text-text-secondary">
                    {t("cleanup.overview.trash")}
                  </div>
                  <div className="mt-1 text-xl font-semibold tabular-nums">
                    {overview.trash.exists
                      ? overview.trash.sizeKnown
                        ? formatBytes(overview.trash.allocatedBytes)
                        : "—"
                      : formatBytes(0)}
                  </div>
                  <div className="text-[11px] text-text-muted">
                    {t("cleanup.overview.trashHint")}
                  </div>
                </div>
                <div className="rounded-lg border border-border bg-card px-4 py-3">
                  <div className="text-xs text-text-secondary">
                    {t("cleanup.overview.appsStat")}
                  </div>
                  <div className="mt-1 text-xl font-semibold tabular-nums">
                    {overview.apps.loaded ? overview.appsCount : "—"}
                  </div>
                  <div className="text-[11px] text-text-muted">
                    {overview.apps.loaded
                      ? t("cleanup.overview.appsHint")
                      : t("cleanup.overview.notScannedYet")}
                  </div>
                </div>
              </div>
            </div>

            <div className="mt-5">
              <h3 className="text-[14px] font-semibold">
                {t("cleanup.overview.shortcuts")}
              </h3>
              <div className="mt-2 grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
                <button
                  type="button"
                  className={cardClass}
                  onClick={() => navigate("/cleanup/smart")}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="flex items-center gap-2 text-[13px] font-semibold">
                      <Sparkles
                        className="size-4 text-text-secondary"
                        aria-hidden="true"
                      />
                      {t("cleanup.tab.smart")}
                    </span>
                    <Tag
                      tone={
                        smartStatus.stale
                          ? "warn"
                          : overview.smart.loaded
                            ? "live"
                            : "neutral"
                      }
                    >
                      {moduleStateText(t, smartStatus, locale)}
                    </Tag>
                  </div>
                  <div className="text-xl font-semibold tabular-nums">
                    {overview.smart.loaded
                      ? formatBytes(overview.smartDefaultBytes)
                      : "—"}
                  </div>
                  <div className="text-[11px] text-text-muted">
                    {overview.smart.loaded
                      ? t("cleanup.overview.smartHint", {
                          n: overview.smartItemCount,
                          selectable: formatBytes(
                            overview.smartSelectableBytes
                          ),
                        })
                      : t("cleanup.overview.smartNotScanned")}
                  </div>
                </button>

                <button
                  type="button"
                  className={cardClass}
                  onClick={() => navigate("/cleanup/dev")}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="flex items-center gap-2 text-[13px] font-semibold">
                      <Brush
                        className="size-4 text-text-secondary"
                        aria-hidden="true"
                      />
                      {t("cleanup.tab.dev")}
                    </span>
                    <Tag
                      tone={devStatus?.state === "running" ? "warn" : "neutral"}
                    >
                      {devStatus?.state === "running"
                        ? t("cleanup.overview.moduleRunning")
                        : overview.devSnapshotSavedAt
                          ? t("cleanup.overview.moduleReady")
                          : t("cleanup.overview.moduleNotScanned")}
                    </Tag>
                  </div>
                  <div className="text-xs text-text-secondary">
                    {overview.devSnapshotSavedAt
                      ? t("cleanup.last_scan", {
                          time: formatIso(overview.devSnapshotSavedAt, locale),
                        })
                      : t("cleanup.overview.devNotScanned")}
                  </div>
                  <div className="text-[11px] text-text-muted">
                    {t("cleanup.overview.devHint")}
                  </div>
                </button>

                <button
                  type="button"
                  className={cardClass}
                  onClick={() => navigate("/cleanup/apps")}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="flex items-center gap-2 text-[13px] font-semibold">
                      <AppWindow
                        className="size-4 text-text-secondary"
                        aria-hidden="true"
                      />
                      {t("cleanup.tab.apps")}
                    </span>
                    <Tag
                      tone={
                        overview.apps.stale
                          ? "warn"
                          : overview.apps.loaded
                            ? "live"
                            : "neutral"
                      }
                    >
                      {moduleStateText(t, overview.apps, locale)}
                    </Tag>
                  </div>
                  <div className="text-xs text-text-secondary">
                    {overview.apps.loaded
                      ? t("cleanup.overview.appsCountN", {
                          n: overview.appsCount,
                        })
                      : t("cleanup.overview.appsNotScanned")}
                  </div>
                  <div className="text-[11px] text-text-muted">
                    {t("cleanup.overview.appsHint2")}
                  </div>
                </button>

                <button
                  type="button"
                  className={cardClass}
                  onClick={() => navigate("/cleanup/disk")}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="flex items-center gap-2 text-[13px] font-semibold">
                      <FolderSearch
                        className="size-4 text-text-secondary"
                        aria-hidden="true"
                      />
                      {t("cleanup.tab.diskAnalysis")}
                    </span>
                    <Tag
                      tone={
                        overview.diskScan.stale
                          ? "warn"
                          : overview.diskScan.loaded
                            ? "live"
                            : "neutral"
                      }
                    >
                      {moduleStateText(t, overview.diskScan, locale)}
                    </Tag>
                  </div>
                  <div
                    className="truncate font-mono text-[11px] text-text-secondary"
                    title={overview.diskRoot ?? ""}
                  >
                    {overview.diskRoot ?? t("cleanup.overview.diskNotScanned")}
                  </div>
                  <div className="text-[11px] text-text-muted">
                    {overview.diskScan.loaded
                      ? t("cleanup.overview.diskScanned", {
                          size: formatBytes(overview.diskTotalAllocatedBytes),
                          n: overview.diskInaccessible,
                        })
                      : t("cleanup.overview.diskHint")}
                  </div>
                </button>

                <button
                  type="button"
                  className={cardClass}
                  onClick={() => navigate("/cleanup/large")}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="flex items-center gap-2 text-[13px] font-semibold">
                      <FileSearch
                        className="size-4 text-text-secondary"
                        aria-hidden="true"
                      />
                      {t("cleanup.tab.large")}
                    </span>
                    <Tag
                      tone={
                        overview.large.stale
                          ? "warn"
                          : overview.large.loaded
                            ? "live"
                            : "neutral"
                      }
                    >
                      {moduleStateText(t, overview.large, locale)}
                    </Tag>
                  </div>
                  <div className="text-xs text-text-secondary">
                    {overview.large.loaded
                      ? t("cleanup.overview.largeCount", {
                          n: overview.largeTotalFound,
                        })
                      : t("cleanup.overview.largeNotScanned")}
                  </div>
                  <div className="text-[11px] text-text-muted">
                    {t("cleanup.overview.largeHint")}
                  </div>
                </button>

                <button
                  type="button"
                  className={cardClass}
                  onClick={() => navigate("/cleanup/duplicates")}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="flex items-center gap-2 text-[13px] font-semibold">
                      <Copy
                        className="size-4 text-text-secondary"
                        aria-hidden="true"
                      />
                      {t("cleanup.tab.dupes")}
                    </span>
                    <Tag
                      tone={
                        overview.dupes.stale
                          ? "warn"
                          : overview.dupes.loaded
                            ? "live"
                            : "neutral"
                      }
                    >
                      {moduleStateText(t, overview.dupes, locale)}
                    </Tag>
                  </div>
                  <div className="text-xs text-text-secondary">
                    {overview.dupes.loaded
                      ? t("cleanup.overview.dupesCount", {
                          n: overview.dupesGroups,
                          size: formatBytes(overview.dupesReclaimableBytes),
                        })
                      : t("cleanup.overview.dupesNotScanned")}
                  </div>
                  <div className="text-[11px] text-text-muted">
                    {t("cleanup.overview.dupesHint")}
                  </div>
                </button>

                <button
                  type="button"
                  className={cardClass}
                  onClick={() => navigate("/cleanup/startup")}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="flex items-center gap-2 text-[13px] font-semibold">
                      <Rocket
                        className="size-4 text-text-secondary"
                        aria-hidden="true"
                      />
                      {t("cleanup.tab.startup")}
                    </span>
                    <Tag
                      tone={
                        overview.startupAttention > 0
                          ? "warn"
                          : overview.startup.loaded
                            ? "live"
                            : "neutral"
                      }
                    >
                      {moduleStateText(t, overview.startup, locale)}
                    </Tag>
                  </div>
                  <div className="text-xs text-text-secondary">
                    {overview.startup.loaded
                      ? t("cleanup.overview.startupCount", {
                          n: overview.startupTotal,
                          attention: overview.startupAttention,
                        })
                      : t("cleanup.overview.startupNotScanned")}
                  </div>
                  <div className="text-[11px] text-text-muted">
                    {t("cleanup.overview.startupHint")}
                  </div>
                </button>

                <button
                  type="button"
                  className={cardClass}
                  onClick={() => navigate("/cleanup/leftovers")}
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="flex items-center gap-2 text-[13px] font-semibold">
                      <Trash2
                        className="size-4 text-text-secondary"
                        aria-hidden="true"
                      />
                      {t("cleanup.tab.leftovers")}
                    </span>
                    <Tag tone="neutral">{t("cleanup.overview.open")}</Tag>
                  </div>
                  <div className="text-xs text-text-secondary">
                    {t("cleanup.overview.leftoversHint")}
                  </div>
                </button>
              </div>
            </div>

            <div className="mt-5 grid grid-cols-1 gap-3 lg:grid-cols-[1.4fr_1fr]">
              <div className="rounded-lg border border-border bg-card px-4 py-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h3 className="flex items-center gap-2 text-[14px] font-semibold">
                    <Clock
                      className="size-4 text-text-secondary"
                      aria-hidden="true"
                    />
                    {t("cleanup.overview.recentHistory")}
                  </h3>
                  <Button
                    kind="ghost"
                    onClick={() => navigate("/cleanup/history")}
                  >
                    {t("cleanup.overview.allHistory")}
                  </Button>
                </div>
                {overview.recentHistory.length === 0 ? (
                  <p className="mt-3 text-xs text-text-secondary">
                    {historyLoading
                      ? t("cleanup.scanning")
                      : t("cleanup.overview.noHistory")}
                  </p>
                ) : (
                  <ul className="mt-2 divide-y divide-border">
                    {overview.recentHistory.slice(0, 5).map((h) => {
                      const st = historyDisplayStatus(
                        h.status,
                        h.itemsCompleted,
                        h.itemsSkipped,
                        h.itemsFailed
                      );
                      return (
                        <li key={h.id} className="flex items-center gap-2 py-2">
                          <Tag tone={st.tone}>{t(st.key, h.status)}</Tag>
                          <div className="min-w-0 flex-1">
                            <div className="truncate text-[13px] font-medium">
                              {t(historyKindKey(h.kind), h.kind)}
                              <span className="ml-1.5 text-xs font-normal text-text-secondary">
                                {t("cleanup.r3.dialog.items", {
                                  n: h.itemsTotal,
                                })}
                              </span>
                            </div>
                            <div className="text-[11px] text-text-muted">
                              {formatIso(h.startedAt, locale)}
                              {h.freedBytes > 0 &&
                                ` · ${t("cleanup.r3.result.fShort", {
                                  size: formatBytes(h.freedBytes),
                                })}`}
                              {h.quarantinedBytes > 0 &&
                                ` · ${t("cleanup.r3.result.qShort", {
                                  size: formatBytes(h.quarantinedBytes),
                                })}`}
                            </div>
                          </div>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </div>

              <div className="flex flex-col gap-3">
                <div className="rounded-lg border border-border bg-card px-4 py-3">
                  <h3 className="flex items-center gap-2 text-[14px] font-semibold">
                    <ShieldAlert
                      className="size-4 text-text-secondary"
                      aria-hidden="true"
                    />
                    {t("cleanup.overview.safetyTitle")}
                  </h3>
                  <ul className="mt-2 list-disc space-y-1 pl-4 text-xs text-text-secondary">
                    <li>{t("cleanup.overview.safety1")}</li>
                    <li>{t("cleanup.overview.safety2")}</li>
                    <li>{t("cleanup.overview.safety3")}</li>
                  </ul>
                  <div className="mt-2.5 flex items-center justify-between text-xs">
                    <span className="text-text-secondary">
                      {t("cleanup.overview.protections", {
                        n: overview.protectionsCount,
                      })}
                    </span>
                    <Button
                      kind="ghost"
                      onClick={() => navigate("/cleanup/settings")}
                    >
                      {t("cleanup.tab.settings")}
                    </Button>
                  </div>
                </div>
                <div className="rounded-lg border border-border bg-card px-4 py-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <div className="text-xs text-text-secondary">
                        {t("cleanup.overview.quarantineManage")}
                      </div>
                      <div className="text-[13px] font-medium">
                        {t("cleanup.overview.quarantineManageHint", {
                          n: overview.quarantineCount,
                        })}
                      </div>
                    </div>
                    <Button
                      kind="default"
                      onClick={() => navigate("/cleanup/quarantine")}
                    >
                      {t("cleanup.tab.quarantine")}
                    </Button>
                  </div>
                </div>
              </div>
            </div>
          </>
        )}
      </div>
    </div>
  );
}

export default OverviewPage;
