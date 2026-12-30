import {
  AlertTriangle,
  CheckCircle2,
  ExternalLink,
  HardDrive,
} from "lucide-react";
import { Button, Notice, Tag } from "@/components/ui";
import { toast } from "@/components/common/Toast";
import { cleanupR3Api } from "@/lib/cleanupR3Api";
import { formatBytes, localizeBackendText } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import type { ScanCoverage, ScanCounters } from "@/types/cleanupR3";

/** R7 coverage report shared by disk analysis, large files and duplicates. */
export function CoverageCard({
  coverage,
  counters,
}: {
  coverage?: ScanCoverage | null;
  counters?: ScanCounters;
}) {
  const { t, locale } = useI18n();
  if (!coverage) return null;
  const c = coverage.counters ?? counters;
  const snapshotReused = c?.snapshotReused ?? false;
  const groups = coverage.permissionGroups.filter((g) => g.count > 0);
  const partialReason = coverage.partialReason;
  const openFda = async () => {
    try {
      await cleanupR3Api.openFullDiskAccessSettings();
    } catch {
      toast("error", t("cleanup.coverage.openFda"));
    }
  };
  return (
    <div className="mt-3 rounded-lg border border-border bg-card px-3 py-2.5">
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-[13px] font-semibold">
          {t("cleanup.coverage.title")}
        </span>
        <Tag tone={coverage.complete ? "live" : "warn"}>
          {coverage.complete
            ? t("cleanup.coverage.complete")
            : t("cleanup.coverage.partial")}
        </Tag>
        {c && (
          <Tag tone={snapshotReused ? "live" : "neutral"}>
            {snapshotReused
              ? t("cleanup.coverage.snapshotReused")
              : t("cleanup.coverage.fullRescan")}
          </Tag>
        )}
        {coverage.snapshotMinRecordedBytes > 0 && (
          <span className="text-[11px] text-text-muted">
            {t("cleanup.coverage.snapshotFloor", {
              size: formatBytes(coverage.snapshotMinRecordedBytes),
            })}
          </span>
        )}
      </div>

      {!coverage.complete && partialReason && (
        <div className="mt-2">
          <Notice tone="warn">
            {t("cleanup.coverage.partialLabel", {
              reason: t(
                `cleanup.coverage.reason.${partialReason}`,
                partialReason
              ),
            })}
          </Notice>
        </div>
      )}
      {coverage.treeTruncated && (
        <div className="mt-2">
          <Notice tone="warn">
            {t("cleanup.coverage.treeTruncated", {
              n: coverage.treeNodesOmitted ?? 0,
            })}
          </Notice>
        </div>
      )}
      {coverage.snapshotTruncated && (
        <div className="mt-2">
          <Notice tone="warn">{t("cleanup.coverage.snapshotTruncated")}</Notice>
        </div>
      )}
      {coverage.totalsBasis === "baseline_after_incremental_refresh" && (
        <div className="mt-2">
          <Notice tone="wait">{t("cleanup.coverage.baselineTotals")}</Notice>
        </div>
      )}

      <div className="mt-2 grid grid-cols-2 gap-2 sm:grid-cols-4 lg:grid-cols-6">
        <Metric
          label={t("cleanup.coverage.dirs")}
          value={coverage.directoriesChecked.toLocaleString()}
        />
        {(coverage.recordedFiles ?? 0) > 0 && (
          <Metric
            label={t("cleanup.coverage.recordedFiles")}
            value={(coverage.recordedFiles ?? 0).toLocaleString()}
          />
        )}
        <Metric
          label={t("cleanup.coverage.files")}
          value={coverage.filesChecked.toLocaleString()}
        />
        <Metric
          label={t("cleanup.coverage.allocated")}
          value={formatBytes(coverage.totalAllocatedBytes)}
        />
        <Metric
          label={t("cleanup.coverage.logical")}
          value={formatBytes(coverage.totalLogicalBytes)}
        />
        <Metric
          label={t("cleanup.coverage.skipped")}
          value={coverage.skippedItems.toLocaleString()}
        />
        <Metric
          label={t("cleanup.coverage.permission")}
          value={coverage.permissionDeniedDirs.toLocaleString()}
          warn={coverage.permissionDeniedDirs > 0}
        />
        <Metric
          label={t("cleanup.coverage.excluded")}
          value={coverage.userExcludedItems.toLocaleString()}
        />
        <Metric
          label={t("cleanup.coverage.systemSkipped")}
          value={coverage.systemProtectedSkips.toLocaleString()}
        />
        <Metric
          label={t("cleanup.coverage.cloud")}
          value={coverage.cloudPlaceholders.toLocaleString()}
        />
        <Metric
          label={t("cleanup.coverage.specialPaths")}
          value={coverage.specialPathSkips.toLocaleString()}
        />
        <Metric
          label={t("cleanup.coverage.volumes")}
          value={`${coverage.volumesScanned} / ${coverage.volumesDiscovered}`}
        />
        <Metric
          label={t("cleanup.coverage.exclusions")}
          value={coverage.exclusions.length.toLocaleString()}
        />
        {coverage.unknownUnattributedBytes !== null &&
          coverage.unknownUnattributedBytes !== undefined && (
            <Metric
              label={t("cleanup.coverage.unknown")}
              value={formatBytes(coverage.unknownUnattributedBytes)}
            />
          )}
      </div>

      {coverage.rootsDisplay.length > 0 && (
        <div className="mt-2 flex flex-wrap items-center gap-1 text-[11px] text-text-secondary">
          <HardDrive className="size-3.5" aria-hidden="true" />
          <span className="flex-none">{t("cleanup.coverage.roots")}:</span>
          <span
            className="min-w-0 max-w-full truncate font-mono"
            title={coverage.rootsDisplay.join("  ·  ")}
          >
            {coverage.rootsDisplay.join("  ·  ")}
          </span>
        </div>
      )}

      {groups.length > 0 && (
        <div className="mt-2 rounded-md border border-border bg-card-secondary px-3 py-2">
          <div className="flex flex-wrap items-center gap-2 text-xs font-semibold">
            <AlertTriangle
              className="size-3.5 text-warning"
              aria-hidden="true"
            />
            {t("cleanup.coverage.permissionTitle")}
            <Button
              kind="ghost"
              className="h-6 px-2 text-[11px]"
              onClick={() => void openFda()}
            >
              <ExternalLink className="size-3" />
              {t("cleanup.coverage.openFda")}
            </Button>
          </div>
          <p className="mt-1 text-[11px] text-text-secondary">
            {localizeBackendText(t("cleanup.coverage.permissionDesc"), locale)}
          </p>
          <ul className="mt-1.5 space-y-0.5 text-[11px]">
            {groups.map((g) => (
              <li
                key={g.category}
                className="flex flex-wrap items-start gap-1.5"
              >
                <span className="font-medium">
                  {t(
                    `cleanup.coverage.permissionCat.${g.category}`,
                    g.category
                  )}
                </span>
                <span className="tabular-nums text-text-secondary">
                  × {g.count}
                </span>
                <span
                  className="min-w-0 truncate font-mono text-text-muted"
                  title={g.samples[0] ?? ""}
                >
                  {g.samples[0] ?? ""}
                </span>
              </li>
            ))}
          </ul>
          <p className="mt-1 text-[11px] text-text-muted">
            {t("cleanup.coverage.recheckHint")}
          </p>
        </div>
      )}
    </div>
  );
}

function Metric({
  label,
  value,
  warn,
}: {
  label: string;
  value: string;
  warn?: boolean;
}) {
  return (
    <div className="rounded-md border border-border bg-bg px-2.5 py-1.5">
      <div className="text-[11px] text-text-secondary">{label}</div>
      <div
        className={`text-sm font-semibold tabular-nums ${warn ? "text-warning" : ""}`}
      >
        {value}
      </div>
    </div>
  );
}

export function reuseBadgeText(
  t: (k: string, v?: string) => string,
  c?: ScanCounters
) {
  if (!c) return "";
  return c.snapshotReused
    ? t("cleanup.coverage.snapshotReused")
    : t("cleanup.coverage.fullRescan");
}

// keep lint quiet for unused icons in this module if tree-shaken
void CheckCircle2;
