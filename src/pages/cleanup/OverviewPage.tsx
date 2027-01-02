import { useEffect, useMemo } from "react";
import { useNavigate } from "react-router-dom";
import {
  AppWindow,
  Brush,
  ChevronRight,
  Clock,
  Copy,
  FileSearch,
  FolderSearch,
  HardDrive,
  RefreshCw,
  ShieldAlert,
  Sparkles,
} from "lucide-react";
import { Button } from "@/components/ui";
import { IconBadge, ScanningView } from "@/components/cleanup/r8";
import { ProvisionalPreviewPanel } from "@/components/cleanup/ProvisionalPreview";
import { formatBytes } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import { useCleanupR3 } from "@/store/cleanupR3";
import { useCleanupScan } from "@/store/cleanupScan";
import { useRecommendedCleanup } from "@/store/cleanupRecommended";
import type { CleanupTone } from "@/components/cleanup/r8";

function useTimeText(ms: number | null | undefined, locale: string) {
  return useMemo(() => {
    if (!ms) return "";
    try {
      return new Intl.DateTimeFormat(locale === "zh" ? "zh-CN" : "en-US", {
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      }).format(new Date(ms));
    } catch {
      return "";
    }
  }, [ms, locale]);
}

export function OverviewPage() {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const overview = useCleanupR3((s) => s.overview);
  const loadOverview = useCleanupR3((s) => s.loadOverview);
  const devScan = useCleanup((s) => s.scan);
  const fullScanState = useCleanupScan((s) => s.state);
  const fullScanPhase = useCleanupScan((s) => s.phase);
  const fullScanError = useCleanupScan((s) => s.errorCode);
  const fullScanMessage = useCleanupScan((s) => s.errorMessage);
  const cancelRequested = useCleanupScan((s) => s.cancelRequested);
  const provisional = useCleanupScan((s) => s.provisional);
  const startFullScan = useCleanupScan((s) => s.startFullScan);
  const cancelFullScan = useCleanupScan((s) => s.cancelFullScan);
  const reviewRecommended = useRecommendedCleanup((s) => s.review);

  useEffect(() => {
    void loadOverview();
  }, [loadOverview]);

  useEffect(() => {
    if (
      fullScanState === "completed" ||
      fullScanState === "partial" ||
      fullScanState === "cancelled" ||
      fullScanState === "failed"
    ) {
      void loadOverview();
    }
  }, [fullScanState, loadOverview]);

  const lastScanMs = useMemo(() => {
    if (!overview) return null;
    const times = [
      overview.smart.lastScanAtMs,
      overview.dev.lastScanAtMs,
      overview.diskScan.lastScanAtMs,
      overview.large.lastScanAtMs,
      overview.dupes.lastScanAtMs,
    ].filter((v): v is number => typeof v === "number" && v > 0);
    return times.length ? Math.max(...times) : null;
  }, [overview]);
  const lastScanText = useTimeText(lastScanMs, locale);

  const hasResult =
    !!overview &&
    (overview.smart.loaded ||
      overview.dev.loaded ||
      overview.diskScan.loaded ||
      overview.large.loaded ||
      overview.dupes.loaded);

  const volume = overview?.volume ?? null;
  const available = volume?.availableBytes ?? 0;
  const used = volume?.usedBytes ?? 0;
  const total = volume?.totalBytes ?? 0;
  const usedPct =
    total > 0 ? Math.min(100, Math.max(0, (used / total) * 100)) : 0;

  const recommended = overview?.recommendedCleanupBytes ?? 0;
  const smartRecommended = overview?.smartDefaultBytes ?? 0;
  const devRecommended = overview?.devRecommendedBytes ?? 0;

  const scanning = fullScanState === "running";
  const phaseText = (() => {
    switch (fullScanPhase) {
      case "disk":
        return t("cleanup.r8.scanPhaseDisk");
      case "large":
        return t("cleanup.r8.scanPhaseLarge");
      case "dupes":
        return t("cleanup.r8.scanPhaseDupes");
      case "dev":
        return t("cleanup.r8.scanPhaseDev");
      case "smart":
        return t("cleanup.r8.scanPhaseSmart");
      default:
        return "";
    }
  })();

  if (scanning) {
    return (
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto w-full max-w-[1260px] px-6 pt-6 max-[820px]:px-4">
          <h1 className="text-[19px] font-semibold tracking-[-0.3px]">
            {t("cleanup.overview.title")}
          </h1>
        </div>
        <ScanningView
          title={t("cleanup.r8.scanMacTitle")}
          phase={phaseText}
          detail={
            provisional && provisional.entries > 0
              ? `${provisional.files.toLocaleString()} · ${formatBytes(provisional.allocatedBytes)}`
              : overview?.smartDefaultBytes
                ? t("cleanup.r8.foundSoFar", {
                    size: formatBytes(overview.smartDefaultBytes),
                  })
                : devScan && devScan.projects.length > 0
                  ? t("cleanup.scan_projects", { n: devScan.projects.length })
                  : undefined
          }
          cancelLabel={t("cleanup.r8.stop")}
          cancellingLabel={t("cleanup.r8.stopping")}
          cancelRequested={cancelRequested}
          onCancel={() => void cancelFullScan()}
          footnote={t("cleanup.r8.scanFootNote")}
        />
        <ProvisionalPreviewPanel preview={provisional} />
      </div>
    );
  }

  const row = (
    to: string,
    icon: typeof Sparkles,
    tone: CleanupTone,
    title: string,
    desc: string,
    value?: string,
    hint?: string
  ) => (
    <button
      type="button"
      className="cleanup-row"
      data-clickable="true"
      onClick={() => navigate(to)}
    >
      <IconBadge icon={icon} tone={tone} />
      <span className="min-w-0 flex-1 text-left">
        <span className="block text-[13px] font-semibold">{title}</span>
        <span className="mt-1 block truncate text-xs text-text-secondary">
          {desc}
        </span>
      </span>
      {value ? (
        <span className="cleanup-num">
          <span className="block text-[14px] font-semibold">{value}</span>
          {hint ? (
            <span className="block text-[11px] text-text-muted">{hint}</span>
          ) : null}
        </span>
      ) : null}
      <ChevronRight className="size-4 flex-none text-text-muted" aria-hidden />
    </button>
  );

  const shortcut = (
    to: string,
    icon: typeof Sparkles,
    tone: CleanupTone,
    title: string,
    desc: string
  ) => (
    <button
      type="button"
      onClick={() => navigate(to)}
      className="flex min-w-0 items-center gap-3 rounded-[10px] border border-border px-4 py-3.5 text-left transition-colors hover:bg-hover"
    >
      <IconBadge icon={icon} tone={tone} className="!size-8 !rounded-lg" />
      <span className="min-w-0 flex-1">
        <span className="block text-[13px] font-semibold">{title}</span>
        <span className="mt-0.5 block truncate text-[11px] text-text-secondary">
          {desc}
        </span>
      </span>
      <ChevronRight className="size-4 flex-none text-text-muted" aria-hidden />
    </button>
  );

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto w-full max-w-[1260px] px-6 pb-8 pt-6 max-[820px]:px-4">
        <div className="mb-5 flex flex-wrap items-center justify-between gap-3">
          <div>
            <h1 className="text-[19px] font-semibold tracking-[-0.3px]">
              {t("cleanup.overview.title")}
            </h1>
            {hasResult && lastScanText ? (
              <p className="mt-1.5 text-xs text-text-secondary">
                {fullScanState === "completed"
                  ? t("cleanup.r8.ov.justScanned")
                  : t("cleanup.r8.ov.lastScanAt", { time: lastScanText })}
              </p>
            ) : null}
          </div>
          {hasResult ? (
            <Button
              kind="default"
              onClick={() => void startFullScan()}
              disabled={scanning}
            >
              <RefreshCw className="size-3.5" aria-hidden />
              {t("cleanup.r8.rescan")}
            </Button>
          ) : null}
        </div>

        {fullScanState === "failed" ? (
          <div className="cleanup-notice" role="alert">
            {t("cleanup.r8.scanFailed")}
            {fullScanMessage ? ` · ${fullScanMessage}` : ""}
            {fullScanError ? ` (${fullScanError})` : ""}
          </div>
        ) : null}
        {fullScanState === "cancelled" ? (
          <div className="mb-3 rounded-lg border border-border bg-card-secondary px-3 py-2 text-xs text-text-secondary">
            {t("cleanup.r8.scanCancelled")}
          </div>
        ) : null}
        {fullScanState === "partial" ? (
          <div
            className="mb-3 rounded-lg border border-border bg-card-secondary px-3 py-2 text-xs text-text-secondary"
            role="status"
          >
            {t("cleanup.r8.scanPartial")}
          </div>
        ) : null}

        <div className="cleanup-hero">
          <div className="flex min-w-0 items-center gap-5">
            <div
              className="cleanup-ring"
              style={{
                background: `conic-gradient(var(--color-accent) ${
                  usedPct
                }%, var(--color-border) 0)`,
              }}
              role="img"
              aria-label={t("cleanup.r8.ov.usedOf", {
                used: formatBytes(used),
                total: formatBytes(total),
              })}
            >
              <HardDrive className="size-8 text-text-primary" aria-hidden />
            </div>
            <div className="min-w-0">
              <div className="text-xs text-text-secondary">
                {t("cleanup.r8.ov.availableLabel")}
              </div>
              <div className="mt-1 text-[34px] font-semibold leading-tight tracking-[-1px] tabular-nums">
                {formatBytes(available)}
              </div>
              <p className="mt-1 text-xs text-text-secondary">
                {t("cleanup.r8.ov.usedOf", {
                  used: formatBytes(used),
                  total: formatBytes(total),
                })}
              </p>
            </div>
          </div>
          <div className="cleanup-hero-right">
            {hasResult ? (
              <>
                <div className="text-xs text-text-secondary">
                  {t("cleanup.r8.recommended")}
                </div>
                <div className="mb-2 mt-1 text-[28px] font-semibold leading-tight tracking-[-0.6px] tabular-nums">
                  {formatBytes(recommended)}
                </div>
                <p className="text-xs leading-relaxed text-text-secondary">
                  {recommended > 0
                    ? t("cleanup.r8.ov.recommendedSub")
                    : t("cleanup.r8.ov.noRecommended")}
                </p>
                {recommended > 0 ? (
                  <button
                    type="button"
                    className="btn mt-4 h-9 px-4 text-[13px]"
                    data-kind="primary"
                    onClick={() => {
                      if (
                        !devScan ||
                        devScan.stale ||
                        devScan.historical ||
                        (overview?.dev.loaded && overview.dev.stale)
                      ) {
                        void startFullScan();
                        return;
                      }
                      void reviewRecommended();
                    }}
                  >
                    <Sparkles className="size-3.5" aria-hidden />
                    {t("cleanup.r8.ov.cleanRecommended")}
                  </button>
                ) : null}
              </>
            ) : (
              <>
                <h2 className="text-[14px] font-semibold">
                  {t("cleanup.r8.ov.unscannedTitle")}
                </h2>
                <p className="mt-1.5 text-xs leading-relaxed text-text-secondary">
                  {t("cleanup.r8.ov.unscannedDesc")}
                </p>
                <Button
                  kind="primary"
                  className="mt-4 h-10 px-6 text-[13px]"
                  onClick={() => void startFullScan()}
                >
                  {t("cleanup.r8.scan")}
                </Button>
              </>
            )}
          </div>
        </div>

        <div className="mb-3 mt-6 flex items-center justify-between gap-2">
          <h2 className="text-[15px] font-semibold">
            {t("cleanup.r8.ov.spaceCleanup")}
          </h2>
          {hasResult ? (
            <span className="text-xs text-text-secondary">
              {t("cleanup.r8.ov.other")}
            </span>
          ) : null}
        </div>
        <div className="cleanup-panel">
          {row(
            "/cleanup/smart",
            Sparkles,
            "blue",
            t("cleanup.tab.smart"),
            t("cleanup.r8.ov.smartDesc"),
            overview?.smart.loaded ? formatBytes(smartRecommended) : undefined
          )}
          {row(
            "/cleanup/dev",
            Brush,
            "violet",
            t("cleanup.tab.dev"),
            t("cleanup.r8.ov.devDesc"),
            overview?.dev.loaded ? formatBytes(devRecommended) : undefined
          )}
          {row(
            "/cleanup/large",
            FileSearch,
            "amber",
            t("cleanup.tab.large"),
            t("cleanup.r8.ov.largeDesc"),
            overview?.large.loaded
              ? formatBytes(overview.largeTotalBytes)
              : undefined,
            overview?.large.loaded ? t("cleanup.r8.needsConfirm") : undefined
          )}
          {row(
            "/cleanup/duplicates",
            Copy,
            "green",
            t("cleanup.tab.dupes"),
            t("cleanup.r8.ov.dupesDesc"),
            overview?.dupes.loaded
              ? formatBytes(overview.dupesReclaimableBytes)
              : undefined,
            overview?.dupes.loaded ? t("cleanup.r8.needsConfirm") : undefined
          )}
        </div>

        <div className="mb-3 mt-6 flex items-center justify-between gap-2">
          <h2 className="text-[15px] font-semibold">
            {t("cleanup.r8.ov.other")}
          </h2>
        </div>
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          {shortcut(
            "/cleanup/apps",
            AppWindow,
            "neutral",
            t("cleanup.tab.apps"),
            overview?.apps.loaded
              ? t("cleanup.r8.ov.appsDesc", { n: overview.appsCount })
              : t("cleanup.r8.apps.desc")
          )}
          {shortcut(
            "/cleanup/disk",
            FolderSearch,
            "neutral",
            t("cleanup.tab.diskAnalysis"),
            t("cleanup.r8.ov.diskDesc")
          )}
          {shortcut(
            "/cleanup/quarantine",
            ShieldAlert,
            "neutral",
            t("cleanup.tab.quarantine"),
            overview && overview.quarantineCount > 0
              ? t("cleanup.r8.ov.quarantineDesc", {
                  n: overview.quarantineCount,
                  size: formatBytes(overview.quarantineBytes),
                })
              : t("cleanup.r8.ov.quarantineEmpty")
          )}
        </div>

        {overview && overview.recentHistory.length > 0 ? (
          <>
            <div className="mb-3 mt-6 flex items-center justify-between gap-2">
              <h2 className="text-[15px] font-semibold">
                {t("cleanup.r8.ov.recent")}
              </h2>
              <button
                type="button"
                className="text-xs text-text-secondary hover:text-text-primary"
                onClick={() => navigate("/cleanup/history")}
              >
                {t("cleanup.overview.allHistory")}
              </button>
            </div>
            <div className="cleanup-panel">
              {overview.recentHistory.slice(0, 3).map((h) => (
                <button
                  key={h.id}
                  type="button"
                  className="cleanup-row"
                  data-clickable="true"
                  onClick={() => navigate("/cleanup/history")}
                >
                  <IconBadge icon={Clock} tone="neutral" />
                  <span className="min-w-0 flex-1 text-left">
                    <span className="block truncate text-[13px] font-medium">
                      {t(`cleanup.history.kind.${h.kind}`, h.kind)}
                    </span>
                    <span className="mt-0.5 block text-[11px] text-text-muted">
                      {t("cleanup.r8.history.itemCount", { n: h.itemsTotal })}
                    </span>
                  </span>
                  <span className="cleanup-num text-xs">
                    {h.freedBytes > 0
                      ? t("cleanup.r8.history.freed", {
                          size: formatBytes(h.freedBytes),
                        })
                      : h.quarantinedBytes > 0
                        ? t("cleanup.r8.history.quarantinedShort", {
                            size: formatBytes(h.quarantinedBytes),
                          })
                        : ""}
                  </span>
                </button>
              ))}
            </div>
          </>
        ) : null}
      </div>
    </div>
  );
}

export default OverviewPage;
